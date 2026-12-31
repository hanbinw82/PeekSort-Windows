use crate::models::ArchiveEntry;
use crate::parsers::encoding::{
    decode_cp437, decode_text_smart, decode_windows_codepage, detect_system_preferred_lang,
    system_ansi_codepage,
};
use chardetng::EncodingDetector;
use encoding_rs::{Encoding, BIG5, EUC_JP, EUC_KR, GB18030, GBK, SHIFT_JIS, WINDOWS_1252};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TAR_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const STREAM_LIST_BUDGET: Duration = Duration::from_millis(250);
const STREAM_LIST_MAX_DECOMPRESSED_BYTES: u64 = 32 * 1024 * 1024;

/// Fast in-memory threshold for small archive entries; larger entries stream directly to a
/// session-isolated temp file on disk with zero capacity limit (constant 64 KB RAM buffer).
pub const ARCHIVE_IN_MEMORY_THRESHOLD_BYTES: u64 = 16 * 1024 * 1024;
/// Legacy constant preserved for callers/tests referencing bounded extraction.
pub const MAX_ARCHIVE_EXTRACT_BYTES: u64 = 32 * 1024 * 1024;

pub struct ArchiveListing {
    pub entries: Vec<ArchiveEntry>,
    pub total_uncompressed_bytes: u64,
    pub is_encrypted: bool,
    pub format_note: Option<String>,
    pub truncated: bool,
}

pub fn is_zip_container(ext: &str) -> bool {
    matches!(
        ext,
        "zip"
            | "cbz"
            | "jar"
            | "war"
            | "whl"
            | "vsix"
            | "crx"
            | "apk"
            | "ipa"
            | "ipsw"
            | "msix"
            | "appx"
            | "msixbundle"
            | "appxbundle"
    )
}

pub fn is_bsdtar_container(ext: &str) -> bool {
    matches!(
        ext,
        "tar"
            | "tgz"
            | "gz"
            | "tbz2"
            | "tbz"
            | "bz2"
            | "txz"
            | "xz"
            | "7z"
            | "rar"
            | "cbr"
            | "lzh"
            | "lha"
            | "cab"
            | "iso"
            | "cpio"
            | "zst"
            | "tzst"
    )
}

pub fn can_inspect_entries(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    is_zip_container(&ext) || is_bsdtar_container(&ext)
}

/// Reject dangerous path-traversal components (`..`), absolute paths, and Windows drive prefixes
/// while allowing normal filenames containing `..` (e.g. `report..v2.pdf`).
pub fn is_safe_archive_entry_path(entry_path: &str) -> bool {
    if entry_path.is_empty() || entry_path.contains('\0') {
        return false;
    }
    let normalized = entry_path.replace('\\', "/");
    if normalized.starts_with('/') {
        return false;
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    !Path::new(&normalized)
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_) | Component::RootDir))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ZipLegacyEncoding {
    Utf8,
    Encoding(&'static Encoding),
    Cp437,
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Parse Info-ZIP Unicode Path Extra Field (`0x7075`) if present and CRC-32 matches `raw_name`.
fn extract_infozip_unicode_path(extra: &[u8], raw_name: &[u8]) -> Option<String> {
    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let header_id = u16::from_le_bytes([extra[pos], extra[pos + 1]]);
        let data_size = u16::from_le_bytes([extra[pos + 2], extra[pos + 3]]) as usize;
        pos += 4;
        let Some(end) = pos.checked_add(data_size) else {
            break;
        };
        if end > extra.len() {
            break;
        }
        if header_id == 0x7075 && data_size >= 5 {
            let payload = &extra[pos..end];
            let version = payload[0];
            let expected_crc =
                u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
            if version == 1 && expected_crc == crc32_ieee(raw_name) {
                if let Ok(s) = std::str::from_utf8(&payload[5..]) {
                    if !s.is_empty() {
                        return Some(s.to_string());
                    }
                }
            }
        }
        pos = end;
    }
    None
}

/// Determine one consistent legacy encoding across all non-UTF-8 entries in a ZIP archive,
/// preventing mixed-encoding folder splits on short CJK filenames and supporting CP437 Western ZIPs.
fn detect_zip_legacy_encoding(
    legacy_names: &[Vec<u8>],
    preferred_lang: Option<&str>,
) -> ZipLegacyEncoding {
    if legacy_names.is_empty() {
        return ZipLegacyEncoding::Utf8;
    }

    let mut combined = Vec::new();
    for name in legacy_names {
        if combined.len() >= 64 * 1024 {
            break;
        }
        if !combined.is_empty() {
            combined.push(b'\n');
        }
        combined.extend_from_slice(name);
    }

    let sys_lang = detect_system_preferred_lang();
    let eff_lang = preferred_lang.or(sys_lang);
    let tld_hint: Option<&[u8]> = eff_lang.and_then(|l| {
        let lower = l.to_lowercase();
        if lower.starts_with("ja") {
            Some(b"jp".as_slice())
        } else if lower.starts_with("ko") {
            Some(b"kr".as_slice())
        } else if lower.contains("hant") || lower.contains("tw") || lower.contains("hk") {
            Some(b"tw".as_slice())
        } else if lower.starts_with("zh") {
            Some(b"cn".as_slice())
        } else if lower.starts_with("de") {
            Some(b"de".as_slice())
        } else if lower.starts_with("fr") {
            Some(b"fr".as_slice())
        } else {
            None
        }
    });

    // Build locale-aware CJK candidate list
    let cjk_order: Vec<&'static Encoding> = match eff_lang.map(|s| s.to_lowercase()).as_deref() {
        Some(l) if l.starts_with("ja") => vec![SHIFT_JIS, EUC_JP, GB18030, EUC_KR, BIG5],
        Some(l) if l.starts_with("ko") => vec![EUC_KR, GB18030, SHIFT_JIS, BIG5, EUC_JP],
        Some(l) if l.contains("hant") || l.contains("tw") || l.contains("hk") => {
            vec![BIG5, GB18030, SHIFT_JIS, EUC_KR, EUC_JP]
        }
        Some(l) if l.starts_with("zh") => vec![GB18030, BIG5, SHIFT_JIS, EUC_KR, EUC_JP],
        _ => vec![GB18030, SHIFT_JIS, EUC_KR, BIG5, EUC_JP],
    };

    let mut detector = EncodingDetector::new();
    detector.feed(&combined, true);
    let raw_guess = detector.guess(tld_hint, true);
    let guessed = if raw_guess == GBK { GB18030 } else { raw_guess };

    // If chardetng detects a CJK encoding and it decodes cleanly across the archive, trust it.
    if guessed != WINDOWS_1252 {
        let (_, _, had_errors) = guessed.decode(&combined);
        if !had_errors {
            // If system locale is explicitly zh-Hans / ja / ko / zh-Hant and combined sample is very
            // short (< 16 non-ASCII bytes), prefer the system CJK encoding when it also decodes cleanly.
            let non_ascii_count = combined.iter().filter(|&&b| b >= 0x80).count();
            if non_ascii_count < 16 {
                if let Some(&primary) = cjk_order.first() {
                    if eff_lang.map(|l| is_cjk_lang(l)).unwrap_or(false)
                        && !primary.decode(&combined).2
                    {
                        return ZipLegacyEncoding::Encoding(primary);
                    }
                }
            }
            return ZipLegacyEncoding::Encoding(guessed);
        }
    }

    // If chardetng guessed WINDOWS_1252, check whether the bytes look like single-byte Western OEM
    // (CP437) vs CJK multi-byte pairs (on CJK locales, short GBK/Shift_JIS often trips chardetng into 1252).
    if guessed == WINDOWS_1252 {
        let non_ascii_runs_look_single_byte = looks_like_western_cp437(&combined);
        if !non_ascii_runs_look_single_byte {
            for &enc in &cjk_order {
                if !enc.decode(&combined).2 {
                    return ZipLegacyEncoding::Encoding(enc);
                }
            }
        }
        return ZipLegacyEncoding::Cp437;
    }

    // Fallback: try locale-prioritized CJK encodings
    for &enc in &cjk_order {
        if !enc.decode(&combined).2 {
            return ZipLegacyEncoding::Encoding(enc);
        }
    }

    if guessed != WINDOWS_1252 {
        ZipLegacyEncoding::Encoding(guessed)
    } else {
        ZipLegacyEncoding::Cp437
    }
}

fn is_cjk_lang(lang: &str) -> bool {
    let lower = lang.to_lowercase();
    lower.starts_with("zh") || lower.starts_with("ja") || lower.starts_with("ko")
}

/// Heuristic: Western CP437 filenames typically have isolated accented single bytes (e.g. `café` -> 1 non-ASCII byte),
/// whereas CJK filenames have even-length multi-byte runs (`>= 2` consecutive bytes `>= 0x80`).
fn looks_like_western_cp437(bytes: &[u8]) -> bool {
    let mut single_runs = 0usize;
    let mut multi_runs = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] >= 0x80 {
            let start = i;
            while i < bytes.len() && bytes[i] >= 0x80 {
                i += 1;
            }
            let len = i - start;
            if len == 1 {
                single_runs += 1;
            } else {
                multi_runs += 1;
            }
        } else {
            i += 1;
        }
    }
    single_runs > 0 && multi_runs == 0
}

fn resolve_zip_entry_name(
    raw_name: &[u8],
    extra_data: Option<&[u8]>,
    legacy_enc: ZipLegacyEncoding,
) -> String {
    if let Some(extra) = extra_data {
        if let Some(u) = extract_infozip_unicode_path(extra, raw_name) {
            return u.replace('\\', "/");
        }
    }
    if let Ok(s) = std::str::from_utf8(raw_name) {
        return s.replace('\\', "/");
    }
    let decoded = match legacy_enc {
        ZipLegacyEncoding::Utf8 => String::from_utf8_lossy(raw_name).into_owned(),
        ZipLegacyEncoding::Encoding(enc) => enc.decode(raw_name).0.into_owned(),
        ZipLegacyEncoding::Cp437 => decode_cp437(raw_name),
    };
    decoded.replace('\\', "/")
}

fn compute_archive_legacy_encoding<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> ZipLegacyEncoding {
    let mut legacy_names = Vec::new();
    let sample_limit = archive.len().min(4096);
    for i in 0..sample_limit {
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        let raw_name = entry.name_raw();
        if let Some(extra) = entry.extra_data() {
            if extract_infozip_unicode_path(extra, raw_name).is_some() {
                continue;
            }
        }
        if std::str::from_utf8(raw_name).is_err() {
            legacy_names.push(raw_name.to_vec());
            if legacy_names.len() >= 256 {
                break;
            }
        }
    }
    detect_zip_legacy_encoding(&legacy_names, None)
}

/// List entries in a ZIP container without full extraction (with Info-ZIP 0x7075, archive-level CJK consensus, and CP437 support).
pub fn list_zip_entries(path: &Path, max_entries: usize) -> Result<ArchiveListing, String> {
    let file = File::open(path).map_err(|e| format!("Failed to open archive: {e}"))?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|e| format!("Invalid ZIP archive: {e}"))?;

    let legacy_enc = compute_archive_legacy_encoding(&mut archive);

    let total_in_archive = archive.len();
    let scan_limit = total_in_archive.min(50_000);
    let mut entries = Vec::with_capacity(total_in_archive.min(max_entries));
    let mut total_uncompressed: u64 = 0;
    let mut is_encrypted = false;

    for i in 0..scan_limit {
        let entry = match archive.by_index_raw(i) {
            Ok(f) => f,
            Err(_) => continue,
        };
        if entry.encrypted() {
            is_encrypted = true;
        }
        let decoded = resolve_zip_entry_name(entry.name_raw(), entry.extra_data(), legacy_enc);
        if decoded.starts_with("__MACOSX/") || decoded.ends_with(".DS_Store") {
            continue;
        }
        let is_dir = entry.is_dir() || decoded.ends_with('/');
        let size = entry.size();
        total_uncompressed = total_uncompressed.saturating_add(size);

        if entries.len() < max_entries {
            entries.push(ArchiveEntry {
                id: decoded.clone(),
                path: decoded,
                is_directory: is_dir,
                uncompressed_size: size,
            });
        }
    }

    let truncated = total_in_archive > scan_limit || total_in_archive > entries.len();
    let format_note = if total_in_archive > scan_limit {
        Some(format!(
            "ZIP ({total_in_archive} entries; showing first {})",
            entries.len()
        ))
    } else {
        None
    };

    Ok(ArchiveListing {
        entries,
        total_uncompressed_bytes: total_uncompressed,
        is_encrypted,
        format_note,
        truncated,
    })
}

enum ZipExtractError {
    NotAZip(String),
    Definite(String),
}

fn extract_zip_entry_classified(
    path: &Path,
    entry_path: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, ZipExtractError> {
    let file =
        File::open(path).map_err(|e| ZipExtractError::Definite(format!("Failed to open ZIP: {e}")))?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|e| ZipExtractError::NotAZip(format!("Invalid ZIP: {e}")))?;

    let target_norm = entry_path.replace('\\', "/");

    // Fast O(1) lookup for standard UTF-8 / ASCII ZIP entries (DOCX/PPTX/EPUB/XMind/modern ZIPs)
    let mut matched_idx = archive
        .index_for_name(entry_path)
        .or_else(|| archive.index_for_name(&target_norm));

    if let Some(idx) = matched_idx {
        if let Ok(raw) = archive.by_index_raw(idx) {
            if raw.encrypted() {
                return Err(ZipExtractError::Definite(
                    "Encrypted archive entry cannot be previewed".into(),
                ));
            }
            if raw.size() > max_bytes {
                return Err(ZipExtractError::Definite(format!(
                    "Entry exceeds {} MB preview limit",
                    max_bytes / (1024 * 1024)
                )));
            }
        }
    } else {
        // Fallback: archive-level legacy CJK/CP437/Info-ZIP 0x7075 resolution
        let legacy_enc = compute_archive_legacy_encoding(&mut archive);
        let scan_limit = archive.len().min(50_000);
        for i in 0..scan_limit {
            if let Ok(raw) = archive.by_index_raw(i) {
                let decoded = resolve_zip_entry_name(raw.name_raw(), raw.extra_data(), legacy_enc);
                if decoded == target_norm || raw.name() == entry_path {
                    if raw.encrypted() {
                        return Err(ZipExtractError::Definite(
                            "Encrypted archive entry cannot be previewed".into(),
                        ));
                    }
                    if raw.size() > max_bytes {
                        return Err(ZipExtractError::Definite(format!(
                            "Entry exceeds {} MB preview limit",
                            max_bytes / (1024 * 1024)
                        )));
                    }
                    matched_idx = Some(i);
                    break;
                }
            }
        }
    }

    let idx = matched_idx
        .ok_or_else(|| ZipExtractError::Definite(format!("Entry not found: {entry_path}")))?;
    let mut entry = archive
        .by_index(idx)
        .map_err(|e| ZipExtractError::Definite(format!("Failed to decompress entry: {e}")))?;
    // Never trust central-directory size to eagerly allocate up to 32 MB on a crafted header.
    let initial_cap = (entry.size().min(max_bytes) as usize).min(256 * 1024);
    let mut buf = Vec::with_capacity(initial_cap);
    let mut limited = (&mut entry).take(max_bytes.saturating_add(1));
    limited
        .read_to_end(&mut buf)
        .map_err(|e| ZipExtractError::Definite(format!("Failed reading entry: {e}")))?;
    if buf.len() as u64 > max_bytes {
        return Err(ZipExtractError::Definite(
            "Extracted entry exceeds safety cap".into(),
        ));
    }
    Ok(buf)
}

/// Extract a single named entry from a ZIP archive directly into memory with a strict byte limit.
pub fn extract_zip_entry(path: &Path, entry_path: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    extract_zip_entry_classified(path, entry_path, max_bytes).map_err(|e| match e {
        ZipExtractError::NotAZip(msg) | ZipExtractError::Definite(msg) => msg,
    })
}

/// Read up to the first `max_bytes` of a named ZIP entry WITHOUT failing when the entry is larger.
/// Ideal for streaming XML/HTML/text/CSV snippets from arbitrarily large ZIP members in < 10 ms.
pub fn extract_zip_entry_prefix(
    path: &Path,
    entry_path: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("Failed to open ZIP: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(BufReader::new(file)).map_err(|e| format!("Invalid ZIP: {e}"))?;
    let target_norm = entry_path.replace('\\', "/");
    let target_lower = target_norm.to_lowercase();

    let mut matched_idx = archive
        .index_for_name(entry_path)
        .or_else(|| archive.index_for_name(&target_norm));

    if matched_idx.is_none() {
        let legacy_enc = compute_archive_legacy_encoding(&mut archive);
        let scan_limit = archive.len().min(50_000);
        for i in 0..scan_limit {
            if let Ok(raw) = archive.by_index_raw(i) {
                let decoded = resolve_zip_entry_name(raw.name_raw(), raw.extra_data(), legacy_enc);
                if decoded == target_norm || decoded.to_lowercase() == target_lower {
                    matched_idx = Some(i);
                    break;
                }
            }
        }
    }

    let idx = matched_idx.ok_or_else(|| format!("Entry not found: {entry_path}"))?;
    if let Ok(raw) = archive.by_index_raw(idx) {
        if raw.encrypted() {
            return Err("Encrypted archive entry cannot be previewed".into());
        }
    }
    let mut entry = archive
        .by_index(idx)
        .map_err(|e| format!("Failed to decompress entry: {e}"))?;
    let mut buf = Vec::with_capacity((max_bytes as usize).min(256 * 1024));
    (&mut entry)
        .take(max_bytes)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed reading entry prefix: {e}"))?;
    Ok(buf)
}

/// Stream a single ZIP entry directly to `dest_path` using a constant 64 KB buffer (zero size cap!).
fn extract_zip_entry_to_file(
    path: &Path,
    entry_path: &str,
    dest_path: &Path,
) -> Result<u64, ZipExtractError> {
    let file =
        File::open(path).map_err(|e| ZipExtractError::Definite(format!("Failed to open ZIP: {e}")))?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|e| ZipExtractError::NotAZip(format!("Invalid ZIP: {e}")))?;

    let target_norm = entry_path.replace('\\', "/");
    let mut matched_idx = archive
        .index_for_name(entry_path)
        .or_else(|| archive.index_for_name(&target_norm));

    if matched_idx.is_none() {
        let legacy_enc = compute_archive_legacy_encoding(&mut archive);
        let scan_limit = archive.len().min(50_000);
        for i in 0..scan_limit {
            if let Ok(raw) = archive.by_index_raw(i) {
                let decoded = resolve_zip_entry_name(raw.name_raw(), raw.extra_data(), legacy_enc);
                if decoded == target_norm || raw.name() == entry_path {
                    matched_idx = Some(i);
                    break;
                }
            }
        }
    }

    let idx = matched_idx
        .ok_or_else(|| ZipExtractError::Definite(format!("Entry not found: {entry_path}")))?;
    if let Ok(raw) = archive.by_index_raw(idx) {
        if raw.encrypted() {
            return Err(ZipExtractError::Definite(
                "Encrypted archive entry cannot be previewed".into(),
            ));
        }
    }

    let mut entry = archive
        .by_index(idx)
        .map_err(|e| ZipExtractError::Definite(format!("Failed to decompress entry: {e}")))?;
    let mut out = File::create(dest_path)
        .map_err(|e| ZipExtractError::Definite(format!("Failed creating temp file: {e}")))?;
    let mut buf = [0u8; 65_536];
    let mut written: u64 = 0;
    loop {
        let n = entry
            .read(&mut buf)
            .map_err(|e| ZipExtractError::Definite(format!("Failed reading ZIP entry: {e}")))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])
            .map_err(|e| ZipExtractError::Definite(format!("Failed writing temp file: {e}")))?;
        written = written.saturating_add(n as u64);
    }
    let _ = out.flush();
    Ok(written)
}

// MARK: - Pure-Rust Streaming Single-File Decompression (.gz / .xz / .zst)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressedStreamKind {
    Gzip,
    Xz,
    Zstd,
}

pub fn detect_compressed_stream_kind(path: &Path) -> Option<CompressedStreamKind> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "gz" | "tgz" => Some(CompressedStreamKind::Gzip),
        "xz" | "txz" => Some(CompressedStreamKind::Xz),
        "zst" | "tzst" => Some(CompressedStreamKind::Zstd),
        _ => None,
    }
}

/// Decompress up to the first `max_output_bytes` of a `.gz` / `.xz` / `.zst` stream in pure Rust
/// with constant memory and < 50 ms latency (even on 50 GB compressed files).
pub fn decompress_single_stream_prefix(
    path: &Path,
    kind: CompressedStreamKind,
    max_output_bytes: usize,
) -> Option<(Vec<u8>, bool)> {
    let file = File::open(path).ok()?;
    let reader = BufReader::with_capacity(64 * 1024, file);
    let mut out = Vec::with_capacity(max_output_bytes.min(65_536));
    let cap = (max_output_bytes + 1) as u64;

    let read_res = match kind {
        CompressedStreamKind::Gzip => {
            let mut dec = flate2::read::MultiGzDecoder::new(reader);
            (&mut dec).take(cap).read_to_end(&mut out)
        }
        CompressedStreamKind::Xz => {
            let mut dec = lzma_rust2::XzReader::new(reader, true);
            (&mut dec).take(cap).read_to_end(&mut out)
        }
        CompressedStreamKind::Zstd => {
            let mut dec = ruzstd::decoding::StreamingDecoder::new(reader).ok()?;
            (&mut dec).take(cap).read_to_end(&mut out)
        }
    };

    if out.is_empty() && read_res.is_err() {
        return None;
    }
    let truncated = out.len() > max_output_bytes;
    if truncated {
        out.truncate(max_output_bytes);
    }
    Some((out, truncated))
}

/// Detect whether decompressed prefix bytes look like a POSIX / GNU TAR header (ustar magic or valid checksum).
pub fn looks_like_tar_header(prefix: &[u8]) -> bool {
    if prefix.len() < 512 {
        return false;
    }
    if &prefix[257..262] == b"ustar" {
        return true;
    }
    // Check classic v7 TAR header octal checksum at bytes 148..156
    let chksum_str = std::str::from_utf8(&prefix[148..156])
        .unwrap_or("")
        .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    let Ok(expected) = u32::from_str_radix(chksum_str, 8) else {
        return false;
    };
    if expected == 0 {
        return false;
    }
    let mut sum: u32 = 0;
    for (idx, &b) in prefix[..512].iter().enumerate() {
        sum += if (148..156).contains(&idx) {
            b' ' as u32
        } else {
            b as u32
        };
    }
    sum == expected && prefix[0] != 0
}

// MARK: - Pure-Rust Native TAR / TGZ / TXZ / TZST / 7Z / RAR Readers (<= 250 ms budget on multi-GB!)

/// Wraps a sequential compressed stream reader with strict wall-clock and decompressed-byte caps
/// so a 10GB `.tar.gz`/`.tar.zst`/`.tar.xz` with a multi-GB first entry never stalls `tar::Archive`.
struct BudgetedArchiveReader<R: Read> {
    inner: R,
    deadline: Instant,
    bytes_read: u64,
    max_bytes: u64,
    budget_exhausted: Arc<AtomicBool>,
}

impl<R: Read> BudgetedArchiveReader<R> {
    fn new(inner: R, budget: Duration, max_bytes: u64, budget_exhausted: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            deadline: Instant::now() + budget,
            bytes_read: 0,
            max_bytes,
            budget_exhausted,
        }
    }
}

impl<R: Read> Read for BudgetedArchiveReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.bytes_read >= self.max_bytes || Instant::now() >= self.deadline {
            self.budget_exhausted.store(true, Ordering::Relaxed);
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "streaming archive listing budget reached",
            ));
        }
        let remaining = (self.max_bytes - self.bytes_read) as usize;
        let to_read = buf.len().min(remaining);
        let n = self.inner.read(&mut buf[..to_read])?;
        self.bytes_read = self.bytes_read.saturating_add(n as u64);
        Ok(n)
    }
}

fn list_tar_from_reader<R: Read>(
    reader: R,
    max_entries: usize,
    label: &str,
    budget: Duration,
) -> Result<ArchiveListing, String> {
    list_tar_from_reader_with_cap(reader, max_entries, label, budget, STREAM_LIST_MAX_DECOMPRESSED_BYTES)
}

fn list_tar_from_reader_with_cap<R: Read>(
    reader: R,
    max_entries: usize,
    label: &str,
    budget: Duration,
    max_decompressed_bytes: u64,
) -> Result<ArchiveListing, String> {
    let started = Instant::now();
    let budget_exhausted = Arc::new(AtomicBool::new(false));
    let budgeted = BudgetedArchiveReader::new(
        reader,
        budget,
        max_decompressed_bytes,
        Arc::clone(&budget_exhausted),
    );
    let mut archive = tar::Archive::new(budgeted);
    let mut entries = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut stopped_early = false;

    let iter = archive
        .entries()
        .map_err(|e| format!("Invalid {label} archive: {e}"))?;

    for item in iter {
        if (started.elapsed() >= budget || budget_exhausted.load(Ordering::Relaxed))
            && !entries.is_empty()
        {
            stopped_early = true;
            break;
        }
        let Ok(entry) = item else {
            if budget_exhausted.load(Ordering::Relaxed) {
                stopped_early = true;
            }
            break;
        };
        let header = entry.header();
        let entry_type = header.entry_type();
        if entry_type.is_pax_global_extensions()
            || entry_type.is_pax_local_extensions()
            || entry_type.is_gnu_longname()
            || entry_type.is_gnu_longlink()
        {
            continue;
        }
        let raw_path = entry
            .path_bytes()
            .into_owned();
        let decoded = if let Ok(s) = std::str::from_utf8(&raw_path) {
            s.to_string()
        } else {
            decode_text_smart(&raw_path, false).0
        };
        let clean = decoded.trim_start_matches("./").replace('\\', "/");
        if clean.is_empty() || clean.starts_with("__MACOSX/") || clean.ends_with(".DS_Store") {
            continue;
        }
        let is_dir = entry_type.is_dir() || clean.ends_with('/');
        let size = header.size().unwrap_or(0);
        total_bytes = total_bytes.saturating_add(size);

        if entries.len() < max_entries {
            entries.push(ArchiveEntry {
                id: clean.clone(),
                path: clean,
                is_directory: is_dir,
                uncompressed_size: size,
            });
        } else {
            stopped_early = true;
            break;
        }
    }

    if budget_exhausted.load(Ordering::Relaxed) {
        stopped_early = true;
    }

    let note = if stopped_early {
        Some(format!("{label} (streaming preview · first {} entries)", entries.len()))
    } else {
        Some(label.to_string())
    };

    Ok(ArchiveListing {
        entries,
        total_uncompressed_bytes: total_bytes,
        is_encrypted: false,
        format_note: note,
        truncated: stopped_early,
    })
}

/// Fast O(1)-seek TAR listing for uncompressed `.tar` (skips multi-GB file payloads via `Seek`!).
fn list_tar_seekable(path: &Path, max_entries: usize) -> Result<ArchiveListing, String> {
    let mut file = File::open(path).map_err(|e| format!("Failed to open TAR: {e}"))?;
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut entries = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut offset: u64 = 0;
    let mut pending_long_name: Option<String> = None;
    let mut pax_path: Option<String> = None;
    let mut hdr = [0u8; 512];
    let started = Instant::now();
    let mut stopped_early = false;

    while offset + 512 <= file_len {
        if started.elapsed() >= STREAM_LIST_BUDGET && !entries.is_empty() {
            stopped_early = true;
            break;
        }
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("TAR seek failed: {e}"))?;
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let size = parse_tar_octal_or_base256(&hdr[124..136]);
        let typeflag = hdr[156];
        let payload_offset = offset.saturating_add(512);
        if size > file_len.saturating_sub(payload_offset) {
            break;
        }
        let padded = size.saturating_add(511) & !511;
        let next_offset = payload_offset.saturating_add(padded);

        if typeflag == b'L' && size > 0 && size <= 65_536 {
            let mut name_buf = vec![0u8; size as usize];
            if file.read_exact(&mut name_buf).is_ok() {
                while name_buf.last() == Some(&0) {
                    name_buf.pop();
                }
                pending_long_name = Some(decode_text_smart(&name_buf, false).0);
            }
            offset = next_offset;
            continue;
        }
        if typeflag == b'x' && size > 0 && size <= 65_536 {
            let mut pax_buf = vec![0u8; size as usize];
            if file.read_exact(&mut pax_buf).is_ok() {
                let pax_str = String::from_utf8_lossy(&pax_buf);
                for line in pax_str.lines() {
                    if let Some((_, rest)) = line.split_once(" path=") {
                        pax_path = Some(rest.to_string());
                    }
                }
            }
            offset = next_offset;
            continue;
        }
        if typeflag == b'g' || typeflag == b'K' {
            offset = next_offset;
            continue;
        }

        let name = if let Some(p) = pax_path.take() {
            p
        } else if let Some(l) = pending_long_name.take() {
            l
        } else {
            let raw_name = &hdr[0..100];
            let name_end = raw_name.iter().position(|&b| b == 0).unwrap_or(100);
            let raw_prefix = &hdr[345..500];
            let prefix_end = raw_prefix.iter().position(|&b| b == 0).unwrap_or(155);
            let n_str = decode_text_smart(&raw_name[..name_end], false).0;
            if prefix_end > 0 {
                let p_str = decode_text_smart(&raw_prefix[..prefix_end], false).0;
                format!("{p_str}/{n_str}")
            } else {
                n_str
            }
        };

        let clean = name.trim_start_matches("./").replace('\\', "/");
        if !clean.is_empty() && !clean.starts_with("__MACOSX/") && !clean.ends_with(".DS_Store") {
            let is_dir = typeflag == b'5' || clean.ends_with('/');
            total_bytes = total_bytes.saturating_add(size);
            if entries.len() < max_entries {
                entries.push(ArchiveEntry {
                    id: clean.clone(),
                    path: clean,
                    is_directory: is_dir,
                    uncompressed_size: size,
                });
            }
        }

        if next_offset <= offset {
            break;
        }
        offset = next_offset;
    }

    if entries.is_empty() {
        return Err("No TAR entries found".into());
    }
    Ok(ArchiveListing {
        entries,
        total_uncompressed_bytes: total_bytes,
        is_encrypted: false,
        format_note: Some(if stopped_early {
            "TAR (fast seek preview)".into()
        } else {
            "TAR".into()
        }),
        truncated: stopped_early,
    })
}

fn parse_tar_octal_or_base256(field: &[u8]) -> u64 {
    if field.is_empty() {
        return 0;
    }
    if (field[0] & 0x80) != 0 {
        let mut val: u64 = (field[0] & 0x7F) as u64;
        for &b in &field[1..] {
            val = (val << 8) | (b as u64);
        }
        return val;
    }
    let s = std::str::from_utf8(field)
        .unwrap_or("")
        .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    u64::from_str_radix(s, 8).unwrap_or(0)
}

/// Pure-Rust 7-Zip listing via `sevenz-rust2` (reads 7z header table directly via Seek in < 25 ms!).
fn list_7z_entries(path: &Path, max_entries: usize) -> Result<ArchiveListing, String> {
    match sevenz_rust2::Archive::open(path) {
        Ok(archive) => {
            let mut entries = Vec::new();
            let mut total_bytes: u64 = 0;
            let mut is_encrypted = false;

            for e in &archive.files {
                let clean = e.name().trim_start_matches("./").replace('\\', "/");
                if clean.is_empty() || clean.starts_with("__MACOSX/") || clean.ends_with(".DS_Store") {
                    continue;
                }
                let is_dir = e.is_directory() || clean.ends_with('/');
                let size = e.size();
                total_bytes = total_bytes.saturating_add(size);
                if entries.len() < max_entries {
                    entries.push(ArchiveEntry {
                        id: clean.clone(),
                        path: clean,
                        is_directory: is_dir,
                        uncompressed_size: size,
                    });
                }
            }

            // Detect encrypted payload folders (AES-256 method ID = 0x06, 0xF1, 0x07, 0x01)
            for block in &archive.blocks {
                for coder in &block.coders {
                    if coder.encoder_method_id() == [0x06, 0xF1, 0x07, 0x01] {
                        is_encrypted = true;
                        break;
                    }
                }
            }

            let truncated = archive.files.len() > max_entries;
            let note = if truncated {
                Some(format!("7Z ({} entries · showing first {})", archive.files.len(), entries.len()))
            } else {
                Some("7Z".into())
            };
            Ok(ArchiveListing {
                entries,
                total_uncompressed_bytes: total_bytes,
                is_encrypted,
                format_note: note,
                truncated,
            })
        }
        Err(err) => {
            let msg = format!("{err:?}");
            let lower = msg.to_lowercase();
            if lower.contains("password") || lower.contains("encrypt") || lower.contains("aes") {
                return Ok(ArchiveListing {
                    entries: vec![],
                    total_uncompressed_bytes: 0,
                    is_encrypted: true,
                    format_note: Some("7Z (encrypted headers)".into()),
                    truncated: false,
                });
            }
            Err(format!("Invalid 7Z archive: {err}"))
        }
    }
}

/// Pure-Rust RAR4 & RAR5 header walker via O(1) `Seek` (lists multi-GB RAR files in < 15 ms on Win10 & Win11!).
fn list_rar_entries(path: &Path, max_entries: usize) -> Result<ArchiveListing, String> {
    let mut f = File::open(path).map_err(|e| format!("Failed to open RAR: {e}"))?;
    let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len < 16 {
        return Err("File too small to be a RAR archive".into());
    }

    let mut sig = [0u8; 8];
    f.read_exact(&mut sig).map_err(|e| format!("Read RAR signature failed: {e}"))?;

    if sig == [0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x01, 0x00] {
        return list_rar5_entries(&mut f, file_len, max_entries);
    }
    if sig[..7] == [0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x00] {
        return list_rar4_entries(&mut f, file_len, max_entries);
    }
    Err("Not a valid RAR4/RAR5 archive".into())
}

fn read_rar5_vint(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val: u64 = 0;
    let mut shift = 0u32;
    for _ in 0..10 {
        let b = *data.get(*pos)?;
        *pos += 1;
        val |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

fn list_rar5_entries(
    f: &mut File,
    file_len: u64,
    max_entries: usize,
) -> Result<ArchiveListing, String> {
    let mut offset: u64 = 8;
    let mut entries = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut is_encrypted = false;
    let started = Instant::now();

    while offset + 7 <= file_len {
        if started.elapsed() >= STREAM_LIST_BUDGET && !entries.is_empty() {
            break;
        }
        f.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("RAR5 seek failed: {e}"))?;
        let mut peek = [0u8; 32];
        let n = f.read(&mut peek).unwrap_or(0);
        if n < 7 {
            break;
        }
        // Header structure: CRC32 (4 B) + HeaderSize (vint) + HeaderBody(HeaderSize B) + optional DataArea
        let mut p = 4usize;
        let Some(hdr_size) = read_rar5_vint(&peek[..n], &mut p) else {
            break;
        };
        if hdr_size == 0 || hdr_size > 4 * 1024 * 1024 {
            break;
        }
        let body_start = offset + p as u64;
        if body_start + hdr_size > file_len {
            break;
        }
        f.seek(SeekFrom::Start(body_start))
            .map_err(|e| format!("RAR5 body seek failed: {e}"))?;
        let mut body = vec![0u8; hdr_size as usize];
        if f.read_exact(&mut body).is_err() {
            break;
        }

        let mut bp = 0usize;
        let Some(hdr_type) = read_rar5_vint(&body, &mut bp) else {
            break;
        };
        let Some(hdr_flags) = read_rar5_vint(&body, &mut bp) else {
            break;
        };
        let extra_area_size = if (hdr_flags & 0x0001) != 0 {
            read_rar5_vint(&body, &mut bp).unwrap_or(0)
        } else {
            0
        };
        let data_area_size = if (hdr_flags & 0x0002) != 0 {
            read_rar5_vint(&body, &mut bp).unwrap_or(0)
        } else {
            0
        };

        // Header type 4 = Archive encryption header (encrypted file list)
        if hdr_type == 4 {
            return Ok(ArchiveListing {
                entries: vec![],
                total_uncompressed_bytes: 0,
                is_encrypted: true,
                format_note: Some("RAR5 (encrypted headers)".into()),
                truncated: false,
            });
        }
        // Header type 5 = End of archive
        if hdr_type == 5 {
            break;
        }
        // Header type 2 = File header
        if hdr_type == 2 {
            if let Some(file_flags) = read_rar5_vint(&body, &mut bp) {
                let is_dir = (file_flags & 0x0001) != 0;
                let unpacked_size = read_rar5_vint(&body, &mut bp).unwrap_or(0);
                let _attrs = read_rar5_vint(&body, &mut bp);
                if (file_flags & 0x0002) != 0 {
                    // mtime (4 bytes)
                    bp = bp.saturating_add(4);
                }
                if (file_flags & 0x0004) != 0 {
                    // data CRC32 (4 bytes)
                    bp = bp.saturating_add(4);
                }
                let _comp_info = read_rar5_vint(&body, &mut bp);
                let _host_os = read_rar5_vint(&body, &mut bp);
                if let Some(name_len) = read_rar5_vint(&body, &mut bp) {
                    let name_len = name_len as usize;
                    if bp.saturating_add(name_len) <= body.len() {
                        let name_bytes = &body[bp..bp + name_len];
                        let name = String::from_utf8_lossy(name_bytes)
                            .trim_start_matches("./")
                            .replace('\\', "/");
                        if !name.is_empty() && !name.starts_with("__MACOSX/") {
                            total_bytes = total_bytes.saturating_add(unpacked_size);
                            if entries.len() < max_entries {
                                entries.push(ArchiveEntry {
                                    id: name.clone(),
                                    path: name,
                                    is_directory: is_dir,
                                    uncompressed_size: unpacked_size,
                                });
                            }
                        }
                    }
                }
                // Check extra area for encryption record (type 0x01)
                if extra_area_size > 0 && extra_area_size as usize <= body.len() {
                    let extra_start = body.len() - extra_area_size as usize;
                    let mut ep = extra_start;
                    while ep < body.len() {
                        let Some(rec_size) = read_rar5_vint(&body, &mut ep) else {
                            break;
                        };
                        let rec_end = ep.saturating_add(rec_size as usize).min(body.len());
                        if let Some(rec_type) = read_rar5_vint(&body, &mut ep) {
                            if rec_type == 0x01 {
                                is_encrypted = true;
                            }
                        }
                        if rec_end <= ep {
                            break;
                        }
                        ep = rec_end;
                    }
                }
            }
        }

        let next_offset = body_start
            .saturating_add(hdr_size)
            .saturating_add(data_area_size);
        if next_offset <= offset {
            break;
        }
        offset = next_offset;
    }

    Ok(ArchiveListing {
        entries,
        total_uncompressed_bytes: total_bytes,
        is_encrypted,
        format_note: Some("RAR5".into()),
        truncated: false,
    })
}

fn list_rar4_entries(
    f: &mut File,
    file_len: u64,
    max_entries: usize,
) -> Result<ArchiveListing, String> {
    let mut offset: u64 = 7;
    let mut entries = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut is_encrypted = false;
    let started = Instant::now();

    while offset + 7 <= file_len {
        if started.elapsed() >= STREAM_LIST_BUDGET && !entries.is_empty() {
            break;
        }
        f.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("RAR4 seek failed: {e}"))?;
        let mut base = [0u8; 7];
        if f.read_exact(&mut base).is_err() {
            break;
        }
        let hdr_type = base[2];
        let flags = u16::from_le_bytes([base[3], base[4]]);
        let hdr_size = u16::from_le_bytes([base[5], base[6]]) as u64;
        if hdr_size < 7 || offset + hdr_size > file_len {
            break;
        }

        // Main archive header (0x73) with MHD_PASSWORD (0x0080) => encrypted file headers
        if hdr_type == 0x73 && (flags & 0x0080) != 0 {
            return Ok(ArchiveListing {
                entries: vec![],
                total_uncompressed_bytes: 0,
                is_encrypted: true,
                format_note: Some("RAR4 (encrypted headers)".into()),
                truncated: false,
            });
        }
        // End of archive (0x7B)
        if hdr_type == 0x7B {
            break;
        }

        let mut add_size: u64 = 0;
        if hdr_type == 0x74 {
            // File header (at least 32 bytes)
            let mut body = vec![0u8; (hdr_size as usize).min(65_536)];
            f.seek(SeekFrom::Start(offset)).ok();
            if f.read_exact(&mut body).is_ok() && body.len() >= 32 {
                let pack_low = u32::from_le_bytes([body[7], body[8], body[9], body[10]]) as u64;
                let unp_low = u32::from_le_bytes([body[11], body[12], body[13], body[14]]) as u64;
                let name_size = u16::from_le_bytes([body[26], body[27]]) as usize;
                let mut name_off = 32usize;
                let mut pack_size = pack_low;
                let mut unp_size = unp_low;

                // LHD_LARGE (0x0100): high 32-bit pack/unp sizes follow at offset 32..40
                if (flags & 0x0100) != 0 && body.len() >= 40 {
                    let pack_hi = u32::from_le_bytes([body[32], body[33], body[34], body[35]]) as u64;
                    let unp_hi = u32::from_le_bytes([body[36], body[37], body[38], body[39]]) as u64;
                    pack_size |= pack_hi << 32;
                    unp_size |= unp_hi << 32;
                    name_off = 40;
                }
                add_size = pack_size;

                if (flags & 0x0004) != 0 {
                    is_encrypted = true;
                }
                let is_dir = (flags & 0x00E0) == 0x00E0;

                if name_off + name_size <= body.len() && name_size > 0 {
                    let raw = &body[name_off..name_off + name_size];
                    let ascii_part = raw.split(|&b| b == 0).next().unwrap_or(raw);
                    let decoded = decode_text_smart(ascii_part, false).0;
                    let clean = decoded.trim_start_matches("./").replace('\\', "/");
                    if !clean.is_empty() && !clean.starts_with("__MACOSX/") {
                        total_bytes = total_bytes.saturating_add(unp_size);
                        if entries.len() < max_entries {
                            entries.push(ArchiveEntry {
                                id: clean.clone(),
                                path: clean,
                                is_directory: is_dir,
                                uncompressed_size: unp_size,
                            });
                        }
                    }
                }
            }
        } else if (flags & 0x8000) != 0 && hdr_size >= 11 {
            let mut sz = [0u8; 4];
            if f.read_exact(&mut sz).is_ok() {
                add_size = u32::from_le_bytes(sz) as u64;
            }
        }

        let next_offset = offset.saturating_add(hdr_size).saturating_add(add_size);
        if next_offset <= offset {
            break;
        }
        offset = next_offset;
    }

    Ok(ArchiveListing {
        entries,
        total_uncompressed_bytes: total_bytes,
        is_encrypted,
        format_note: Some("RAR4".into()),
        truncated: false,
    })
}

/// Decode `tar.exe` (`bsdtar`) stdout/stderr respecting Windows active ANSI codepage (CP936/CP932/CP949/CP950)
/// instead of blindly calling `String::from_utf8_lossy`.
fn decode_bsdtar_output(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    if let Some(cp) = system_ansi_codepage() {
        if let Some(decoded) = decode_windows_codepage(bytes, cp) {
            return decoded;
        }
    }
    decode_text_smart(bytes, false).0
}

/// List entries in ZIP / TAR / TGZ / 7Z / RAR / GZ / XZ / ZST using pure-Rust fast readers first
/// (sub-500ms even on multi-GB archives, zero external tool dependency on Win10 & Win11),
/// falling back to system bsdtar only for legacy exotic formats (CAB / LZH / ISO / BZ2).
pub fn list_archive_entries(path: &Path, max_entries: usize) -> Result<ArchiveListing, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    if is_zip_container(&ext) {
        if let Ok(listing) = list_zip_entries(path, max_entries) {
            return Ok(listing);
        }
    }

    // 1. Pure-Rust fast O(1)-seek / streaming readers for all core archive formats
    match ext.as_str() {
        "tar" => {
            if let Ok(listing) = list_tar_seekable(path, max_entries) {
                return Ok(listing);
            }
        }
        "tgz" | "gz" => {
            if let Ok(file) = File::open(path) {
                let dec = flate2::read::MultiGzDecoder::new(BufReader::with_capacity(64 * 1024, file));
                if let Ok(listing) = list_tar_from_reader(dec, max_entries, "TAR.GZ", STREAM_LIST_BUDGET) {
                    if !listing.entries.is_empty() {
                        return Ok(listing);
                    }
                }
            }
        }
        "txz" | "xz" => {
            if let Ok(file) = File::open(path) {
                let dec = lzma_rust2::XzReader::new(BufReader::with_capacity(64 * 1024, file), true);
                if let Ok(listing) = list_tar_from_reader(dec, max_entries, "TAR.XZ", STREAM_LIST_BUDGET) {
                    if !listing.entries.is_empty() {
                        return Ok(listing);
                    }
                }
            }
        }
        "tzst" | "zst" => {
            if let Ok(file) = File::open(path) {
                if let Ok(dec) = ruzstd::decoding::StreamingDecoder::new(BufReader::with_capacity(64 * 1024, file)) {
                    if let Ok(listing) = list_tar_from_reader(dec, max_entries, "TAR.ZST", STREAM_LIST_BUDGET) {
                        if !listing.entries.is_empty() {
                            return Ok(listing);
                        }
                    }
                }
            }
        }
        "7z" => {
            if let Ok(listing) = list_7z_entries(path, max_entries) {
                return Ok(listing);
            }
        }
        "rar" | "cbr" => {
            if let Ok(listing) = list_rar_entries(path, max_entries) {
                return Ok(listing);
            }
        }
        _ => {}
    }

    // 2. Fallback: native bsdtar (Windows 10/11 System32\tar.exe, macOS /usr/bin/tar)
    let tar_bin = system_tar_executable();
    let (output, stdout_capped) =
        run_hidden_command(&tar_bin, &[OsStr::new("-tvf"), path.as_os_str()])
            .map_err(|e| format!("Archive inspection failed: {e}"))?;

    if !output.status.success() && !(stdout_capped && !output.stdout.is_empty()) {
        let stderr = decode_bsdtar_output(&output.stderr);
        let encrypted = stderr.to_lowercase().contains("passphrase")
            || stderr.to_lowercase().contains("encrypted");
        if encrypted {
            return Ok(ArchiveListing {
                entries: vec![],
                total_uncompressed_bytes: 0,
                is_encrypted: true,
                format_note: Some("Encrypted archive".into()),
                truncated: false,
            });
        }
        return Err(format!(
            "Cannot inspect {} archive: {}",
            ext.to_uppercase(),
            stderr.trim()
        ));
    }

    let stdout = decode_bsdtar_output(&output.stdout);
    let mut entries = Vec::new();
    let mut total_bytes: u64 = 0;

    for line in stdout.lines() {
        if let Some((is_dir, size, name)) = parse_bsdtar_verbose_line(line) {
            let clean = name.trim_start_matches("./").replace('\\', "/");
            if clean.is_empty() || clean.starts_with("__MACOSX/") {
                continue;
            }
            total_bytes = total_bytes.saturating_add(size);
            if entries.len() < max_entries {
                entries.push(ArchiveEntry {
                    id: clean.clone(),
                    path: clean,
                    is_directory: is_dir,
                    uncompressed_size: size,
                });
            }
        }
    }

    let note = if stdout_capped {
        format!("{} (bsdtar · truncated listing)", ext.to_uppercase())
    } else {
        format!("{} (bsdtar)", ext.to_uppercase())
    };

    Ok(ArchiveListing {
        entries,
        total_uncompressed_bytes: total_bytes,
        is_encrypted: false,
        format_note: Some(note),
        truncated: stdout_capped,
    })
}

/// Stream a single entry from ANY supported archive directly to `dest_path` on disk
/// using constant memory (64 KB buffer) and ZERO file-size limit!
pub fn extract_single_entry_to_file(
    path: &Path,
    entry_path: &str,
    dest_path: &Path,
) -> Result<u64, String> {
    if !is_safe_archive_entry_path(entry_path) {
        return Err("Invalid archive entry path".into());
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    // 1. ZIP container (pure Rust streaming)
    if is_zip_container(&ext) {
        match extract_zip_entry_to_file(path, entry_path, dest_path) {
            Ok(written) => return Ok(written),
            Err(ZipExtractError::Definite(err)) => return Err(err),
            Err(ZipExtractError::NotAZip(_)) => {}
        }
    }

    // 2. Pure-Rust TAR / TGZ / TXZ / TZST streaming to file
    if matches!(ext.as_str(), "tar" | "tgz" | "gz" | "txz" | "xz" | "tzst" | "zst") {
        let extracted = match ext.as_str() {
            "tar" => File::open(path)
                .map_err(|e| format!("Failed to open TAR: {e}"))
                .and_then(|f| extract_tar_entry_to_file(BufReader::with_capacity(64 * 1024, f), entry_path, dest_path)),
            "tgz" | "gz" => File::open(path)
                .map_err(|e| format!("Failed to open GZ: {e}"))
                .and_then(|f| {
                    let dec = flate2::read::MultiGzDecoder::new(BufReader::with_capacity(64 * 1024, f));
                    extract_tar_entry_to_file(dec, entry_path, dest_path)
                }),
            "txz" | "xz" => File::open(path)
                .map_err(|e| format!("Failed to open XZ: {e}"))
                .and_then(|f| {
                    let dec = lzma_rust2::XzReader::new(BufReader::with_capacity(64 * 1024, f), true);
                    extract_tar_entry_to_file(dec, entry_path, dest_path)
                }),
            "tzst" | "zst" => File::open(path)
                .map_err(|e| format!("Failed to open ZST: {e}"))
                .and_then(|f| {
                    let dec = ruzstd::decoding::StreamingDecoder::new(BufReader::with_capacity(64 * 1024, f))
                        .map_err(|e| format!("Invalid ZST stream: {e}"))?;
                    extract_tar_entry_to_file(dec, entry_path, dest_path)
                }),
            _ => Err("Unsupported TAR variant".into()),
        };
        if let Ok(written) = extracted {
            return Ok(written);
        }
    }

    // 3. Pure-Rust 7Z streaming to file via `sevenz-rust2`
    if ext == "7z" {
        if let Ok(written) = extract_7z_entry_to_file(path, entry_path, dest_path) {
            return Ok(written);
        }
    }

    // 4. Fallback: streaming bsdtar (`tar -xOf`) directly to `dest_path` (no 32 MB RAM cap!)
    let tar_bin = system_tar_executable();
    match run_hidden_streaming_to_file(
        &tar_bin,
        &[
            OsStr::new("-xOf"),
            path.as_os_str(),
            OsStr::new("--"),
            OsStr::new(entry_path),
        ],
        dest_path,
    ) {
        Ok(written) => Ok(written),
        Err(first_err) => {
            if !entry_path.starts_with("./") && !first_err.contains("timed out") {
                let prefixed = format!("./{entry_path}");
                if let Ok(written) = run_hidden_streaming_to_file(
                    &tar_bin,
                    &[
                        OsStr::new("-xOf"),
                        path.as_os_str(),
                        OsStr::new("--"),
                        OsStr::new(&prefixed),
                    ],
                    dest_path,
                ) {
                    return Ok(written);
                }
            }
            // For RAR on Windows 10 where System32\tar.exe lacks RAR support, try installed 7z.exe / UnRAR.exe
            #[cfg(windows)]
            if matches!(ext.as_str(), "rar" | "cbr") {
                if let Ok(written) = extract_rar_with_external_tool(path, entry_path, dest_path) {
                    return Ok(written);
                }
            }
            Err(first_err)
        }
    }
}

fn extract_tar_entry_to_file<R: Read>(
    reader: R,
    entry_path: &str,
    dest_path: &Path,
) -> Result<u64, String> {
    let target = entry_path.trim_start_matches("./").replace('\\', "/");
    let mut archive = tar::Archive::new(reader);
    let iter = archive
        .entries()
        .map_err(|e| format!("Invalid TAR stream: {e}"))?;
    for item in iter {
        let mut entry = item.map_err(|e| format!("TAR read error: {e}"))?;
        let raw_path = entry.path_bytes().into_owned();
        let decoded = if let Ok(s) = std::str::from_utf8(&raw_path) {
            s.to_string()
        } else {
            decode_text_smart(&raw_path, false).0
        };
        let clean = decoded.trim_start_matches("./").replace('\\', "/");
        if clean == target {
            let mut out = File::create(dest_path)
                .map_err(|e| format!("Failed creating temp preview file: {e}"))?;
            let written = std::io::copy(&mut entry, &mut out)
                .map_err(|e| format!("Failed extracting TAR entry: {e}"))?;
            let _ = out.flush();
            return Ok(written);
        }
    }
    Err(format!("Entry not found in TAR: {entry_path}"))
}

fn extract_7z_entry_to_file(
    path: &Path,
    entry_path: &str,
    dest_path: &Path,
) -> Result<u64, String> {
    let target = entry_path.trim_start_matches("./").replace('\\', "/");
    let mut reader = sevenz_rust2::ArchiveReader::open(path, sevenz_rust2::Password::empty())
        .map_err(|e| format!("Failed opening 7Z archive: {e}"))?;
    let mut extracted_bytes: Option<u64> = None;
    let mut write_err: Option<String> = None;

    let res = reader.for_each_entries(|entry, data_reader| {
        let clean = entry.name().trim_start_matches("./").replace('\\', "/");
        if clean == target {
            match File::create(dest_path) {
                Ok(mut out) => match std::io::copy(data_reader, &mut out) {
                    Ok(n) => {
                        let _ = out.flush();
                        extracted_bytes = Some(n);
                    }
                    Err(e) => {
                        write_err = Some(format!("Failed writing 7Z entry: {e}"));
                    }
                },
                Err(e) => {
                    write_err = Some(format!("Failed creating temp file: {e}"));
                }
            }
            return Ok(false); // stop immediately after target entry is extracted
        }
        Ok(true)
    });

    if let Some(err) = write_err {
        let _ = std::fs::remove_file(dest_path);
        return Err(err);
    }
    if let Some(n) = extracted_bytes {
        return Ok(n);
    }
    match res {
        Ok(_) => Err(format!("Entry not found in 7Z: {entry_path}")),
        Err(e) => Err(format!("Failed reading 7Z archive: {e}")),
    }
}

#[cfg(windows)]
fn extract_rar_with_external_tool(
    path: &Path,
    entry_path: &str,
    dest_path: &Path,
) -> Result<u64, String> {
    let candidates = [
        PathBuf::from(r"C:\Program Files\7-Zip\7z.exe"),
        PathBuf::from(r"C:\Program Files (x86)\7-Zip\7z.exe"),
        PathBuf::from(r"C:\Program Files\WinRAR\UnRAR.exe"),
        PathBuf::from(r"C:\Program Files (x86)\WinRAR\UnRAR.exe"),
    ];
    for tool in candidates {
        if !tool.is_file() {
            continue;
        }
        let lower = tool.to_string_lossy().to_lowercase();
        let res = if lower.ends_with("7z.exe") {
            run_hidden_streaming_to_file(
                &tool,
                &[
                    OsStr::new("e"),
                    OsStr::new("-so"),
                    OsStr::new("-y"),
                    path.as_os_str(),
                    OsStr::new("--"),
                    OsStr::new(entry_path),
                ],
                dest_path,
            )
        } else {
            run_hidden_streaming_to_file(
                &tool,
                &[
                    OsStr::new("p"),
                    OsStr::new("-inul"),
                    OsStr::new("-p-"),
                    path.as_os_str(),
                    OsStr::new("--"),
                    OsStr::new(entry_path),
                ],
                dest_path,
            )
        };
        if res.is_ok() {
            return res;
        }
    }
    Err("No RAR extractor available on this system".into())
}

fn run_hidden_streaming_to_file<S: AsRef<OsStr>>(
    program: S,
    args: &[&OsStr],
    dest_path: &Path,
) -> Result<u64, String> {
    let mut cmd = build_hidden_command(program, args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed launching archive extractor: {e}"))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed capturing extractor stdout".to_string())?;
    let stderr_pipe = child.stderr.take();

    let stderr_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut err_buf = Vec::new();
        if let Some(sp) = stderr_pipe {
            let _ = sp.take(16 * 1024).read_to_end(&mut err_buf);
        }
        err_buf
    });

    let dest_owned = dest_path.to_path_buf();
    let stdout_handle = std::thread::spawn(move || -> Result<u64, String> {
        let mut out = File::create(&dest_owned)
            .map_err(|e| format!("Failed creating temp preview file: {e}"))?;
        let mut chunk = [0u8; 65_536];
        let mut total: u64 = 0;
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    out.write_all(&chunk[..n])
                        .map_err(|e| format!("Error writing extracted entry: {e}"))?;
                    total = total.saturating_add(n as u64);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("Error reading extracted entry: {e}")),
            }
        }
        let _ = out.flush();
        Ok(total)
    });

    let started = Instant::now();
    let mut timed_out = false;
    let extract_timeout = Duration::from_secs(45);
    let status = loop {
        match child
            .try_wait()
            .map_err(|e| format!("Failed waiting for extractor: {e}"))?
        {
            Some(st) => break st,
            None => {
                if started.elapsed() >= extract_timeout {
                    timed_out = true;
                    let _ = child.kill();
                    break child
                        .wait()
                        .map_err(|e| format!("Failed waiting for extractor: {e}"))?;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    };

    let read_res = stdout_handle
        .join()
        .map_err(|_| "Archive extractor writer thread panicked".to_string())?;
    let err_buf = stderr_handle.join().unwrap_or_default();

    if timed_out {
        let _ = std::fs::remove_file(dest_path);
        return Err("Archive extraction timed out".into());
    }

    let written = read_res?;
    if !status.success() {
        let _ = std::fs::remove_file(dest_path);
        let err_msg = decode_bsdtar_output(&err_buf).trim().to_string();
        return Err(if err_msg.is_empty() {
            "Failed to extract archive entry".into()
        } else {
            format!("Failed to extract entry: {err_msg}")
        });
    }

    Ok(written)
}

/// Extract a single entry from ZIP or bsdtar archive with strict streaming byte cap and `--` flag guard.
pub fn extract_single_entry(
    path: &Path,
    entry_path: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    if is_zip_container(&ext) {
        match extract_zip_entry_classified(path, entry_path, max_bytes) {
            Ok(data) => return Ok(data),
            Err(ZipExtractError::Definite(err)) => return Err(err),
            Err(ZipExtractError::NotAZip(_)) => {
                // Only fall back to bsdtar when the file is not a valid ZIP container.
            }
        }
    }

    // Security: reject path traversal / absolute paths while permitting benign `..` inside filenames
    if !is_safe_archive_entry_path(entry_path) {
        return Err("Invalid archive entry path".into());
    }

    let tar_bin = system_tar_executable();
    // Stream stdout in 64 KB chunks and kill immediately if output exceeds `max_bytes`
    // Pass `--` before `entry_path` so entries starting with `-` cannot be interpreted as tar flags.
    match run_hidden_streaming_bounded(
        &tar_bin,
        &[
            OsStr::new("-xOf"),
            path.as_os_str(),
            OsStr::new("--"),
            OsStr::new(entry_path),
        ],
        max_bytes,
    ) {
        Ok(data) => Ok(data),
        Err(first_err) => {
            // Standard tarballs created via `tar -czf out.tgz .` store `./`-prefixed member names;
            // retry with `./` prefix if the clean display path was not matched directly.
            if !entry_path.starts_with("./")
                && !first_err.contains("exceeds")
                && !first_err.contains("timed out")
            {
                let prefixed = format!("./{entry_path}");
                if let Ok(data) = run_hidden_streaming_bounded(
                    &tar_bin,
                    &[
                        OsStr::new("-xOf"),
                        path.as_os_str(),
                        OsStr::new("--"),
                        OsStr::new(&prefixed),
                    ],
                    max_bytes,
                ) {
                    return Ok(data);
                }
            }
            Err(first_err)
        }
    }
}

/// Session-isolated temporary sandbox directory (`%TEMP%/PeekSortArchivePreview/<session_id>`)
pub fn archive_temp_dir(session_id: &str) -> PathBuf {
    let safe_id: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let folder = if safe_id.is_empty() {
        "default".to_string()
    } else {
        safe_id
    };
    std::env::temp_dir()
        .join("PeekSortArchivePreview")
        .join(folder)
}

pub fn cleanup_archive_temp(session_id: Option<&str>) {
    crate::preview::clear_archive_temp_slots(session_id);
    let root = std::env::temp_dir().join("PeekSortArchivePreview");
    match session_id {
        Some(id) => {
            let dir = archive_temp_dir(id);
            let _ = std::fs::remove_dir_all(dir);
        }
        None => {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

fn system_tar_executable() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(sys_root) = std::env::var_os("SystemRoot") {
            let candidate = PathBuf::from(sys_root).join("System32").join("tar.exe");
            if candidate.exists() {
                return candidate;
            }
        }
        PathBuf::from("tar.exe")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/usr/bin/tar")
    }
}

fn build_hidden_command<S: AsRef<OsStr>>(program: S, args: &[&OsStr]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn run_hidden_command<S: AsRef<OsStr>>(
    program: S,
    args: &[&OsStr],
) -> std::io::Result<(std::process::Output, bool)> {
    const MAX_LISTING_STDOUT: usize = 16 * 1024 * 1024;
    let mut cmd = build_hidden_command(program, args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let capped = Arc::new(AtomicBool::new(false));
    let capped_flag = capped.clone();

    let stdout_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(p) = stdout_pipe {
            let _ = p
                .take((MAX_LISTING_STDOUT + 1) as u64)
                .read_to_end(&mut buf);
            if buf.len() > MAX_LISTING_STDOUT {
                buf.truncate(MAX_LISTING_STDOUT);
                capped_flag.store(true, Ordering::Relaxed);
            }
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(p) = stderr_pipe {
            let _ = p.take(64 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let started = Instant::now();
    let status = loop {
        if capped.load(Ordering::Relaxed) {
            let _ = child.kill();
            break child.wait()?;
        }
        match child.try_wait()? {
            Some(st) => break st,
            None => {
                if started.elapsed() >= TAR_COMMAND_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "Archive inspection timed out",
                    ));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok((
        std::process::Output {
            status,
            stdout,
            stderr,
        },
        capped.load(Ordering::Relaxed),
    ))
}

fn run_hidden_streaming_bounded<S: AsRef<OsStr>>(
    program: S,
    args: &[&OsStr],
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let mut cmd = build_hidden_command(program, args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed launching archive extractor: {e}"))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed capturing extractor stdout".to_string())?;
    let stderr_pipe = child.stderr.take();

    // Drain stderr concurrently on a background thread to avoid Windows 4 KB pipe deadlocks.
    let stderr_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut err_buf = Vec::new();
        if let Some(sp) = stderr_pipe {
            let _ = sp.take(16 * 1024).read_to_end(&mut err_buf);
        }
        err_buf
    });

    let exceeded = Arc::new(AtomicBool::new(false));
    let exceeded_flag = exceeded.clone();
    let stdout_handle = std::thread::spawn(move || -> Result<Vec<u8>, String> {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 65_536];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if (buffer.len() as u64).saturating_add(n as u64) > max_bytes {
                        exceeded_flag.store(true, Ordering::Relaxed);
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("Error reading extracted entry: {e}")),
            }
        }
        Ok(buffer)
    });

    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        if exceeded.load(Ordering::Relaxed) {
            let _ = child.kill();
            break child
                .wait()
                .map_err(|e| format!("Failed waiting for extractor: {e}"))?;
        }
        match child
            .try_wait()
            .map_err(|e| format!("Failed waiting for extractor: {e}"))?
        {
            Some(st) => break st,
            None => {
                if started.elapsed() >= TAR_COMMAND_TIMEOUT {
                    timed_out = true;
                    let _ = child.kill();
                    break child
                        .wait()
                        .map_err(|e| format!("Failed waiting for extractor: {e}"))?;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    };

    let read_res = stdout_handle
        .join()
        .map_err(|_| "Archive extractor reader thread panicked".to_string())?;
    let err_buf = stderr_handle.join().unwrap_or_default();

    if exceeded.load(Ordering::Relaxed) {
        return Err(format!(
            "Entry exceeds {} MB preview cap",
            max_bytes / (1024 * 1024)
        ));
    }
    if timed_out {
        return Err("Archive extraction timed out".into());
    }

    let buffer = read_res?;
    if !status.success() {
        let err_msg = decode_bsdtar_output(&err_buf).trim().to_string();
        return Err(if err_msg.is_empty() {
            "Failed to extract archive entry".into()
        } else {
            format!("Failed to extract entry: {err_msg}")
        });
    }

    Ok(buffer)
}

fn is_hh_mm(tok: &str) -> bool {
    let b = tok.as_bytes();
    b.len() == 5
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
}

fn is_iso_date(tok: &str) -> bool {
    let b = tok.as_bytes();
    b.len() == 10
        && b[0..4].iter().all(|c| c.is_ascii_digit())
        && b[4] == b'-'
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[7] == b'-'
        && b[8..10].iter().all(|c| c.is_ascii_digit())
}

fn is_year_token(tok: &str) -> bool {
    tok.len() == 4
        && tok.bytes().all(|b| b.is_ascii_digit())
        && tok
            .parse::<u32>()
            .map(|y| (1970..=2100).contains(&y))
            .unwrap_or(false)
}

fn parse_bsdtar_verbose_line(line: &str) -> Option<(bool, u64, String)> {
    // Handles both bsdtar (`-rw-r--r--  0 Domain Users  12345 Dec  7 03:00 path/file.txt`)
    // and GNU tar (`-rw-r--r-- user/group 12345 2025-12-07 03:00 path/file.txt`) + symlinks.
    let trimmed = line.trim_end_matches(&['\r', '\n'][..]).trim_start();
    if trimmed.len() < 15 {
        return None;
    }
    let is_dir = trimmed.starts_with('d');
    let is_symlink = trimmed.starts_with('l');

    // Collect whitespace-delimited token spans `(start_byte, text)`
    let mut tokens: Vec<(usize, &str)> = Vec::new();
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i > start {
            tokens.push((start, &trimmed[start..i]));
        }
    }

    if tokens.len() < 6 {
        return None;
    }

    let mut parsed: Option<(u64, &str)> = None;

    // 1. GNU tar ISO format: `<mode> <owner/group> <size> YYYY-MM-DD HH:MM <name>`
    for k in 3..tokens.len().saturating_sub(2) {
        if is_iso_date(tokens[k].1) && is_hh_mm(tokens[k + 1].1) {
            if let Ok(sz) = tokens[k - 1].1.parse::<u64>() {
                let name_start = tokens[k + 2].0;
                parsed = Some((sz, &trimmed[name_start..]));
                break;
            }
        }
    }

    // 2. bsdtar / POSIX format: `<mode> <links> <owner...> <group...> <size> <Mon> <day> <HH:MM|YYYY> <name>`
    if parsed.is_none() {
        for k in 5..tokens.len().saturating_sub(1) {
            if is_hh_mm(tokens[k].1) || is_year_token(tokens[k].1) {
                let day_ok = tokens[k - 1]
                    .1
                    .trim_end_matches('日')
                    .parse::<u32>()
                    .map(|d| (1..=31).contains(&d))
                    .unwrap_or(false);
                if day_ok {
                    if let Ok(sz) = tokens[k - 3].1.parse::<u64>() {
                        let name_start = tokens[k + 1].0;
                        parsed = Some((sz, &trimmed[name_start..]));
                        break;
                    }
                }
            }
        }
    }

    // 3. Fallback: classic 9th field
    if parsed.is_none() && tokens.len() >= 9 {
        let sz = tokens[4].1.parse::<u64>().unwrap_or(0);
        let name_start = tokens[8].0;
        parsed = Some((sz, &trimmed[name_start..]));
    }

    let (size, raw_name) = parsed?;
    let name = if is_symlink {
        raw_name
            .split_once(" -> ")
            .map(|(lhs, _)| lhs)
            .unwrap_or(raw_name)
    } else {
        raw_name
    };
    Some((is_dir, size, name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_archive_entry_paths_safely() {
        assert!(is_safe_archive_entry_path("docs/report..v2.pdf"));
        assert!(is_safe_archive_entry_path("-weird-leading-dash.txt"));
        assert!(!is_safe_archive_entry_path("../secret.txt"));
        assert!(!is_safe_archive_entry_path("a/../../etc/passwd"));
        assert!(!is_safe_archive_entry_path("/etc/passwd"));
        assert!(!is_safe_archive_entry_path("C:\\Windows\\win.ini"));
        assert!(!is_safe_archive_entry_path("c:relative.txt"));
        assert!(!is_safe_archive_entry_path(""));
    }

    #[test]
    fn zip_extraction_enforces_byte_limit_and_handles_corrupt_archive() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("test.zip");
        {
            let f = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("中文/small.txt", opts).unwrap();
            zw.write_all("你好PeekSort".as_bytes()).unwrap();
            zw.start_file("bomb.bin", opts).unwrap();
            zw.write_all(&vec![b'A'; 4096]).unwrap();
            zw.finish().unwrap();
        }
        let ok = extract_zip_entry(&zip_path, "中文/small.txt", 1024).unwrap();
        assert_eq!(ok, "你好PeekSort".as_bytes());
        let err = extract_zip_entry(&zip_path, "bomb.bin", 1024);
        assert!(err.is_err());

        let corrupt_path = dir.path().join("corrupt.zip");
        std::fs::write(&corrupt_path, b"PK\x03\x04not a real zip").unwrap();
        assert!(list_zip_entries(&corrupt_path, 100).is_err());
    }

    #[test]
    fn parses_bsdtar_and_gnu_tar_verbose_lines_with_spaces_and_symlinks() {
        let bsdtar_line =
            "-rw-r--r--  0 John Doe Domain Users 12345 Dec  7 03:00 项目/报告 v2.pdf";
        let (is_dir, sz, name) = parse_bsdtar_verbose_line(bsdtar_line).unwrap();
        assert!(!is_dir);
        assert_eq!(sz, 12345);
        assert_eq!(name, "项目/报告 v2.pdf");

        let gnu_line = "-rw-r--r-- root/root 9876 2025-12-07 03:00 ./src/main.rs";
        let (is_dir2, sz2, name2) = parse_bsdtar_verbose_line(gnu_line).unwrap();
        assert!(!is_dir2);
        assert_eq!(sz2, 9876);
        assert_eq!(name2, "./src/main.rs");

        let sym_line = "lrwxrwxrwx  0 user group 0 Dec  7 2025 docs/latest -> docs/v2.md";
        let (_, _, sym_name) = parse_bsdtar_verbose_line(sym_line).unwrap();
        assert_eq!(sym_name, "docs/latest");
    }

    #[test]
    fn extracts_infozip_unicode_path_and_archive_level_gbk_consensus() {
        let raw_cp437 = b"legacy_name.txt";
        let utf8_name = "中文目录/合同.pdf".as_bytes();
        let mut extra = Vec::new();
        extra.extend_from_slice(&0x7075u16.to_le_bytes());
        extra.extend_from_slice(&((5 + utf8_name.len()) as u16).to_le_bytes());
        extra.push(1u8); // version
        extra.extend_from_slice(&crc32_ieee(raw_cp437).to_le_bytes());
        extra.extend_from_slice(utf8_name);
        assert_eq!(
            extract_infozip_unicode_path(&extra, raw_cp437).as_deref(),
            Some("中文目录/合同.pdf")
        );

        // Archive-level consensus decodes short GBK folder & long GBK child identically!
        let (dir_gbk, _, _) = GB18030.encode("文档/");
        let (file_gbk, _, _) = GB18030.encode("文档/项目需求说明书.docx");
        let enc = detect_zip_legacy_encoding(&[dir_gbk.to_vec(), file_gbk.to_vec()], Some("zh-Hans"));
        assert_eq!(enc, ZipLegacyEncoding::Encoding(GB18030));
        assert_eq!(resolve_zip_entry_name(&dir_gbk, None, enc), "文档/");
        assert_eq!(
            resolve_zip_entry_name(&file_gbk, None, enc),
            "文档/项目需求说明书.docx"
        );

        // Western CP437 filename ("café.txt")
        let cp437_entry = vec![b'c', b'a', b'f', 0x82, b'.', b't', b'x', b't'];
        let w_enc = detect_zip_legacy_encoding(&[cp437_entry.clone()], Some("en"));
        assert_eq!(w_enc, ZipLegacyEncoding::Cp437);
        assert_eq!(resolve_zip_entry_name(&cp437_entry, None, w_enc), "café.txt");
    }

    #[test]
    fn sequential_tarball_listing_respects_entry_and_decompressed_byte_budget() {
        // Build a valid `.tar.gz` containing 20 entries where entry #1 has a 256 KB payload
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let big = vec![b'A'; 256 * 1024];
            let mut h0 = tar::Header::new_gnu();
            h0.set_size(big.len() as u64);
            h0.set_mode(0o644);
            h0.set_cksum();
            builder.append_data(&mut h0, "huge_first.bin", &big[..]).unwrap();

            for i in 1..20 {
                let body = format!("entry-{i}\n");
                let mut h = tar::Header::new_gnu();
                h.set_size(body.len() as u64);
                h.set_mode(0o644);
                h.set_cksum();
                builder
                    .append_data(&mut h, format!("dir/file_{i:02}.txt"), body.as_bytes())
                    .unwrap();
            }
            builder.finish().unwrap();
        }
        let mut gz_bytes = Vec::new();
        {
            let mut enc = flate2::write::GzEncoder::new(&mut gz_bytes, flate2::Compression::fast());
            enc.write_all(&tar_bytes).unwrap();
            enc.finish().unwrap();
        }

        // 1. Tight decompressed-byte cap (16 KiB) stops right after reading entry #1 header without scanning the 256 KB body
        let t0 = Instant::now();
        let dec = flate2::read::MultiGzDecoder::new(std::io::Cursor::new(&gz_bytes));
        let capped = list_tar_from_reader_with_cap(
            dec,
            500,
            "TAR.GZ",
            Duration::from_millis(250),
            16 * 1024,
        )
        .unwrap();
        assert!(t0.elapsed() < Duration::from_millis(250));
        assert!(capped.truncated);
        assert_eq!(capped.entries.len(), 1);
        assert_eq!(capped.entries[0].path, "huge_first.bin");
        assert!(capped
            .format_note
            .as_deref()
            .unwrap_or_default()
            .contains("streaming preview"));

        // 2. Entry-count cap stops promptly with truncated = true
        let dec2 = flate2::read::MultiGzDecoder::new(std::io::Cursor::new(&gz_bytes));
        let entry_capped = list_tar_from_reader_with_cap(
            dec2,
            5,
            "TAR.GZ",
            Duration::from_millis(250),
            STREAM_LIST_MAX_DECOMPRESSED_BYTES,
        )
        .unwrap();
        assert!(entry_capped.truncated);
        assert_eq!(entry_capped.entries.len(), 5);
    }
}
