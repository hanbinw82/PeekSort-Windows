use crate::byte_source::{ByteSource, ByteSourceError};
use encoding_rs::{Encoding, GB18030, SHIFT_JIS, UTF_16BE, UTF_16LE, WINDOWS_1252};
use serde::{Deserialize, Serialize};

/// Hard safety cap on a single virtual viewport read (1 MiB) to guarantee O(1) memory.
pub const MAX_VIRTUAL_TEXT_WINDOW_BYTES: usize = 1024 * 1024;
/// Default viewport byte size (64 KiB).
pub const DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES: usize = 64 * 1024;
/// Default maximum lines returned per viewport.
pub const DEFAULT_VIRTUAL_TEXT_MAX_LINES: usize = 400;
/// Maximum forward lookahead when aligning a non-zero offset to the next newline.
const MAX_LINE_ALIGN_LOOKAHEAD: usize = 4096;

/// Request parameters for reading a bounded viewport from a potentially multi-GB text file.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualTextOptions {
    pub offset: u64,
    pub max_bytes: usize,
    pub max_lines: usize,
    pub align_to_line_boundary: bool,
}

impl Default for VirtualTextOptions {
    fn default() -> Self {
        Self {
            offset: 0,
            max_bytes: DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES,
            max_lines: DEFAULT_VIRTUAL_TEXT_MAX_LINES,
            align_to_line_boundary: true,
        }
    }
}

/// Detected text encoding for a virtual viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DetectedEncoding {
    #[serde(rename = "UTF-8")]
    Utf8,
    #[serde(rename = "UTF-8-BOM")]
    Utf8Bom,
    #[serde(rename = "UTF-16LE")]
    Utf16Le,
    #[serde(rename = "UTF-16BE")]
    Utf16Be,
    #[serde(rename = "GB18030")]
    Gb18030,
    #[serde(rename = "Shift_JIS")]
    ShiftJis,
    #[serde(rename = "Latin-1")]
    Latin1,
    #[serde(rename = "Binary")]
    Binary,
}

/// Detected line ending convention inside the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineEndingStyle {
    #[serde(rename = "LF")]
    Lf,
    #[serde(rename = "CRLF")]
    CrLf,
    #[serde(rename = "CR")]
    Cr,
    #[serde(rename = "Mixed")]
    Mixed,
    #[serde(rename = "None")]
    None,
}

/// Result of an O(1) byte-offset virtual text window read (matches ARCHITECTURE.md Section 6.2 + Phase 2 navigation helpers).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualTextWindow {
    pub file_size_bytes: u64,
    pub requested_offset: u64,
    pub actual_start_offset: u64,
    pub prev_offset: u64,
    pub next_offset: u64,
    pub has_more_before: bool,
    pub has_more_after: bool,
    pub progress_ratio: f64,
    pub eof: bool,
    pub encoding: DetectedEncoding,
    pub newline_style: LineEndingStyle,
    pub line_count: usize,
    pub lines: Vec<String>,
    pub bytes_read: usize,
    pub is_binary_likely: bool,
}

impl VirtualTextWindow {
    /// Joins the viewport lines with `\n` for UI views expecting a single text block.
    pub fn joined_text(&self) -> String {
        self.lines.join("\n")
    }
}

/// Stateless O(1) virtual text viewport reader.
pub struct VirtualTextViewportProvider;

impl VirtualTextViewportProvider {
    /// Jumps directly to a normalized `0.0..=1.0` byte ratio in O(1) time and memory.
    ///
    /// - `ratio <= 0.0` reads from offset `0`.
    /// - `ratio >= 1.0` reads the trailing window (`file_size - max_bytes`) so users scrubbing
    ///   to 100% land cleanly on the tail of a 10GB log rather than an empty EOF screen.
    pub fn read_window_at_ratio(
        source: &dyn ByteSource,
        ratio: f64,
        max_bytes: usize,
        max_lines: usize,
    ) -> Result<VirtualTextWindow, ByteSourceError> {
        let total = source.len();
        let clamped_bytes = max_bytes.clamp(1, MAX_VIRTUAL_TEXT_WINDOW_BYTES);
        let clamped_lines = max_lines.max(1);
        let clean_ratio = if ratio.is_nan() {
            0.0
        } else {
            ratio.clamp(0.0, 1.0)
        };

        let (offset, align) = if total == 0 || clean_ratio <= 0.0 {
            (0, false)
        } else if clean_ratio >= 1.0 {
            let tail_start = total.saturating_sub(clamped_bytes as u64);
            let tail = source.read_vec_at(tail_start, clamped_bytes)?;
            // Ignore a single trailing '\n' at EOF so the last `clamped_lines` lines are preserved.
            let search_slice = if tail.last() == Some(&b'\n') {
                &tail[..tail.len() - 1]
            } else {
                &tail[..]
            };
            let mut seen_newlines = 0usize;
            let mut start_in_tail: Option<usize> = None;
            for nl_pos in memchr::memrchr_iter(b'\n', search_slice) {
                seen_newlines += 1;
                if seen_newlines >= clamped_lines {
                    start_in_tail = Some(nl_pos + 1);
                    break;
                }
            }
            if let Some(rel) = start_in_tail {
                (tail_start + rel as u64, false)
            } else {
                (tail_start, tail_start > 0)
            }
        } else {
            let max_start = total.saturating_sub(1);
            let raw = ((total as f64) * clean_ratio).floor() as u64;
            let off = raw.min(max_start);
            (off, off > 0)
        };

        Self::read_window(
            source,
            VirtualTextOptions {
                offset,
                max_bytes: clamped_bytes,
                max_lines: clamped_lines,
                align_to_line_boundary: align,
            },
        )
    }

    /// Reads a bounded, UTF-8 / line-boundary-aligned text window starting near `options.offset`.
    ///
    /// Memory and I/O are strictly O(1) (`<= max_bytes + 4 KiB`), even on 10GB+ files.
    pub fn read_window(
        source: &dyn ByteSource,
        options: VirtualTextOptions,
    ) -> Result<VirtualTextWindow, ByteSourceError> {
        let file_size_bytes = source.len();
        let max_bytes = options.max_bytes.clamp(1, MAX_VIRTUAL_TEXT_WINDOW_BYTES);
        let max_lines = options.max_lines.max(1);

        if file_size_bytes == 0 || options.offset >= file_size_bytes {
            let clamped = options.offset.min(file_size_bytes);
            let has_more_before = clamped > 0 && file_size_bytes > 0;
            let prev_offset = clamped.saturating_sub(max_bytes as u64);
            let progress_ratio = if file_size_bytes == 0 { 0.0 } else { 1.0 };
            return Ok(VirtualTextWindow {
                file_size_bytes,
                requested_offset: options.offset,
                actual_start_offset: clamped,
                prev_offset,
                next_offset: clamped,
                has_more_before,
                has_more_after: false,
                progress_ratio,
                eof: true,
                encoding: DetectedEncoding::Utf8,
                newline_style: LineEndingStyle::None,
                line_count: 0,
                lines: Vec::new(),
                bytes_read: 0,
                is_binary_likely: false,
            });
        }

        // Probe first 4 bytes for BOM so mid-file jumps know UTF-16 / UTF-8 BOM.
        let head_bom = source.read_head(4)?;
        let bom_encoding = detect_bom(&head_bom);
        let bom_len: u64 = match bom_encoding {
            Some(DetectedEncoding::Utf8Bom) => 3,
            Some(DetectedEncoding::Utf16Le) | Some(DetectedEncoding::Utf16Be) => 2,
            _ => 0,
        };

        // Read 1 byte prior to requested offset (when offset > 0) to know if we are
        // already positioned right at the start of a line.
        let (prev_byte, mut start_offset) = if options.offset > 0 {
            let mut b = [0u8; 1];
            let n = source.read_at(options.offset - 1, &mut b)?;
            (if n == 1 { Some(b[0]) } else { None }, options.offset)
        } else {
            (None, bom_len.min(file_size_bytes))
        };

        // Ensure UTF-16 reads stay 2-byte aligned.
        let is_utf16 = matches!(
            bom_encoding,
            Some(DetectedEncoding::Utf16Le) | Some(DetectedEncoding::Utf16Be)
        );
        if is_utf16 && start_offset % 2 != 0 && start_offset + 1 <= file_size_bytes {
            start_offset += 1;
        }

        // Read bounded raw slice with a small extra margin for alignment / UTF-8 boundary.
        let read_len = (max_bytes + 4).min(MAX_VIRTUAL_TEXT_WINDOW_BYTES + 4);
        let raw = source.read_vec_at(start_offset, read_len)?;

        if raw.is_empty() {
            let has_more_before = start_offset > bom_len;
            return Ok(VirtualTextWindow {
                file_size_bytes,
                requested_offset: options.offset,
                actual_start_offset: start_offset,
                prev_offset: start_offset.saturating_sub(max_bytes as u64),
                next_offset: start_offset,
                has_more_before,
                has_more_after: false,
                progress_ratio: compute_progress_ratio(
                    start_offset,
                    file_size_bytes,
                    bom_len,
                    true,
                ),
                eof: true,
                encoding: bom_encoding.unwrap_or(DetectedEncoding::Utf8),
                newline_style: LineEndingStyle::None,
                line_count: 0,
                lines: Vec::new(),
                bytes_read: 0,
                is_binary_likely: false,
            });
        }

        if let Some(enc @ (DetectedEncoding::Utf16Le | DetectedEncoding::Utf16Be)) = bom_encoding {
            return Ok(decode_utf16_window(
                &raw,
                enc,
                options.offset,
                start_offset,
                file_size_bytes,
                bom_len,
                max_bytes,
                max_lines,
            ));
        }

        // Compute leading skip inside `raw` to align cleanly to a line or UTF-8 char boundary.
        let mut slice_start = 0usize;
        if options.offset > 0 && prev_byte != Some(b'\n') {
            if options.align_to_line_boundary {
                let search_end = raw.len().min(MAX_LINE_ALIGN_LOOKAHEAD);
                if let Some(nl_pos) = memchr::memchr(b'\n', &raw[..search_end]) {
                    if nl_pos + 1 < raw.len() {
                        slice_start = nl_pos + 1;
                    }
                } else {
                    slice_start = skip_utf8_continuation_bytes(&raw);
                }
            } else {
                slice_start = skip_utf8_continuation_bytes(&raw);
            }
        }

        let actual_start_offset = start_offset + slice_start as u64;
        let window_limit = (raw.len() - slice_start).min(max_bytes);
        let mut slice_end = slice_start + window_limit;

        // Limit to `max_lines` using SIMD-accelerated newline scanning.
        let candidate = &raw[slice_start..slice_end];
        let mut newline_count = 0usize;
        let mut truncated_by_lines = false;
        for nl_idx in memchr::memchr_iter(b'\n', candidate) {
            newline_count += 1;
            if newline_count >= max_lines {
                slice_end = slice_start + nl_idx + 1;
                truncated_by_lines = true;
                break;
            }
        }

        // Trim any incomplete trailing UTF-8 multibyte sequence when not at EOF.
        let hit_eof = actual_start_offset + (slice_end - slice_start) as u64 >= file_size_bytes;
        if !hit_eof && !truncated_by_lines {
            let trimmed = trim_incomplete_utf8_tail(&raw[slice_start..slice_end]);
            slice_end = slice_start + trimmed.len();
        }

        let final_bytes = &raw[slice_start..slice_end];
        let next_offset = actual_start_offset + final_bytes.len() as u64;
        let eof = next_offset >= file_size_bytes;
        let has_more_before = actual_start_offset > bom_len;
        let has_more_after = !eof;
        let prev_offset = if has_more_before {
            actual_start_offset.saturating_sub(max_bytes as u64)
        } else {
            0
        };
        let progress_ratio =
            compute_progress_ratio(actual_start_offset, file_size_bytes, bom_len, eof);

        let is_binary_likely = looks_like_binary(final_bytes);
        let (encoding, decoded) = if is_binary_likely {
            (
                DetectedEncoding::Binary,
                String::from_utf8_lossy(final_bytes).into_owned(),
            )
        } else {
            decode_byte_oriented(final_bytes, bom_encoding)
        };

        let newline_style = detect_line_ending(final_bytes);
        let lines = split_lines_owned(&decoded, max_lines);
        let line_count = lines.len();

        Ok(VirtualTextWindow {
            file_size_bytes,
            requested_offset: options.offset,
            actual_start_offset,
            prev_offset,
            next_offset,
            has_more_before,
            has_more_after,
            progress_ratio,
            eof,
            encoding,
            newline_style,
            line_count,
            lines,
            bytes_read: final_bytes.len(),
            is_binary_likely,
        })
    }
}

fn compute_progress_ratio(
    actual_start_offset: u64,
    file_size_bytes: u64,
    bom_len: u64,
    eof: bool,
) -> f64 {
    if file_size_bytes == 0 {
        return 0.0;
    }
    if eof && actual_start_offset > bom_len {
        return 1.0;
    }
    if actual_start_offset <= bom_len {
        return 0.0;
    }
    ((actual_start_offset as f64) / (file_size_bytes as f64)).clamp(0.0, 1.0)
}

fn detect_bom(head: &[u8]) -> Option<DetectedEncoding> {
    if head.len() >= 3 && head[0] == 0xEF && head[1] == 0xBB && head[2] == 0xBF {
        Some(DetectedEncoding::Utf8Bom)
    } else if head.len() >= 2 && head[0] == 0xFF && head[1] == 0xFE {
        Some(DetectedEncoding::Utf16Le)
    } else if head.len() >= 2 && head[0] == 0xFE && head[1] == 0xFF {
        Some(DetectedEncoding::Utf16Be)
    } else {
        None
    }
}

fn skip_utf8_continuation_bytes(bytes: &[u8]) -> usize {
    let mut i = 0;
    while i < bytes.len().min(3) && (bytes[i] & 0b1100_0000) == 0b1000_0000 {
        i += 1;
    }
    i
}

fn trim_incomplete_utf8_tail(bytes: &[u8]) -> &[u8] {
    if bytes.is_empty() {
        return bytes;
    }
    let len = bytes.len();
    let scan_from = len.saturating_sub(4);
    for idx in (scan_from..len).rev() {
        let b = bytes[idx];
        if (b & 0b1000_0000) == 0 {
            return bytes;
        }
        if (b & 0b1100_0000) == 0b1100_0000 {
            let expected_len = if (b & 0b1111_1000) == 0b1111_0000 {
                4
            } else if (b & 0b1111_0000) == 0b1110_0000 {
                3
            } else if (b & 0b1110_0000) == 0b1100_0000 {
                2
            } else {
                1
            };
            let available = len - idx;
            if available < expected_len {
                return &bytes[..idx];
            }
            return bytes;
        }
    }
    bytes
}

fn looks_like_binary(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let sample_len = bytes.len().min(8192);
    let sample = &bytes[..sample_len];
    if memchr::memchr(0, sample).is_some() {
        return true;
    }
    let control_count = sample
        .iter()
        .filter(|&&b| b < 0x09 || (b > 0x0D && b < 0x20 && b != 0x1B))
        .count();
    control_count * 100 / sample_len > 15
}

fn decode_byte_oriented(
    bytes: &[u8],
    bom: Option<DetectedEncoding>,
) -> (DetectedEncoding, String) {
    if let Ok(valid) = std::str::from_utf8(bytes) {
        let enc = match bom {
            Some(DetectedEncoding::Utf8Bom) => DetectedEncoding::Utf8Bom,
            _ => DetectedEncoding::Utf8,
        };
        return (enc, valid.to_owned());
    }

    for (enc, tag) in [
        (GB18030, DetectedEncoding::Gb18030),
        (SHIFT_JIS, DetectedEncoding::ShiftJis),
    ] {
        let (decoded, _, had_errors) = enc.decode(bytes);
        if !had_errors {
            return (tag, decoded.into_owned());
        }
    }

    let (decoded, _, _) = WINDOWS_1252.decode(bytes);
    (DetectedEncoding::Latin1, decoded.into_owned())
}

#[allow(clippy::too_many_arguments)]
fn decode_utf16_window(
    raw: &[u8],
    enc_tag: DetectedEncoding,
    requested_offset: u64,
    actual_start_offset: u64,
    file_size_bytes: u64,
    bom_len: u64,
    max_bytes: usize,
    max_lines: usize,
) -> VirtualTextWindow {
    let even_len = (raw.len().min(max_bytes)) & !1;
    let slice = &raw[..even_len];
    let encoder: &'static Encoding = match enc_tag {
        DetectedEncoding::Utf16Be => UTF_16BE,
        _ => UTF_16LE,
    };
    let (decoded, _, _) = encoder.decode(slice);
    let mut lines = Vec::new();
    let mut byte_consumed = 0usize;
    let mut has_crlf = false;
    let mut has_lf = false;

    for chunk in decoded.split_inclusive('\n') {
        if lines.len() >= max_lines {
            break;
        }
        byte_consumed += chunk.encode_utf16().count() * 2;
        if let Some(stripped) = chunk.strip_suffix("\r\n") {
            has_crlf = true;
            lines.push(stripped.to_owned());
        } else if let Some(stripped) = chunk.strip_suffix('\n') {
            has_lf = true;
            lines.push(stripped.to_owned());
        } else {
            lines.push(chunk.to_owned());
        }
    }
    let bytes_read = byte_consumed.min(even_len);
    let next_offset = (actual_start_offset + bytes_read as u64).min(file_size_bytes);
    let eof = next_offset >= file_size_bytes;
    let has_more_before = actual_start_offset > bom_len;
    let prev_offset = if has_more_before {
        actual_start_offset.saturating_sub(max_bytes as u64)
    } else {
        0
    };
    let newline_style = match (has_crlf, has_lf) {
        (true, false) => LineEndingStyle::CrLf,
        (false, true) => LineEndingStyle::Lf,
        (true, true) => LineEndingStyle::Mixed,
        (false, false) => LineEndingStyle::None,
    };
    let line_count = lines.len();

    VirtualTextWindow {
        file_size_bytes,
        requested_offset,
        actual_start_offset,
        prev_offset,
        next_offset,
        has_more_before,
        has_more_after: !eof,
        progress_ratio: compute_progress_ratio(actual_start_offset, file_size_bytes, bom_len, eof),
        eof,
        encoding: enc_tag,
        newline_style,
        line_count,
        lines,
        bytes_read,
        is_binary_likely: false,
    }
}

fn detect_line_ending(bytes: &[u8]) -> LineEndingStyle {
    let mut crlf = 0usize;
    let mut lf = 0usize;
    let mut cr = 0usize;

    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    crlf += 1;
                    i += 2;
                    continue;
                } else {
                    cr += 1;
                }
            }
            b'\n' => lf += 1,
            _ => {}
        }
        i += 1;
    }

    match (crlf > 0, lf > 0, cr > 0) {
        (false, false, false) => LineEndingStyle::None,
        (true, false, false) => LineEndingStyle::CrLf,
        (false, true, false) => LineEndingStyle::Lf,
        (false, false, true) => LineEndingStyle::Cr,
        _ => LineEndingStyle::Mixed,
    }
}

fn split_lines_owned(text: &str, max_lines: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let estimated = memchr::memchr_iter(b'\n', text.as_bytes())
        .count()
        .saturating_add(1)
        .min(max_lines);
    let mut out = Vec::with_capacity(estimated);
    for line in text.lines().take(max_lines) {
        out.push(line.to_owned());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byte_source::MemoryByteSource;

    #[test]
    fn reads_utf8_with_line_alignment_and_navigation_helpers() {
        let mut content = String::new();
        for i in 0..500 {
            content.push_str(&format!("line-{i:04}: 你好世界 PeekSort 预览引擎\n"));
        }
        let src = MemoryByteSource::from_vec(content.into_bytes());

        // Jump right into the middle of a multi-byte CJK character.
        let win = VirtualTextViewportProvider::read_window(
            &src,
            VirtualTextOptions {
                offset: 137,
                max_bytes: 2048,
                max_lines: 20,
                align_to_line_boundary: true,
            },
        )
        .unwrap();

        assert_eq!(win.encoding, DetectedEncoding::Utf8);
        assert_eq!(win.newline_style, LineEndingStyle::Lf);
        assert!(!win.is_binary_likely);
        assert_eq!(win.line_count, 20);
        assert_eq!(win.lines.len(), 20);
        assert!(win.lines[0].starts_with("line-"));
        assert!(win.actual_start_offset > 137);
        assert!(win.has_more_before);
        assert!(win.has_more_after);
        assert_eq!(win.prev_offset, 0);
        assert!(win.progress_ratio > 0.0 && win.progress_ratio < 1.0);
        assert!(!win.eof);

        // Ratio jump to 0%, 50%, 100%
        let w0 = VirtualTextViewportProvider::read_window_at_ratio(&src, 0.0, 1024, 10).unwrap();
        assert_eq!(w0.actual_start_offset, 0);
        assert!(!w0.has_more_before);
        assert!(w0.has_more_after);
        assert_eq!(w0.progress_ratio, 0.0);

        let w50 = VirtualTextViewportProvider::read_window_at_ratio(&src, 0.5, 1024, 10).unwrap();
        assert!(w50.has_more_before);
        assert!(w50.has_more_after);
        assert!((w50.progress_ratio - 0.5).abs() < 0.05);

        let w100 = VirtualTextViewportProvider::read_window_at_ratio(&src, 1.0, 1024, 50).unwrap();
        assert!(w100.eof);
        assert!(!w100.has_more_after);
        assert!(w100.has_more_before);
        assert_eq!(w100.progress_ratio, 1.0);
        assert!(w100.lines.last().unwrap().contains("line-0499"));
    }

    #[test]
    fn detects_utf16le_bom_and_crlf() {
        let mut bytes = vec![0xFF, 0xFE];
        for ch in "Hello\r\nWorld\r\n".encode_utf16() {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        let src = MemoryByteSource::from_vec(bytes);
        let win =
            VirtualTextViewportProvider::read_window(&src, VirtualTextOptions::default()).unwrap();
        assert_eq!(win.encoding, DetectedEncoding::Utf16Le);
        assert_eq!(win.newline_style, LineEndingStyle::CrLf);
        assert_eq!(win.line_count, 2);
        assert_eq!(win.lines, vec!["Hello", "World"]);
        assert!(!win.has_more_before);
        assert!(!win.has_more_after);
        assert!(win.eof);
    }
}
