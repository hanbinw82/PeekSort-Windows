use chardetng::EncodingDetector;
use encoding_rs::{
    Encoding, BIG5, EUC_JP, EUC_KR, GB18030, GBK, ISO_2022_JP, SHIFT_JIS, UTF_16BE, UTF_16LE,
    UTF_8, WINDOWS_1252,
};

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetACP() -> u32;
}

/// Return active Windows ANSI codepage (e.g. 936 = GBK, 932 = Shift_JIS, 949 = CP949, 950 = Big5).
pub fn system_ansi_codepage() -> Option<u32> {
    #[cfg(windows)]
    {
        let cp = unsafe { GetACP() };
        if cp > 0 {
            Some(cp)
        } else {
            None
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Infer preferred regional language hint from OS locale / Windows ANSI codepage.
pub fn detect_system_preferred_lang() -> Option<&'static str> {
    if let Some(cp) = system_ansi_codepage() {
        return match cp {
            936 | 54936 => Some("zh-Hans"),
            950 => Some("zh-Hant"),
            932 => Some("ja"),
            949 => Some("ko"),
            1252 => Some("en"),
            _ => None,
        };
    }
    if let Ok(lang) = std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")) {
        let lower = lang.to_lowercase();
        if lower.starts_with("ja") {
            return Some("ja");
        } else if lower.starts_with("ko") {
            return Some("ko");
        } else if lower.contains("tw") || lower.contains("hk") || lower.contains("hant") {
            return Some("zh-Hant");
        } else if lower.starts_with("zh") {
            return Some("zh-Hans");
        }
    }
    None
}

/// Smart multi-language text decoder matching PeekSort's `EncodingDetector.swift`:
/// Handles UTF-8 / UTF-16 BOM, BOM-less UTF-16LE/BE, ISO-2022-JP, Shift_JIS / EUC-JP (Japanese),
/// CP949 / EUC-KR (Korean), Big5 (Traditional Chinese), GB18030 (Simplified Chinese), and Windows-1252.
pub fn decode_text_smart(raw: &[u8], trim_incomplete_trailing_utf8: bool) -> (String, String) {
    decode_text_smart_with_lang(raw, trim_incomplete_trailing_utf8, None)
}

/// Locale-aware smart text decoder adapting legacy encoding priority order by `preferred_lang`.
pub fn decode_text_smart_with_lang(
    raw: &[u8],
    trim_incomplete_trailing: bool,
    preferred_lang: Option<&str>,
) -> (String, String) {
    if raw.is_empty() {
        return (String::new(), "UTF-8".to_string());
    }

    // 1. Check explicit BOM first
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let slice = if trim_incomplete_trailing {
            trim_trailing_utf8(&raw[3..])
        } else {
            &raw[3..]
        };
        return (
            String::from_utf8_lossy(slice).into_owned(),
            "UTF-8 BOM".to_string(),
        );
    }
    if raw.starts_with(&[0xFF, 0xFE]) {
        let slice = if trim_incomplete_trailing {
            trim_trailing_utf16(&raw[2..], true)
        } else {
            &raw[2..]
        };
        let (cow, _, _) = UTF_16LE.decode(slice);
        return (cow.into_owned(), "UTF-16 LE".to_string());
    }
    if raw.starts_with(&[0xFE, 0xFF]) {
        let slice = if trim_incomplete_trailing {
            trim_trailing_utf16(&raw[2..], false)
        } else {
            &raw[2..]
        };
        let (cow, _, _) = UTF_16BE.decode(slice);
        return (cow.into_owned(), "UTF-16 BE".to_string());
    }

    // 2. ISO-2022-JP escape sequence detection (ESC $ B / ESC $ @ / ESC ( J)
    if contains_iso2022jp_escape(raw) {
        let (cow, _, had_errors) = ISO_2022_JP.decode(raw);
        if !had_errors {
            return (cow.into_owned(), "ISO-2022-JP".to_string());
        }
    }

    // 3. BOM-less UTF-16LE / UTF-16BE heuristic BEFORE strict UTF-8 check
    // (UTF-16LE ASCII like "H\0e\0l\0l\0o\0" is otherwise valid UTF-8 with embedded NULs!)
    if let Some((u16_enc, label)) = detect_utf16_no_bom(raw) {
        let is_le = u16_enc == UTF_16LE;
        let slice = if trim_incomplete_trailing {
            trim_trailing_utf16(raw, is_le)
        } else {
            raw
        };
        let (cow, _, _) = u16_enc.decode(slice);
        return (cow.into_owned(), label.to_string());
    }

    // 4. Strict UTF-8 check
    let candidate = if trim_incomplete_trailing {
        trim_trailing_utf8(raw)
    } else {
        raw
    };
    if let Ok(s) = std::str::from_utf8(candidate) {
        return (s.to_string(), "UTF-8".to_string());
    }

    // 5. Heuristic detection via chardetng (hinting TLD by preferred language or OS locale).
    // Always pass `last = false` so a dangling trailing multi-byte lead byte at a bounded-read
    // cutoff never disqualifies GBK/Shift_JIS/Big5/EUC-KR inside chardetng.
    let sys_lang = detect_system_preferred_lang();
    let effective_lang = preferred_lang.or(sys_lang);
    let mut detector = EncodingDetector::new();
    let sample_len = raw.len().min(64 * 1024);
    detector.feed(&raw[..sample_len], false);
    let tld_hint = tld_hint_for_lang(effective_lang);
    // Normalize `GBK` to its strict WHATWG superset `GB18030` so 4-byte GB18030 chars also decode cleanly
    let raw_guess = detector.guess(tld_hint, true);
    let enc = if raw_guess == GBK { GB18030 } else { raw_guess };

    let cjk_fallbacks = regional_legacy_cjk_encodings(effective_lang);

    // Guard: if chardetng fell back to WINDOWS_1252 (e.g. due to an isolated corrupt byte mid-file)
    // on high-byte-dense multi-byte text, prefer a low-error regional CJK decode over Latin-1 mojibake.
    if enc == WINDOWS_1252 && looks_like_multibyte_cjk_bytes(&raw[..sample_len]) {
        let mut best_cjk: Option<(String, &'static Encoding, usize)> = None;
        for &fallback in &cjk_fallbacks {
            let fb_slice = if trim_incomplete_trailing {
                trim_trailing_multibyte(raw, fallback)
            } else {
                raw
            };
            let (decoded, _, err) = fallback.decode(fb_slice);
            if !err {
                return (decoded.into_owned(), friendly_encoding_name(fallback));
            }
            let reps = count_replacement_chars(&decoded);
            let total_chars = decoded.chars().count().max(1);
            if reps <= 4 || reps.saturating_mul(50) <= total_chars {
                if best_cjk.as_ref().map(|b| reps < b.2).unwrap_or(true) {
                    best_cjk = Some((decoded.into_owned(), fallback, reps));
                }
            }
        }
        if let Some((text, chosen, _)) = best_cjk {
            return (text, friendly_encoding_name(chosen));
        }
    }

    let enc_slice = if trim_incomplete_trailing {
        trim_trailing_multibyte(raw, enc)
    } else {
        raw
    };
    let (cow, _, had_errors) = enc.decode(enc_slice);
    if !had_errors {
        return (cow.into_owned(), friendly_encoding_name(enc));
    }

    // 6. Locale-aware fallback scan for multi-byte CJK encodings ONLY.
    // CRITICAL: Never put WINDOWS_1252 here — encoding_rs::WINDOWS_1252 maps all 256 bytes with
    // zero errors (`had_errors` is ALWAYS false), so putting it in a zero-error scan would
    // silently preempt chardetng's accurate CJK/UTF-8 detection whenever a bounded/imperfect file
    // has even one invalid or truncated byte!
    for fallback in &cjk_fallbacks {
        let fb_slice = if trim_incomplete_trailing {
            trim_trailing_multibyte(raw, fallback)
        } else {
            raw
        };
        let (decoded, _, err) = fallback.decode(fb_slice);
        if !err {
            return (decoded.into_owned(), friendly_encoding_name(fallback));
        }
    }

    // 7. No zero-error legacy match: keep chardetng's detected encoding (with lossy replacement
    // for isolated bad/truncated bytes) rather than turning CJK/UTF-8 into Windows-1252 mojibake.
    let mut best_text = cow.into_owned();
    let mut best_enc = enc;
    let mut best_replacements = count_replacement_chars(&best_text);

    // If chardetng itself produced heavy corruption, check if a regional CJK encoding has far fewer errors.
    if best_replacements > 4 {
        for fallback in &cjk_fallbacks {
            if *fallback == enc {
                continue;
            }
            let fb_slice = if trim_incomplete_trailing {
                trim_trailing_multibyte(raw, fallback)
            } else {
                raw
            };
            let (decoded, _, _) = fallback.decode(fb_slice);
            let reps = count_replacement_chars(&decoded);
            if reps * 2 < best_replacements {
                best_replacements = reps;
                best_text = decoded.into_owned();
                best_enc = fallback;
            }
        }
    }

    (best_text, friendly_encoding_name(best_enc))
}

/// Decode raw bytes honoring an explicit MIME/HTML charset label when available.
pub fn decode_with_charset_hint(raw: &[u8], charset_hint: &str) -> String {
    decode_with_charset_hint_bounded(raw, charset_hint, false).0
}

/// Decode raw bytes honoring an explicit charset label, with optional trailing-byte trimming
/// and returning `(decoded_text, friendly_encoding_name)`.
pub fn decode_with_charset_hint_bounded(
    raw: &[u8],
    charset_hint: &str,
    trim_incomplete_trailing: bool,
) -> (String, String) {
    // Strip optional RFC 2231 language suffix (e.g. "UTF-8*zh-CN" -> "utf-8")
    let lower = charset_hint
        .split('*')
        .next()
        .unwrap_or(charset_hint)
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .to_lowercase();

    if !lower.is_empty() {
        if lower == "cp437" || lower == "ibm437" || lower == "437" {
            return (decode_cp437(raw), "CP437".to_string());
        }

        if let Some(enc) = resolve_charset_label(&lower) {
            let slice = if trim_incomplete_trailing {
                trim_trailing_multibyte(raw, enc)
            } else {
                raw
            };
            let (decoded, _, had_errors) = enc.decode(slice);
            if !had_errors {
                return (decoded.into_owned(), friendly_encoding_name(enc));
            }
            // Keep explicit charset with lossy decode when only isolated/truncated bytes failed
            // instead of abandoning it into Windows-1252 mojibake.
            let total_chars = decoded.chars().count().max(1);
            let replacements = count_replacement_chars(&decoded);
            if replacements <= 4 || replacements.saturating_mul(20) <= total_chars {
                return (decoded.into_owned(), friendly_encoding_name(enc));
            }
        }
    }
    decode_text_smart(raw, trim_incomplete_trailing)
}

/// Decode HTML / XML bytes honoring `<meta charset="...">`, `<meta http-equiv="Content-Type" content="...; charset=...">`,
/// or `<?xml ... encoding="..."?>` declarations when present.
pub fn decode_bytes_with_html_charset(
    raw: &[u8],
    trim_incomplete_trailing: bool,
) -> (String, String) {
    if raw.starts_with(&[0xEF, 0xBB, 0xBF])
        || raw.starts_with(&[0xFF, 0xFE])
        || raw.starts_with(&[0xFE, 0xFF])
    {
        return decode_text_smart(raw, trim_incomplete_trailing);
    }
    if let Some(charset) = extract_html_or_xml_charset(raw) {
        return decode_with_charset_hint_bounded(raw, &charset, trim_incomplete_trailing);
    }
    decode_text_smart(raw, trim_incomplete_trailing)
}

/// Decode bytes using an explicit Windows codepage number (e.g. from `GetACP()` or MAPI).
pub fn decode_windows_codepage(raw: &[u8], codepage: u32) -> Option<String> {
    match codepage {
        65001 => Some(String::from_utf8_lossy(raw).into_owned()),
        1200 => Some(UTF_16LE.decode(raw).0.into_owned()),
        1201 => Some(UTF_16BE.decode(raw).0.into_owned()),
        437 => Some(decode_cp437(raw)),
        936 | 54936 => Some(GB18030.decode(raw).0.into_owned()),
        950 => Some(BIG5.decode(raw).0.into_owned()),
        932 => Some(SHIFT_JIS.decode(raw).0.into_owned()),
        949 => Some(EUC_KR.decode(raw).0.into_owned()),
        20932 => Some(EUC_JP.decode(raw).0.into_owned()),
        50220 | 50221 | 50222 => Some(ISO_2022_JP.decode(raw).0.into_owned()),
        1252 => Some(WINDOWS_1252.decode(raw).0.into_owned()),
        _ => {
            let label = format!("windows-{codepage}");
            Encoding::for_label(label.as_bytes()).map(|e| e.decode(raw).0.into_owned())
        }
    }
}

/// Decode archive entry filename bytes (commonly UTF-8 / GB18030 / Shift_JIS / CP949 / Big5 / CP437 on Windows ZIPs).
pub fn decode_archive_filename(raw: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    let (decoded, _) = decode_text_smart_with_lang(raw, false, detect_system_preferred_lang());
    decoded
}

/// Decode OEM CP437 (DOS / Western Windows Explorer ZIP legacy filenames) to Unicode.
pub fn decode_cp437(raw: &[u8]) -> String {
    #[rustfmt::skip]
    const CP437_HIGH: [char; 128] = [
        '\u{00C7}', '\u{00FC}', '\u{00E9}', '\u{00E2}', '\u{00E4}', '\u{00E0}', '\u{00E5}', '\u{00E7}',
        '\u{00EA}', '\u{00EB}', '\u{00E8}', '\u{00EF}', '\u{00EE}', '\u{00EC}', '\u{00C4}', '\u{00C5}',
        '\u{00C9}', '\u{00E6}', '\u{00C6}', '\u{00F4}', '\u{00F6}', '\u{00F2}', '\u{00FB}', '\u{00F9}',
        '\u{00FF}', '\u{00D6}', '\u{00DC}', '\u{00A2}', '\u{00A3}', '\u{00A5}', '\u{20A7}', '\u{0192}',
        '\u{00E1}', '\u{00ED}', '\u{00F3}', '\u{00FA}', '\u{00F1}', '\u{00D1}', '\u{00AA}', '\u{00BA}',
        '\u{00BF}', '\u{2310}', '\u{00AC}', '\u{00BD}', '\u{00BC}', '\u{00A1}', '\u{00AB}', '\u{00BB}',
        '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}', '\u{2561}', '\u{2562}', '\u{2556}',
        '\u{2555}', '\u{2563}', '\u{2551}', '\u{2557}', '\u{255D}', '\u{255C}', '\u{255B}', '\u{2510}',
        '\u{2514}', '\u{2534}', '\u{252C}', '\u{251C}', '\u{2500}', '\u{253C}', '\u{255E}', '\u{255F}',
        '\u{255A}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}', '\u{2550}', '\u{256C}', '\u{2567}',
        '\u{2568}', '\u{2564}', '\u{2565}', '\u{2559}', '\u{2558}', '\u{2552}', '\u{2553}', '\u{256B}',
        '\u{256A}', '\u{2518}', '\u{250C}', '\u{2588}', '\u{2584}', '\u{258C}', '\u{2590}', '\u{2580}',
        '\u{03B1}', '\u{00DF}', '\u{0393}', '\u{03C0}', '\u{03A3}', '\u{03C3}', '\u{00B5}', '\u{03C4}',
        '\u{03A6}', '\u{0398}', '\u{03A9}', '\u{03B4}', '\u{221E}', '\u{03C6}', '\u{03B5}', '\u{2229}',
        '\u{2261}', '\u{00B1}', '\u{2265}', '\u{2264}', '\u{2320}', '\u{2321}', '\u{00F7}', '\u{2248}',
        '\u{00B0}', '\u{2219}', '\u{00B7}', '\u{221A}', '\u{207F}', '\u{00B2}', '\u{25A0}', '\u{00A0}',
    ];
    let mut out = String::with_capacity(raw.len());
    for &b in raw {
        if b < 0x80 {
            out.push(b as char);
        } else {
            out.push(CP437_HIGH[(b - 0x80) as usize]);
        }
    }
    out
}

/// Detect BOM-less UTF-16LE or UTF-16BE text safely without false positives on UTF-8/legacy text.
pub fn detect_utf16_no_bom(raw: &[u8]) -> Option<(&'static Encoding, &'static str)> {
    if raw.len() < 4 {
        return None;
    }
    let sample_len = (raw.len().min(4096)) & !1;
    if sample_len < 4 {
        return None;
    }
    let sample = &raw[..sample_len];
    let pairs = sample_len / 2;

    let mut even_nul = 0usize;
    let mut odd_nul = 0usize;
    let mut double_nul = 0usize;
    for chunk in sample.chunks_exact(2) {
        if chunk[0] == 0 && chunk[1] == 0 {
            double_nul += 1;
        } else if chunk[0] == 0 {
            even_nul += 1;
        } else if chunk[1] == 0 {
            odd_nul += 1;
        }
    }

    // Reject binary data with heavy zero-padding
    if double_nul * 10 > pairs {
        return None;
    }

    // UTF-16LE signature: NULs concentrated in odd byte positions (high byte of ASCII/Latin-1 code units)
    if odd_nul >= 2 && even_nul * 50 <= pairs && (odd_nul * 100 >= pairs * 20 || even_nul == 0) {
        if looks_like_utf16_text(sample, true) {
            return Some((UTF_16LE, "UTF-16 LE"));
        }
    }

    // UTF-16BE signature: NULs concentrated in even byte positions
    if even_nul >= 2 && odd_nul * 50 <= pairs && (even_nul * 100 >= pairs * 20 || odd_nul == 0) {
        if looks_like_utf16_text(sample, false) {
            return Some((UTF_16BE, "UTF-16 BE"));
        }
    }

    None
}

fn looks_like_utf16_text(sample: &[u8], little_endian: bool) -> bool {
    let mut total = 0usize;
    let mut printable = 0usize;
    for chunk in sample.chunks_exact(2) {
        let cu = if little_endian {
            u16::from_le_bytes([chunk[0], chunk[1]])
        } else {
            u16::from_be_bytes([chunk[0], chunk[1]])
        };
        total += 1;
        let is_ok = matches!(
            cu,
            0x0009
                | 0x000A
                | 0x000D
                | 0x0020..=0x007E
                | 0x00A0..=0x024F
                | 0x0370..=0x04FF
                | 0x2000..=0x206F
                | 0x3000..=0x30FF
                | 0x3400..=0x9FFF
                | 0xAC00..=0xD7AF
                | 0xD800..=0xDFFF
                | 0xF900..=0xFAFF
                | 0xFE30..=0xFE4F
                | 0xFF00..=0xFFEF
        );
        if is_ok {
            printable += 1;
        }
    }
    total >= 2 && printable * 100 >= total * 85
}

fn resolve_charset_label(lower: &str) -> Option<&'static Encoding> {
    if lower.contains("utf-8") || lower.contains("utf8") {
        Some(UTF_8)
    } else if lower.contains("gb18030")
        || lower.contains("gbk")
        || lower.contains("gb2312")
        || lower.contains("gb_2312")
        || lower.contains("cp936")
        || lower.contains("ms936")
        || lower.contains("windows-936")
    {
        Some(GB18030)
    } else if lower.contains("shift_jis")
        || lower.contains("shift-jis")
        || lower.contains("sjis")
        || lower.contains("cp932")
        || lower.contains("ms932")
        || lower.contains("windows-31j")
    {
        Some(SHIFT_JIS)
    } else if lower.contains("iso-2022-jp") {
        Some(ISO_2022_JP)
    } else if lower.contains("euc-jp") {
        Some(EUC_JP)
    } else if lower.contains("euc-kr")
        || lower.contains("cp949")
        || lower.contains("windows-949")
        || lower.contains("ks_c_5601")
        || lower.contains("korean")
    {
        Some(EUC_KR)
    } else if lower.contains("big5") || lower.contains("cp950") {
        Some(BIG5)
    } else if lower.contains("utf-16le") || lower == "utf16le" {
        Some(UTF_16LE)
    } else if lower.contains("utf-16be") || lower == "utf16be" {
        Some(UTF_16BE)
    } else {
        Encoding::for_label(lower.as_bytes())
    }
}

/// ASCII-safe scan of first 4 KB for HTML `<meta charset=...>` / `http-equiv` or XML `<?xml encoding=...?>`.
pub fn extract_html_or_xml_charset(raw: &[u8]) -> Option<String> {
    let head = &raw[..raw.len().min(4096)];
    let lower: Vec<u8> = head.iter().map(|b| b.to_ascii_lowercase()).collect();

    // 1. HTML `<meta ... charset=...>`
    let mut pos = 0usize;
    while pos < lower.len() {
        let Some(rel) = find_subslice(&lower[pos..], b"<meta") else {
            break;
        };
        let tag_start = pos + rel;
        let tag_end = lower[tag_start..]
            .iter()
            .position(|&b| b == b'>')
            .map(|e| tag_start + e + 1)
            .unwrap_or(lower.len());
        let tag = &lower[tag_start..tag_end];
        if let Some(cs_rel) = find_subslice(tag, b"charset") {
            let mut idx = cs_rel + b"charset".len();
            while idx < tag.len() && tag[idx].is_ascii_whitespace() {
                idx += 1;
            }
            if idx < tag.len() && tag[idx] == b'=' {
                idx += 1;
                while idx < tag.len()
                    && (tag[idx].is_ascii_whitespace() || tag[idx] == b'"' || tag[idx] == b'\'')
                {
                    idx += 1;
                }
                let val_start = idx;
                while idx < tag.len()
                    && !tag[idx].is_ascii_whitespace()
                    && !matches!(tag[idx], b'"' | b'\'' | b';' | b'>' | b'/')
                {
                    idx += 1;
                }
                if idx > val_start {
                    if let Ok(label) = std::str::from_utf8(&tag[val_start..idx]) {
                        let clean = label.trim();
                        if !clean.is_empty() {
                            return Some(clean.to_string());
                        }
                    }
                }
            }
        }
        pos = tag_end;
    }

    // 2. XML declaration `<?xml ... encoding="..." ?>`
    if let Some(xml_pos) = find_subslice(&lower, b"<?xml") {
        let end = find_subslice(&lower[xml_pos..], b"?>")
            .map(|e| xml_pos + e)
            .unwrap_or(lower.len().min(xml_pos + 256));
        let decl = &lower[xml_pos..end];
        if let Some(enc_rel) = find_subslice(decl, b"encoding") {
            let mut idx = enc_rel + b"encoding".len();
            while idx < decl.len() && decl[idx].is_ascii_whitespace() {
                idx += 1;
            }
            if idx < decl.len() && decl[idx] == b'=' {
                idx += 1;
                while idx < decl.len()
                    && (decl[idx].is_ascii_whitespace()
                        || decl[idx] == b'"'
                        || decl[idx] == b'\'')
                {
                    idx += 1;
                }
                let val_start = idx;
                while idx < decl.len()
                    && !decl[idx].is_ascii_whitespace()
                    && !matches!(decl[idx], b'"' | b'\'' | b'?')
                {
                    idx += 1;
                }
                if idx > val_start {
                    if let Ok(label) = std::str::from_utf8(&decl[val_start..idx]) {
                        let clean = label.trim();
                        if !clean.is_empty() {
                            return Some(clean.to_string());
                        }
                    }
                }
            }
        }
    }

    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn tld_hint_for_lang(preferred_lang: Option<&str>) -> Option<&'static [u8]> {
    preferred_lang.and_then(|l| {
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
    })
}

fn contains_iso2022jp_escape(raw: &[u8]) -> bool {
    let limit = raw.len().min(8192);
    let slice = &raw[..limit];
    slice.windows(3).any(|w| {
        w == [0x1B, 0x24, 0x42] // ESC $ B (JIS X 0208-1983)
            || w == [0x1B, 0x24, 0x40] // ESC $ @ (JIS X 0208-1978)
            || w == [0x1B, 0x28, 0x4A] // ESC ( J (JIS X 0201 Roman)
    })
}

fn regional_legacy_cjk_encodings(preferred_lang: Option<&str>) -> Vec<&'static Encoding> {
    match preferred_lang.map(|s| s.to_lowercase()).as_deref() {
        Some(l) if l.starts_with("ja") => {
            vec![SHIFT_JIS, EUC_JP, ISO_2022_JP, GB18030, EUC_KR, BIG5]
        }
        Some(l) if l.starts_with("ko") => {
            vec![EUC_KR, GB18030, SHIFT_JIS, BIG5, EUC_JP]
        }
        Some(l) if l.contains("hant") || l.contains("tw") || l.contains("hk") => {
            vec![BIG5, GB18030, SHIFT_JIS, EUC_KR, EUC_JP]
        }
        Some(l) if l.starts_with("zh") => {
            vec![GB18030, BIG5, SHIFT_JIS, EUC_KR, EUC_JP]
        }
        _ => vec![GB18030, SHIFT_JIS, EUC_KR, BIG5, EUC_JP],
    }
}

pub fn friendly_encoding_name(enc: &'static Encoding) -> String {
    if enc == UTF_8 {
        "UTF-8".into()
    } else if enc == UTF_16LE {
        "UTF-16 LE".into()
    } else if enc == UTF_16BE {
        "UTF-16 BE".into()
    } else if enc == SHIFT_JIS {
        "Shift_JIS".into()
    } else if enc == EUC_JP {
        "EUC-JP".into()
    } else if enc == ISO_2022_JP {
        "ISO-2022-JP".into()
    } else if enc == EUC_KR {
        "CP949 / EUC-KR".into()
    } else if enc == BIG5 {
        "Big5".into()
    } else if enc == GB18030 || enc == GBK {
        "GB18030".into()
    } else if enc == WINDOWS_1252 {
        "Windows-1252".into()
    } else {
        enc.name().to_string()
    }
}

fn looks_like_multibyte_cjk_bytes(sample: &[u8]) -> bool {
    let mut run = 0usize;
    let mut long_runs = 0usize;
    let mut single_high = 0usize;
    let mut multi_high = 0usize;
    for &b in sample {
        if b >= 0x80 {
            run += 1;
        } else if run > 0 {
            if run == 1 {
                single_high += 1;
            } else {
                multi_high += run;
                if run >= 4 {
                    long_runs += 1;
                }
            }
            run = 0;
        }
    }
    if run == 1 {
        single_high += 1;
    } else if run >= 2 {
        multi_high += run;
        if run >= 4 {
            long_runs += 1;
        }
    }
    long_runs > 0 || (multi_high >= 4 && multi_high > single_high * 2)
}

fn count_replacement_chars(s: &str) -> usize {
    s.chars().filter(|&c| c == '\u{FFFD}').count()
}

fn trim_trailing_utf8(bytes: &[u8]) -> &[u8] {
    if bytes.is_empty() {
        return bytes;
    }
    let check = bytes.len().min(4);
    for drop in 0..check {
        let end = bytes.len() - drop;
        if std::str::from_utf8(&bytes[..end]).is_ok() {
            return &bytes[..end];
        }
    }
    // Even if there is an interior error, drop any dangling UTF-8 lead/continuation tail bytes
    let mut end = bytes.len();
    let max_back = bytes.len().min(3);
    for back in 1..=max_back {
        let b = bytes[bytes.len() - back];
        if (b & 0xC0) == 0xC0 {
            let expected_len = if (b & 0xF8) == 0xF0 {
                4
            } else if (b & 0xF0) == 0xE0 {
                3
            } else if (b & 0xE0) == 0xC0 {
                2
            } else {
                1
            };
            if back < expected_len {
                end = bytes.len() - back;
            }
            break;
        } else if b < 0x80 {
            break;
        }
    }
    &bytes[..end]
}

fn trim_trailing_utf16(bytes: &[u8], little_endian: bool) -> &[u8] {
    let mut end = bytes.len() & !1;
    if end >= 2 {
        let last_cu = if little_endian {
            u16::from_le_bytes([bytes[end - 2], bytes[end - 1]])
        } else {
            u16::from_be_bytes([bytes[end - 2], bytes[end - 1]])
        };
        // Drop lone trailing UTF-16 high surrogate split at byte cap
        if (0xD800..=0xDBFF).contains(&last_cu) {
            end -= 2;
        }
    }
    &bytes[..end]
}

/// Trim 1..=3 trailing bytes when a bounded read split a multi-byte character in half.
/// Uses a safe single-byte sync point (`< 0x30`) near the end of the buffer so bounded
/// multi-hundred-KB files are trimmed in O(1) instead of repeatedly decoding the whole buffer.
pub fn trim_trailing_multibyte<'a>(bytes: &'a [u8], enc: &'static Encoding) -> &'a [u8] {
    if bytes.is_empty() {
        return bytes;
    }
    if enc == UTF_8 {
        return trim_trailing_utf8(bytes);
    }
    if enc == UTF_16LE {
        return trim_trailing_utf16(bytes, true);
    }
    if enc == UTF_16BE {
        return trim_trailing_utf16(bytes, false);
    }
    if enc == WINDOWS_1252 || enc == ISO_2022_JP {
        return bytes;
    }

    // Bytes `< 0x30` (control chars, `\n`, `\r`, space, punctuation) are never trail bytes in
    // GB18030, GBK, Shift_JIS, Big5, EUC-KR, or EUC-JP, so the last one before the final 4 bytes
    // is a guaranteed character boundary for fast O(1) tail inspection.
    let window_start = if bytes.len() > 16 {
        let search_end = bytes.len().saturating_sub(4);
        let search_floor = search_end.saturating_sub(4096);
        bytes[search_floor..search_end]
            .iter()
            .rposition(|&b| b < 0x30)
            .map(|rel| search_floor + rel + 1)
            .unwrap_or_else(|| {
                if bytes.len() > 8192 {
                    return bytes.len();
                }
                0
            })
    } else {
        0
    };
    if window_start >= bytes.len() {
        return bytes;
    }
    let tail = &bytes[window_start..];

    let (full_decoded, _, had_errors) = enc.decode(tail);
    if !had_errors {
        return bytes;
    }
    let full_reps = count_replacement_chars(&full_decoded);
    let max_drop = tail.len().min(3);
    for drop in 1..=max_drop {
        let candidate_tail = &tail[..tail.len() - drop];
        let (dec, _, err) = enc.decode(candidate_tail);
        if !err || count_replacement_chars(&dec) < full_reps {
            return &bytes[..bytes.len() - drop];
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_shift_jis_and_cp949_and_utf8() {
        let (sjis_bytes, _, _) = SHIFT_JIS.encode("日本語のファイル名テスト.txt");
        let (text, enc) = decode_text_smart(&sjis_bytes, false);
        assert_eq!(text, "日本語のファイル名テスト.txt");
        assert!(enc.contains("Shift_JIS") || enc.contains("EUC") || enc.contains("GB"));

        let (kr_bytes, _, _) = EUC_KR.encode("한국어 문서 테스트.txt");
        let (kr_text, _) = decode_text_smart(&kr_bytes, false);
        assert_eq!(kr_text, "한국어 문서 테스트.txt");

        let (u8_text, u8_enc) = decode_text_smart("PeekSort テスト".as_bytes(), false);
        assert_eq!(u8_text, "PeekSort テスト");
        assert_eq!(u8_enc, "UTF-8");
    }

    #[test]
    fn decodes_iso_2022_jp_and_charset_hints() {
        let (iso_bytes, _, _) = ISO_2022_JP.encode("日本語メール本文テスト");
        let (decoded, enc) = decode_text_smart(&iso_bytes, false);
        assert_eq!(decoded, "日本語メール本文テスト");
        assert_eq!(enc, "ISO-2022-JP");

        let (gb_bytes, _, _) = GB18030.encode("中文简体编码测试");
        assert_eq!(decode_with_charset_hint(&gb_bytes, "gbk"), "中文简体编码测试");
        assert_eq!(decode_with_charset_hint(&gb_bytes, "cp936"), "中文简体编码测试");
    }

    #[test]
    fn truncated_gbk_never_falls_back_to_windows_1252_mojibake() {
        let sample = "这是一段用于测试字节截断的中文内容，确保不会误判为西欧编码。".repeat(20);
        let (gb_bytes, _, _) = GB18030.encode(&sample);
        // Cut right in the middle of the final 2-byte GBK character!
        let cut = &gb_bytes[..gb_bytes.len() - 1];
        let (decoded_trim, enc_trim) = decode_text_smart(cut, true);
        assert_eq!(enc_trim, "GB18030");
        assert!(decoded_trim.starts_with("这是一段用于测试字节截断的中文内容"));

        // Even with trim_incomplete_trailing = false, it must NOT turn into Windows-1252 mojibake
        let (decoded_notrim, enc_notrim) = decode_text_smart(cut, false);
        assert_ne!(enc_notrim, "Windows-1252");
        assert!(decoded_notrim.starts_with("这是一段用于测试字节截断的中文内容"));
    }

    #[test]
    fn detects_bomless_utf16le_and_utf16be() {
        let le_bytes: Vec<u8> = "Hello PeekSort 中文\r\n"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let (le_text, le_enc) = decode_text_smart(&le_bytes, false);
        assert_eq!(le_enc, "UTF-16 LE");
        assert_eq!(le_text, "Hello PeekSort 中文\r\n");

        let be_bytes: Vec<u8> = "Hello PeekSort 日本語\r\n"
            .encode_utf16()
            .flat_map(|u| u.to_be_bytes())
            .collect();
        let (be_text, be_enc) = decode_text_smart(&be_bytes, false);
        assert_eq!(be_enc, "UTF-16 BE");
        assert_eq!(be_text, "Hello PeekSort 日本語\r\n");
    }

    #[test]
    fn explicit_charset_survives_isolated_bad_byte_and_html_meta_charset() {
        let (gb_cow, _, _) = GB18030.encode("这是一封来自Windows客户端的GBK中文测试邮件正文。");
        let mut gb_bytes = gb_cow.into_owned();
        gb_bytes.push(0x81); // dangling truncated byte
        let decoded = decode_with_charset_hint(&gb_bytes, "gbk");
        assert!(decoded.starts_with("这是一封来自Windows客户端的GBK中文测试邮件正文。"));

        let mut html = b"<html><head><meta charset=\"gbk\"></head><body>".to_vec();
        let (body, _, _) = GB18030.encode("中文网页");
        html.extend_from_slice(&body);
        html.extend_from_slice(b"</body></html>");
        let (html_text, html_enc) = decode_bytes_with_html_charset(&html, false);
        assert_eq!(html_enc, "GB18030");
        assert!(html_text.contains("中文网页"));
    }

    #[test]
    fn decodes_cp437_western_zip_filenames() {
        // "café.txt" in CP437: 'c','a','f', 0x82, '.','t','x','t'
        let raw = [b'c', b'a', b'f', 0x82, b'.', b't', b'x', b't'];
        assert_eq!(decode_cp437(&raw), "café.txt");
    }
}
