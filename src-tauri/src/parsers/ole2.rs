use crate::models::EmailMessagePreview;
use crate::parsers::office::OfficeDocSummary;
use base64::Engine;
use chrono::DateTime;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Result of parsing a Korean HWP 5.0 OLE2 document (PrvImage + PrvText + encryption check).
pub struct HwpPreviewResult {
    pub snippet: Option<String>,
    pub preview_image_data_url: Option<String>,
    pub is_encrypted: bool,
}

/// Parse Korean `.hwp` (HWP 5.0 OLE2/MS-CFB) without Hancom Office installed.
pub fn parse_hwp(path: &Path) -> Option<HwpPreviewResult> {
    let file = File::open(path).ok()?;
    let mut comp = cfb::CompoundFile::open(file).ok()?;

    // 1. Check FileHeader for password encryption flag (bit 1 at offset 36)
    let mut is_encrypted = false;
    if let Ok(hdr) = comp.open_stream("/FileHeader") {
        let mut buf = Vec::new();
        if hdr.take(16 * 1024).read_to_end(&mut buf).is_ok() && buf.len() >= 40 {
            let flags = u32::from_le_bytes([buf[36], buf[37], buf[38], buf[39]]);
            is_encrypted = (flags & 0x02) != 0;
        }
    }

    // 2. Extract UTF-16LE PrvText preview snippet
    let mut snippet = None;
    if let Ok(stream) = comp.open_stream("/PrvText") {
        let mut raw = Vec::new();
        if stream.take(512 * 1024).read_to_end(&mut raw).is_ok() && raw.len() >= 2 {
            let text = clean_preview_text(&decode_utf16le(&raw), 2400);
            if !text.is_empty() {
                snippet = Some(text);
            }
        }
    }

    // 3. Extract PrvImage (PNG/JPEG/GIF/BMP with magic validation)
    let mut preview_image_data_url = None;
    if let Ok(img_stream) = comp.open_stream("/PrvImage") {
        let mut img_bytes = Vec::new();
        if img_stream.take(8 * 1024 * 1024).read_to_end(&mut img_bytes).is_ok() {
            if let Some(mime) = recognized_image_mime(&img_bytes) {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&img_bytes);
                preview_image_data_url = Some(format!("data:{mime};base64,{b64}"));
            }
        }
    }

    if is_encrypted && snippet.is_none() && preview_image_data_url.is_none() {
        snippet = Some("Encrypted HWP document (password protected)".to_string());
    }

    if snippet.is_none() && preview_image_data_url.is_none() && !is_encrypted {
        return None;
    }

    Some(HwpPreviewResult {
        snippet,
        preview_image_data_url,
        is_encrypted,
    })
}

/// Parse Microsoft Outlook `.msg` (OLE2 / MS-CFB) without Outlook installed.
/// Parity with `OLE2DocumentParser.swift`: Subject, From, To+CC, Date (headers + FILETIME), PlainText, HTML, Attachments.
pub fn parse_outlook_msg(path: &Path) -> Option<EmailMessagePreview> {
    let file = File::open(path).ok()?;
    let mut comp = cfb::CompoundFile::open(file).ok()?;

    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Outlook Message")
        .to_string();

    // Read top-level __properties_version1.0 once for MAPI codepage (0x3FDE / 0x3FFD) & submit date
    let mut mapi_codepage: Option<u16> = None;
    let mut mapi_submit_date: Option<String> = None;
    if let Ok(prop_stream) = comp.open_stream("/__properties_version1.0") {
        let mut prop_bytes = Vec::new();
        if prop_stream.take(64 * 1024).read_to_end(&mut prop_bytes).is_ok() {
            mapi_codepage = extract_mapi_codepage(&prop_bytes);
            mapi_submit_date = extract_mapi_submit_date(&prop_bytes);
        }
    }

    let subject = read_msg_string(&mut comp, "0037", mapi_codepage)
        .or_else(|| read_msg_string(&mut comp, "0E1D", mapi_codepage))
        .unwrap_or_else(|| fallback_title.clone());

    let sender_name = read_msg_string(&mut comp, "0C1A", mapi_codepage)
        .or_else(|| read_msg_string(&mut comp, "0042", mapi_codepage));
    let sender_email = read_msg_string(&mut comp, "0C1F", mapi_codepage)
        .or_else(|| read_msg_string(&mut comp, "5D01", mapi_codepage))
        .or_else(|| read_msg_string(&mut comp, "0065", mapi_codepage));
    let from = match (sender_name, sender_email) {
        (Some(n), Some(e)) if !e.is_empty() && !n.contains(&e) => Some(format!("{n} <{e}>")),
        (Some(n), _) if !n.is_empty() => Some(n),
        (_, Some(e)) if !e.is_empty() => Some(e),
        _ => None,
    };

    let to_display = read_msg_string(&mut comp, "0E04", mapi_codepage);
    let cc_display = read_msg_string(&mut comp, "0E03", mapi_codepage);
    let to = match (to_display, cc_display) {
        (Some(t), Some(c)) => Some(format!("{t}  (CC: {c})")),
        (Some(t), None) => Some(t),
        (None, Some(c)) => Some(format!("CC: {c}")),
        (None, None) => None,
    };

    // Extract Date from transport headers (007D) or __properties_version1.0 FILETIME (0x0039 / 0x0E06)
    let mut date = None;
    if let Some(headers) = read_msg_string(&mut comp, "007D", mapi_codepage) {
        for line in headers.lines() {
            if let (Some(prefix), Some(rest)) = (line.get(..5), line.get(5..)) {
                if prefix.eq_ignore_ascii_case("date:") {
                    let val = rest.trim();
                    if !val.is_empty() {
                        date = Some(val.to_string());
                        break;
                    }
                }
            }
        }
    }
    if date.is_none() {
        date = mapi_submit_date;
    }

    let plain_text_body =
        read_msg_string(&mut comp, "1000", mapi_codepage).map(|s| s.chars().take(8000).collect());
    let html_body = read_msg_html(&mut comp, mapi_codepage);

    // Collect attachment filenames from __attach_version1.0_#XXXXXXXX storages
    let mut attach_dirs = Vec::new();
    for entry in comp.walk().take(2048) {
        let p = entry.path().to_string_lossy().to_string();
        if entry.is_storage() && p.to_lowercase().contains("__attach_version1.0_") {
            attach_dirs.push(p);
        }
    }
    attach_dirs.sort();
    let mut attachments = Vec::new();
    for dir in attach_dirs {
        let name = read_msg_string_at(&mut comp, &dir, "3707", mapi_codepage)
            .or_else(|| read_msg_string_at(&mut comp, &dir, "3704", mapi_codepage))
            .or_else(|| read_msg_string_at(&mut comp, &dir, "3001", mapi_codepage));
        if let Some(name) = name {
            if !name.is_empty() && !attachments.contains(&name) {
                attachments.push(name);
            }
        }
    }

    if from.is_none()
        && to.is_none()
        && plain_text_body.is_none()
        && html_body.is_none()
        && attachments.is_empty()
        && subject == fallback_title
    {
        return None;
    }

    Some(EmailMessagePreview {
        subject,
        from,
        to,
        date,
        plain_text_body,
        html_body,
        attachments,
    })
}

/// Parse Japanese Ichitaro `.jtd` OLE2 container for readable text summary.
/// Properly parses `\x05SummaryInformation` as an OLE2 PropertySet (never feeding raw binary structs
/// to Shift_JIS) and extracts readable text from non-property text streams.
pub fn parse_ichitaro_jtd(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut comp = cfb::CompoundFile::open(file).ok()?;

    let mut meta_lines: Vec<String> = Vec::new();
    if let Ok(stream) = comp.open_stream("/\u{0005}SummaryInformation") {
        let mut raw = Vec::new();
        if stream.take(256 * 1024).read_to_end(&mut raw).is_ok() {
            let props = parse_ole2_property_set(&raw);
            if let Some(title) = props.get_str(2) {
                meta_lines.push(title);
            }
            if let Some(subject) = props.get_str(3) {
                meta_lines.push(subject);
            }
            if let Some(author) = props.get_str(4) {
                meta_lines.push(format!("Author: {author}"));
            }
            if let Some(comments) = props.get_str(6) {
                meta_lines.push(comments);
            }
        }
    }

    let mut stream_names = Vec::new();
    for entry in comp.walk().take(2048) {
        if entry.is_stream() {
            stream_names.push(entry.path().to_string_lossy().to_string());
        }
    }

    for name in &stream_names {
        let lower = name.to_lowercase();
        // NEVER decode binary OLE2 property set streams (\x05SummaryInformation / DocumentSummaryInformation) as raw text
        if name.contains('\u{0005}') || lower.contains("summaryinformation") {
            continue;
        }
        if lower.contains("text") || lower.contains("body") {
            if let Ok(s) = comp.open_stream(name) {
                let mut raw = Vec::new();
                if s.take(128 * 1024).read_to_end(&mut raw).is_ok() && !raw.is_empty() {
                    if let Some(cleaned) = extract_readable_jtd_stream(&raw, 1800) {
                        if meta_lines.is_empty() {
                            return Some(cleaned);
                        }
                        return Some(format!("{}\n\n{}", meta_lines.join(" · "), cleaned));
                    }
                }
            }
        }
    }

    if !meta_lines.is_empty() {
        return Some(meta_lines.join("\n"));
    }

    Some(format!(
        "Ichitaro (.jtd) OLE2 document — {} streams",
        stream_names.len()
    ))
}

fn extract_readable_jtd_stream(raw: &[u8], max_chars: usize) -> Option<String> {
    // Reject obvious binary OLE2 property-set headers (`FE FF 00 00`)
    if raw.len() >= 4 && raw[0] == 0xFE && raw[1] == 0xFF && raw[2] == 0x00 && raw[3] == 0x00 {
        return None;
    }
    let nul_ratio = raw.iter().filter(|&&b| b == 0).count() as f32 / raw.len().max(1) as f32;
    let candidate = if nul_ratio > 0.25 && raw.len() >= 8 {
        // Likely UTF-16LE text runs embedded inside a JTD stream
        extract_utf16le_readable_runs(raw, max_chars)
    } else {
        let (decoded, _) =
            crate::parsers::encoding::decode_text_smart_with_lang(raw, false, Some("ja"));
        clean_preview_text(&decoded, max_chars)
    };
    let total = candidate.chars().count();
    if total < 8 {
        return None;
    }
    let bad = candidate
        .chars()
        .filter(|&c| c == '\u{FFFD}' || (!c.is_whitespace() && !is_word_readable_char(c)))
        .count();
    if bad * 4 > total {
        return None;
    }
    Some(candidate)
}

fn read_msg_string(
    comp: &mut cfb::CompoundFile<File>,
    prop_hex: &str,
    codepage: Option<u16>,
) -> Option<String> {
    read_msg_string_at(comp, "", prop_hex, codepage)
}

fn read_msg_string_at(
    comp: &mut cfb::CompoundFile<File>,
    prefix: &str,
    prop_hex: &str,
    codepage: Option<u16>,
) -> Option<String> {
    let p_prefix = if prefix.is_empty() {
        "/".to_string()
    } else if prefix.ends_with('/') {
        prefix.to_string()
    } else {
        format!("{prefix}/")
    };

    // Unicode UTF-16LE (001F) first
    let uni_path = format!("{p_prefix}__substg1.0_{prop_hex}001F");
    if let Ok(s) = comp.open_stream(&uni_path) {
        let mut raw = Vec::new();
        if s.take(512 * 1024).read_to_end(&mut raw).is_ok() && raw.len() >= 2 {
            let text = decode_utf16le(&raw).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }

    // ANSI / CJK (001E) fallback honoring MAPI codepage (0x3FDE / 0x3FFD)
    let ansi_path = format!("{p_prefix}__substg1.0_{prop_hex}001E");
    if let Ok(s) = comp.open_stream(&ansi_path) {
        let mut raw = Vec::new();
        let cap = 512 * 1024usize;
        if s.take((cap + 1) as u64).read_to_end(&mut raw).is_ok() && !raw.is_empty() {
            let was_truncated = raw.len() > cap;
            let bounded = &raw[..raw.len().min(cap)];
            let trimmed_raw = match bounded.iter().position(|&b| b == 0) {
                Some(z) => &bounded[..z],
                None => bounded,
            };
            if !trimmed_raw.is_empty() {
                let text = decode_msg_ansi(trimmed_raw, codepage, was_truncated);
                let trimmed = text.trim_matches('\0').trim().to_string();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
    }

    None
}

fn decode_msg_ansi(raw: &[u8], codepage: Option<u16>, was_truncated: bool) -> String {
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    if let Some(cp) = codepage {
        if let Some(enc) = encoding_for_windows_codepage(cp) {
            if cp != 1252 {
                return enc.decode(raw).0.into_owned();
            }
        }
    }
    crate::parsers::encoding::decode_text_smart(raw, was_truncated).0
}

fn extract_html_meta_charset(raw: &[u8]) -> Option<String> {
    let head_len = raw.len().min(4096);
    let head = String::from_utf8_lossy(&raw[..head_len]);
    let lower = head.to_ascii_lowercase();
    let idx = lower.find("charset=")?;
    let rest = head.get(idx + 8..)?;
    let trimmed = rest.trim_start_matches(|c: char| c == '"' || c == '\'' || c.is_ascii_whitespace());
    let label: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_' | '.'))
        .collect();
    if label.is_empty() {
        None
    } else {
        Some(label)
    }
}

fn decode_msg_html_bytes(raw: &[u8], codepage: Option<u16>, was_truncated: bool) -> String {
    if let Some(charset) = extract_html_meta_charset(raw) {
        return crate::parsers::encoding::decode_with_charset_hint(raw, &charset);
    }
    if let Some(cp) = codepage {
        if cp == 65001 {
            return crate::parsers::encoding::decode_text_smart(raw, was_truncated).0;
        }
        if let Some(enc) = encoding_for_windows_codepage(cp) {
            if cp != 1252 {
                return enc.decode(raw).0.into_owned();
            }
        }
    }
    crate::parsers::encoding::decode_text_smart(raw, was_truncated).0
}

fn read_msg_html(comp: &mut cfb::CompoundFile<File>, codepage: Option<u16>) -> Option<String> {
    let cap = 1024 * 1024usize;
    // Binary HTML (10130102)
    if let Ok(s) = comp.open_stream("/__substg1.0_10130102") {
        let mut raw = Vec::new();
        if s.take((cap + 1) as u64).read_to_end(&mut raw).is_ok() && !raw.is_empty() {
            let was_truncated = raw.len() > cap;
            let bounded = &raw[..raw.len().min(cap)];
            let decoded = decode_msg_html_bytes(bounded, codepage, was_truncated);
            if !decoded.trim().is_empty() {
                return Some(decoded.chars().take(120_000).collect());
            }
        }
    }
    // Unicode UTF-16LE HTML (1013001F)
    if let Ok(s) = comp.open_stream("/__substg1.0_1013001F") {
        let mut raw = Vec::new();
        if s.take(cap as u64).read_to_end(&mut raw).is_ok() && raw.len() >= 2 {
            let decoded = decode_utf16le(&raw);
            if !decoded.trim().is_empty() {
                return Some(decoded.chars().take(120_000).collect());
            }
        }
    }
    // ANSI HTML (1013001E)
    if let Ok(s) = comp.open_stream("/__substg1.0_1013001E") {
        let mut raw = Vec::new();
        if s.take((cap + 1) as u64).read_to_end(&mut raw).is_ok() && !raw.is_empty() {
            let was_truncated = raw.len() > cap;
            let bounded = &raw[..raw.len().min(cap)];
            let decoded = decode_msg_html_bytes(bounded, codepage, was_truncated);
            if !decoded.trim().is_empty() {
                return Some(decoded.chars().take(120_000).collect());
            }
        }
    }
    None
}

fn decode_utf16le(raw: &[u8]) -> String {
    let u16s: Vec<u16> = raw
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&u16s).replace('\0', "")
}

fn clean_preview_text(raw: &str, max_chars: usize) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let cleaned: String = normalized
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || (c as u32) >= 0x20)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(max_chars).collect();
        s.push_str("\n…");
        s
    }
}

fn recognized_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 8 {
        return None;
    }
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

/// Parse top-level `__properties_version1.0` (32B header + 16B entries) for
/// `PidTagInternetCodepage (0x3FDE)` or `PidTagMessageCodepage (0x3FFD)` (`PT_LONG = 0x0003`).
fn extract_mapi_codepage(prop_data: &[u8]) -> Option<u16> {
    if prop_data.len() < 48 {
        return None;
    }
    let mut message_cp: Option<u16> = None;
    let mut offset = 32usize;
    while offset + 16 <= prop_data.len() {
        let prop_type = u16::from_le_bytes([prop_data[offset], prop_data[offset + 1]]);
        let prop_id = u16::from_le_bytes([prop_data[offset + 2], prop_data[offset + 3]]);
        if prop_type == 0x0003 {
            let val = u32::from_le_bytes([
                prop_data[offset + 8],
                prop_data[offset + 9],
                prop_data[offset + 10],
                prop_data[offset + 11],
            ]);
            if prop_id == 0x3FDE && val > 0 && val <= u16::MAX as u32 {
                return Some(val as u16);
            } else if prop_id == 0x3FFD && val > 0 && val <= u16::MAX as u32 {
                message_cp = Some(val as u16);
            }
        }
        offset += 16;
    }
    message_cp
}

/// Parse top-level `__properties_version1.0` (32B header + 16B entries) for `PT_SYSTIME (0x0040)` submit/delivery timestamp.
fn extract_mapi_submit_date(prop_data: &[u8]) -> Option<String> {
    if prop_data.len() < 48 {
        return None;
    }
    let mut offset = 32usize;
    while offset + 16 <= prop_data.len() {
        let prop_type = u16::from_le_bytes([prop_data[offset], prop_data[offset + 1]]);
        let prop_id = u16::from_le_bytes([prop_data[offset + 2], prop_data[offset + 3]]);
        if prop_type == 0x0040 && (prop_id == 0x0039 || prop_id == 0x0E06) {
            let filetime = u64::from_le_bytes(prop_data[offset + 8..offset + 16].try_into().ok()?);
            const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
            if filetime > EPOCH_DIFF_100NS {
                let unix_secs = ((filetime - EPOCH_DIFF_100NS) / 10_000_000) as i64;
                if let Some(dt) = DateTime::from_timestamp(unix_secs, 0) {
                    return Some(dt.format("%Y-%m-%d %H:%M").to_string());
                }
            }
        }
        offset += 16;
    }
    None
}

/// Parse legacy OLE2 Office documents (`.doc`, `.ppt`, `.wps`, `.dps`, `.et`) via `cfb`:
/// extracts `\x05SummaryInformation` metadata, MS-PPT text atoms (`PowerPoint Document`),
/// MS-DOC `WordDocument` text runs, and embedded preview images where available.
pub fn parse_ole2_office_doc(path: &Path) -> Option<OfficeDocSummary> {
    let file = File::open(path).ok()?;
    let mut comp = cfb::CompoundFile::open(file).ok()?;

    let mut page_count: Option<usize> = None;
    let mut meta_lines: Vec<String> = Vec::new();
    let mut body_text: Option<String> = None;
    let mut thumbnail_data_url: Option<String> = None;
    let mut thumbnail_width: Option<u32> = None;
    let mut thumbnail_height: Option<u32> = None;

    // 1. Parse \x05SummaryInformation (Title, Subject, Author, Comments, PageCount, CodePage)
    let mut doc_codepage: Option<u16> = None;
    if let Ok(stream) = comp.open_stream("/\u{0005}SummaryInformation") {
        let mut raw = Vec::new();
        if stream.take(256 * 1024).read_to_end(&mut raw).is_ok() {
            let props = parse_ole2_property_set(&raw);
            doc_codepage = props.codepage;
            if let Some(title) = props.get_str(2) {
                meta_lines.push(title);
            }
            if let Some(subject) = props.get_str(3) {
                meta_lines.push(subject);
            }
            if let Some(author) = props.get_str(4) {
                meta_lines.push(format!("Author: {author}"));
            }
            if let Some(comments) = props.get_str(6) {
                meta_lines.push(comments);
            }
            if let Some(pages) = props.get_u32(14) {
                if pages > 0 {
                    page_count = Some(pages as usize);
                }
            }
        }
    }

    // 2. Parse \x05DocumentSummaryInformation (SlideCount for PPT/DPS)
    if page_count.is_none() {
        if let Ok(stream) = comp.open_stream("/\u{0005}DocumentSummaryInformation") {
            let mut raw = Vec::new();
            if stream.take(256 * 1024).read_to_end(&mut raw).is_ok() {
                let props = parse_ole2_property_set(&raw);
                if let Some(slides) = props.get_u32(7) {
                    if slides > 0 {
                        page_count = Some(slides as usize);
                    }
                }
            }
        }
    }

    // 3. PowerPoint / WPS Presentation (`PowerPoint Document` stream)
    if let Ok(stream) = comp.open_stream("/PowerPoint Document") {
        let mut raw = Vec::new();
        if stream.take(8 * 1024 * 1024).read_to_end(&mut raw).is_ok() && !raw.is_empty() {
            let (slides_found, ppt_text) = extract_ppt_stream_text(&raw, 2800);
            if slides_found > 0 && page_count.is_none() {
                page_count = Some(slides_found);
            }
            if !ppt_text.is_empty() {
                body_text = Some(ppt_text);
            }
        }
    }

    // 4. Word / WPS Writer (`WordDocument` stream + `1Table`/`0Table` PlcPcd piece table)
    if body_text.is_none() {
        let word_raw = comp.open_stream("/WordDocument").ok().and_then(|stream| {
            let mut raw = Vec::new();
            stream
                .take(6 * 1024 * 1024)
                .read_to_end(&mut raw)
                .ok()
                .map(|_| raw)
        });
        if let Some(raw) = word_raw {
            if raw.len() >= 64 {
                let w_ident = u16::from_le_bytes([raw[0], raw[1]]);
                let flags = u16::from_le_bytes([raw[10], raw[11]]);
                let is_encrypted = w_ident == 0xA5EC && (flags & 0x0100) != 0;
                if is_encrypted {
                    body_text = Some("Encrypted Word document (password protected)".to_string());
                } else {
                    let table_name = if (flags & 0x0200) != 0 {
                        "/1Table"
                    } else {
                        "/0Table"
                    };
                    let table_raw = comp.open_stream(table_name).ok().and_then(|stream| {
                        let mut buf = Vec::new();
                        stream
                            .take(4 * 1024 * 1024)
                            .read_to_end(&mut buf)
                            .ok()
                            .map(|_| buf)
                    });
                    let piece_extracted = table_raw
                        .as_deref()
                        .and_then(|tbl| extract_word_plcpcd_text(&raw, tbl, 2800));
                    let extracted = piece_extracted
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| extract_word_stream_text(&raw, doc_codepage, 2800));
                    if !extracted.is_empty() {
                        body_text = Some(extracted);
                    }
                }
            }
        }
    }

    // 5. Embedded preview/picture image scan (Pictures / Preview / PrvImage streams)
    for img_stream_name in ["/Preview", "/PrvImage", "/Pictures"] {
        if thumbnail_data_url.is_some() {
            break;
        }
        if let Ok(stream) = comp.open_stream(img_stream_name) {
            let mut raw = Vec::new();
            if stream.take(4 * 1024 * 1024).read_to_end(&mut raw).is_ok() && raw.len() > 32 {
                if let Some((mime, bytes)) = extract_embedded_image_from_stream(&raw) {
                    if let Some((w, h)) = image::ImageReader::new(std::io::Cursor::new(bytes))
                        .with_guessed_format()
                        .ok()
                        .and_then(|r| r.into_dimensions().ok())
                    {
                        if w >= 48 && h >= 48 {
                            thumbnail_width = Some(w);
                            thumbnail_height = Some(h);
                            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                            thumbnail_data_url = Some(format!("data:{mime};base64,{b64}"));
                        }
                    }
                }
            }
        }
    }

    let snippet = match (meta_lines.is_empty(), body_text) {
        (true, None) => None,
        (false, None) => Some(meta_lines.join("\n")),
        (true, Some(body)) => Some(body),
        (false, Some(body)) => {
            let header = meta_lines.join(" · ");
            if body.starts_with(&meta_lines[0]) {
                Some(body)
            } else {
                Some(format!("{header}\n\n{body}"))
            }
        }
    };

    if snippet.is_none() && thumbnail_data_url.is_none() && page_count.is_none() {
        return None;
    }

    Some(OfficeDocSummary {
        page_count,
        snippet,
        thumbnail_data_url,
        thumbnail_width,
        thumbnail_height,
        embedded_pdf_path: None,
    })
}

struct Ole2PropSet {
    strings: std::collections::HashMap<u32, String>,
    ints: std::collections::HashMap<u32, u32>,
    codepage: Option<u16>,
}

impl Ole2PropSet {
    fn get_str(&self, pid: u32) -> Option<String> {
        self.strings
            .get(&pid)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    fn get_u32(&self, pid: u32) -> Option<u32> {
        self.ints.get(&pid).copied()
    }
}

fn parse_ole2_property_set(data: &[u8]) -> Ole2PropSet {
    let mut out = Ole2PropSet {
        strings: std::collections::HashMap::new(),
        ints: std::collections::HashMap::new(),
        codepage: None,
    };
    if data.len() < 48 {
        return out;
    }
    // Check byte order 0xFFFE
    if data[0] != 0xFE || data[1] != 0xFF {
        return out;
    }
    let section_count = u32::from_le_bytes([data[24], data[25], data[26], data[27]]) as usize;
    if section_count == 0 {
        return out;
    }
    // First section offset sits at byte 44 (28 header + 16 FMTID)
    let sec_offset = u32::from_le_bytes([data[44], data[45], data[46], data[47]]) as usize;
    if sec_offset.checked_add(8).map_or(true, |e| e > data.len()) {
        return out;
    }
    let prop_count = u32::from_le_bytes([
        data[sec_offset + 4],
        data[sec_offset + 5],
        data[sec_offset + 6],
        data[sec_offset + 7],
    ]) as usize;
    let prop_count = prop_count.min(128);

    // First pass: locate CodePage (PID 1) for ANSI string decoding
    let mut codepage: u16 = 1252;
    let mut entries = Vec::with_capacity(prop_count);
    for i in 0..prop_count {
        let Some(entry_off) = sec_offset
            .checked_add(8)
            .and_then(|base| base.checked_add(i.saturating_mul(8)))
        else {
            break;
        };
        if entry_off.checked_add(8).map_or(true, |e| e > data.len()) {
            break;
        }
        let pid = u32::from_le_bytes([
            data[entry_off],
            data[entry_off + 1],
            data[entry_off + 2],
            data[entry_off + 3],
        ]);
        let rel_off = u32::from_le_bytes([
            data[entry_off + 4],
            data[entry_off + 5],
            data[entry_off + 6],
            data[entry_off + 7],
        ]) as usize;
        let Some(abs_off) = sec_offset.checked_add(rel_off) else {
            continue;
        };
        if abs_off.checked_add(8).map_or(true, |e| e > data.len()) {
            continue;
        }
        let vt = u32::from_le_bytes([
            data[abs_off],
            data[abs_off + 1],
            data[abs_off + 2],
            data[abs_off + 3],
        ]);
        if pid == 1 && (vt == 2 || vt == 3) {
            codepage = u16::from_le_bytes([data[abs_off + 4], data[abs_off + 5]]);
            out.codepage = Some(codepage);
        }
        entries.push((pid, abs_off, vt));
    }

    for (pid, abs_off, vt) in entries {
        match vt {
            // VT_I2 (2)
            2 => {
                let v = i16::from_le_bytes([data[abs_off + 4], data[abs_off + 5]]);
                if v >= 0 {
                    out.ints.insert(pid, v as u32);
                }
            }
            // VT_I4 (3) / VT_UI4 (19)
            3 | 19 => {
                let v = u32::from_le_bytes([
                    data[abs_off + 4],
                    data[abs_off + 5],
                    data[abs_off + 6],
                    data[abs_off + 7],
                ]);
                out.ints.insert(pid, v);
            }
            // VT_LPSTR (30)
            30 => {
                let byte_len = u32::from_le_bytes([
                    data[abs_off + 4],
                    data[abs_off + 5],
                    data[abs_off + 6],
                    data[abs_off + 7],
                ]) as usize;
                let Some(start) = abs_off.checked_add(8) else {
                    continue;
                };
                if byte_len > 0
                    && byte_len <= 16_384
                    && start.checked_add(byte_len).map_or(false, |e| e <= data.len())
                {
                    let raw = &data[start..start + byte_len];
                    let trimmed_raw = match raw.iter().position(|&b| b == 0) {
                        Some(z) => &raw[..z],
                        None => raw,
                    };
                    if !trimmed_raw.is_empty() {
                        let decoded = decode_ole2_codepage(trimmed_raw, codepage);
                        let cleaned = clean_preview_text(&decoded, 400);
                        if !cleaned.is_empty() {
                            out.strings.insert(pid, cleaned);
                        }
                    }
                }
            }
            // VT_LPWSTR (31)
            31 => {
                let char_len = u32::from_le_bytes([
                    data[abs_off + 4],
                    data[abs_off + 5],
                    data[abs_off + 6],
                    data[abs_off + 7],
                ]) as usize;
                let byte_len = char_len.saturating_mul(2);
                let Some(start) = abs_off.checked_add(8) else {
                    continue;
                };
                if byte_len >= 2
                    && byte_len <= 32_768
                    && start.checked_add(byte_len).map_or(false, |e| e <= data.len())
                {
                    let decoded = decode_utf16le(&data[start..start + byte_len]);
                    let cleaned = clean_preview_text(&decoded, 400);
                    if !cleaned.is_empty() {
                        out.strings.insert(pid, cleaned);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn encoding_for_windows_codepage(codepage: u16) -> Option<&'static encoding_rs::Encoding> {
    match codepage {
        65001 => Some(encoding_rs::UTF_8),
        936 | 54936 => Some(encoding_rs::GB18030),
        932 => Some(encoding_rs::SHIFT_JIS),
        949 => Some(encoding_rs::EUC_KR),
        950 => Some(encoding_rs::BIG5),
        1250 => Some(encoding_rs::WINDOWS_1250),
        1251 => Some(encoding_rs::WINDOWS_1251),
        1252 => Some(encoding_rs::WINDOWS_1252),
        1253 => Some(encoding_rs::WINDOWS_1253),
        1254 => Some(encoding_rs::WINDOWS_1254),
        1255 => Some(encoding_rs::WINDOWS_1255),
        1256 => Some(encoding_rs::WINDOWS_1256),
        1257 => Some(encoding_rs::WINDOWS_1257),
        1258 => Some(encoding_rs::WINDOWS_1258),
        874 => Some(encoding_rs::WINDOWS_874),
        _ => None,
    }
}

fn decode_ole2_codepage(raw: &[u8], codepage: u16) -> String {
    if let Some(enc) = encoding_for_windows_codepage(codepage) {
        enc.decode(raw).0.into_owned()
    } else {
        crate::parsers::encoding::decode_text_smart(raw, false).0
    }
}

/// Walk MS-PPT record tree inside `PowerPoint Document` stream:
/// extracts `RT_TextCharsAtom` (4000, UTF-16LE), `RT_TextBytesAtom` (4008, Latin-1),
/// and counts `RT_Slide` (1006) containers.
fn extract_ppt_stream_text(data: &[u8], max_chars: usize) -> (usize, String) {
    const MAX_PPT_RECORDS: usize = 50_000;
    const MAX_PPT_STACK: usize = 4_096;

    let mut slides = 0usize;
    let mut parts: Vec<String> = Vec::new();
    let mut total_chars = 0usize;
    let mut visited_records = 0usize;
    let mut stack: Vec<(usize, usize)> = vec![(0, data.len())];

    while let Some((mut pos, end)) = stack.pop() {
        while pos + 8 <= end && visited_records < MAX_PPT_RECORDS {
            visited_records += 1;
            let ver_inst = u16::from_le_bytes([data[pos], data[pos + 1]]);
            let rec_ver = ver_inst & 0x000F;
            let rec_type = u16::from_le_bytes([data[pos + 2], data[pos + 3]]);
            let rec_len = u32::from_le_bytes([
                data[pos + 4],
                data[pos + 5],
                data[pos + 6],
                data[pos + 7],
            ]) as usize;
            let payload_start = pos + 8;
            let payload_end = payload_start.saturating_add(rec_len).min(end);
            pos = payload_end;

            if rec_type == 1006 {
                slides += 1;
            }

            if rec_ver == 0x0F {
                // Container record: push remainder of current slice first, then container interior
                if stack.len() + 2 <= MAX_PPT_STACK {
                    if pos < end {
                        stack.push((pos, end));
                    }
                    if payload_start < payload_end {
                        stack.push((payload_start, payload_end));
                    }
                }
                break;
            } else if total_chars < max_chars && payload_end > payload_start {
                let slice = &data[payload_start..payload_end];
                let text = match rec_type {
                    4000 => Some(decode_utf16le(slice)),
                    4008 => Some(encoding_rs::WINDOWS_1252.decode(slice).0.into_owned()),
                    _ => None,
                };
                if let Some(raw_t) = text {
                    let cleaned = clean_preview_text(&raw_t, max_chars.saturating_sub(total_chars));
                    let cleaned_chars = cleaned.chars().count();
                    if cleaned_chars >= 2 && !parts.last().is_some_and(|p| p == &cleaned) {
                        total_chars += cleaned_chars;
                        parts.push(cleaned);
                    }
                }
            }
        }
    }

    (slides, parts.join("\n"))
}

/// Parse MS-DOC Word 97–2003 `PlcPcd` piece table (`fcClx`/`lcbClx` in `0Table`/`1Table`)
/// so mixed compressed-CP1252 and UTF-16LE pieces decode in exact document order with zero
/// odd-byte misalignment or lost short CJK headings/table cells.
fn extract_word_plcpcd_text(wd: &[u8], table: &[u8], max_chars: usize) -> Option<String> {
    if wd.len() < 0x1B0 || u16::from_le_bytes([wd[0], wd[1]]) != 0xA5EC {
        return None;
    }

    // Walk FIB variable sections to locate FibRgFcLcb97 (where fcClx sits at index 33 -> +264 bytes)
    let csw = u16::from_le_bytes([wd[0x20], wd[0x21]]) as usize;
    let cslw_off = 0x22usize.checked_add(csw.checked_mul(2)?)?;
    if cslw_off + 2 > wd.len() {
        return None;
    }
    let cslw = u16::from_le_bytes([wd[cslw_off], wd[cslw_off + 1]]) as usize;
    let rg_lw_start = cslw_off + 2;
    let ccp_text = if cslw >= 4 && rg_lw_start + 16 <= wd.len() {
        u32::from_le_bytes([
            wd[rg_lw_start + 12],
            wd[rg_lw_start + 13],
            wd[rg_lw_start + 14],
            wd[rg_lw_start + 15],
        ]) as usize
    } else {
        usize::MAX
    };

    let cb_rg_fc_off = rg_lw_start.checked_add(cslw.checked_mul(4)?)?;
    if cb_rg_fc_off + 2 > wd.len() {
        return None;
    }
    let cb_rg_fc_lcb = u16::from_le_bytes([wd[cb_rg_fc_off], wd[cb_rg_fc_off + 1]]) as usize;
    if cb_rg_fc_lcb <= 33 {
        return None;
    }
    let fc_clx_off = cb_rg_fc_off + 2 + 33 * 8;
    if fc_clx_off + 8 > wd.len() {
        return None;
    }
    let fc_clx = u32::from_le_bytes(wd[fc_clx_off..fc_clx_off + 4].try_into().ok()?) as usize;
    let lcb_clx = u32::from_le_bytes(wd[fc_clx_off + 4..fc_clx_off + 8].try_into().ok()?) as usize;
    let clx_end = fc_clx.checked_add(lcb_clx)?;
    if lcb_clx < 12 || clx_end > table.len() {
        return None;
    }

    // Locate Pcdt (clxt == 0x02) inside Clx, skipping any leading Prc records (clxt == 0x01)
    let clx = &table[fc_clx..clx_end];
    let mut pos = 0usize;
    while pos < clx.len() && clx[pos] == 0x01 {
        if pos + 3 > clx.len() {
            return None;
        }
        let cb_grpprl = u16::from_le_bytes([clx[pos + 1], clx[pos + 2]]) as usize;
        pos = pos.checked_add(3)?.checked_add(cb_grpprl)?;
    }
    if pos + 5 > clx.len() || clx[pos] != 0x02 {
        return None;
    }
    let lcb_pcd = u32::from_le_bytes(clx[pos + 1..pos + 5].try_into().ok()?) as usize;
    let plc_start = pos + 5;
    let plc_end = plc_start.checked_add(lcb_pcd)?;
    if lcb_pcd < 16 || plc_end > clx.len() || (lcb_pcd - 4) % 12 != 0 {
        return None;
    }
    let piece_count = (lcb_pcd - 4) / 12;
    let plc = &clx[plc_start..plc_end];
    let pcd_base = (piece_count + 1) * 4;

    let mut out = String::new();
    let mut in_field_code = false;
    let mut total_chars = 0usize;

    let push_word_char = |ch: char,
                          out: &mut String,
                          in_field_code: &mut bool,
                          total_chars: &mut usize| {
        match ch {
            '\u{0013}' => *in_field_code = true,
            '\u{0014}' => *in_field_code = false,
            '\u{0015}' => *in_field_code = false,
            _ if *in_field_code => {}
            '\r' | '\n' | '\u{000B}' | '\u{000C}' => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                    *total_chars += 1;
                }
            }
            '\u{0007}' => {
                // Table cell / row delimiter
                if !out.is_empty() && !out.ends_with('\t') && !out.ends_with('\n') {
                    out.push('\t');
                    *total_chars += 1;
                }
            }
            c if is_word_readable_char(c) => {
                out.push(c);
                *total_chars += 1;
            }
            _ => {}
        }
    };

    for i in 0..piece_count.min(65_536) {
        if total_chars >= max_chars {
            break;
        }
        let cp_start = u32::from_le_bytes(plc[i * 4..i * 4 + 4].try_into().ok()?) as usize;
        let cp_end = u32::from_le_bytes(plc[(i + 1) * 4..(i + 1) * 4 + 4].try_into().ok()?) as usize;
        if cp_start >= ccp_text {
            break;
        }
        let capped_end = cp_end.min(ccp_text);
        if capped_end <= cp_start {
            continue;
        }
        let count = capped_end - cp_start;
        let pcd_off = pcd_base + i * 8;
        let fc_raw = u32::from_le_bytes(plc[pcd_off + 2..pcd_off + 6].try_into().ok()?);

        if (fc_raw & 0x4000_0000) != 0 {
            let byte_off = ((fc_raw & 0x3FFF_FFFF) / 2) as usize;
            let byte_end = byte_off.saturating_add(count).min(wd.len());
            if byte_off < byte_end {
                let decoded = encoding_rs::WINDOWS_1252.decode(&wd[byte_off..byte_end]).0;
                for ch in decoded.chars() {
                    if total_chars >= max_chars {
                        break;
                    }
                    push_word_char(ch, &mut out, &mut in_field_code, &mut total_chars);
                }
            }
        } else {
            let byte_off = fc_raw as usize;
            let byte_end = byte_off.saturating_add(count.saturating_mul(2)).min(wd.len());
            if byte_off.saturating_add(1) < byte_end {
                for pair in wd[byte_off..byte_end].chunks_exact(2) {
                    if total_chars >= max_chars {
                        break;
                    }
                    let code = u16::from_le_bytes([pair[0], pair[1]]);
                    if let Some(ch) = char::from_u32(code as u32) {
                        push_word_char(ch, &mut out, &mut in_field_code, &mut total_chars);
                    }
                }
            }
        }
    }

    let cleaned = clean_preview_text(&out, max_chars);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn extract_utf16le_readable_runs(slice: &[u8], max_chars: usize) -> String {
    let mut out = String::new();
    let mut out_chars = 0usize;
    let mut run = String::new();
    let flush_run = |run: &mut String, out: &mut String, out_chars: &mut usize, min_non_cjk: usize| -> bool {
        let trimmed = run.trim();
        let has_cjk = trimmed.chars().any(is_cjk_char);
        let len = trimmed.chars().count();
        if (has_cjk && len >= 1) || len >= min_non_cjk {
            if !out.is_empty() {
                out.push('\n');
                *out_chars += 1;
            }
            out.push_str(trimmed);
            *out_chars += len;
        }
        run.clear();
        *out_chars >= max_chars
    };

    for chunk in slice.chunks_exact(2) {
        let code = u16::from_le_bytes([chunk[0], chunk[1]]);
        if let Some(ch) = char::from_u32(code as u32) {
            if ch == '\r' || ch == '\n' || ch == '\u{0007}' {
                if flush_run(&mut run, &mut out, &mut out_chars, 2) {
                    break;
                }
            } else if is_word_readable_char(ch) {
                run.push(ch);
            } else if flush_run(&mut run, &mut out, &mut out_chars, 4) {
                break;
            }
        } else {
            run.clear();
        }
    }
    if !run.is_empty() && out_chars < max_chars {
        let _ = flush_run(&mut run, &mut out, &mut out_chars, 2);
    }
    clean_preview_text(&out, max_chars)
}

/// Fallback extractor for legacy MS-DOC / WPS `WordDocument` streams without a valid `PlcPcd`
/// piece table: probes across the full slice (not just the first 4 KB) so docs starting with
/// ASCII headers still decode CJK UTF-16LE or codepage-encoded ANSI runs cleanly.
fn extract_word_stream_text(wd: &[u8], doc_codepage: Option<u16>, max_chars: usize) -> String {
    let slice = if wd.len() >= 32 && u16::from_le_bytes([wd[0], wd[1]]) == 0xA5EC {
        let fc_min = u32::from_le_bytes([wd[0x18], wd[0x19], wd[0x1A], wd[0x1B]]) as usize;
        let fc_mac = u32::from_le_bytes([wd[0x1C], wd[0x1D], wd[0x1E], wd[0x1F]]) as usize;
        if fc_min >= 512 && fc_mac > fc_min && fc_mac <= wd.len() {
            &wd[fc_min..fc_mac.min(fc_min + 512 * 1024)]
        } else {
            let start = 2048.min(wd.len());
            &wd[start..wd.len().min(start + 256 * 1024)]
        }
    } else {
        &wd[..wd.len().min(256 * 1024)]
    };

    // Sample evenly across the whole slice (both even & odd alignments) instead of only the first 4 KB.
    // Guard against 1-byte-shifted UTF-16LE ASCII (`[0x00, 'a'] = 0x6100` falsely landing in CJK range).
    let mut best_u16_offset = 0usize;
    let mut best_u16_score = 0isize;
    let total_pairs = slice.len() / 2;
    let stride = (total_pairs / 2048).max(1);
    for align in 0..=1usize {
        if slice.len() < align + 2 {
            continue;
        }
        let sub = &slice[align..];
        let pairs = sub.len() / 2;
        let mut nul_odd = 0usize;
        let mut nul_even_ascii = 0usize;
        let mut cjk_u16 = 0usize;
        let mut sampled = 0usize;
        let mut idx = 0usize;
        while idx < pairs {
            let lo = sub[idx * 2];
            let hi = sub[idx * 2 + 1];
            if hi == 0 && (0x20..=0x7E).contains(&lo) {
                nul_odd += 1;
            } else if lo == 0 && (0x09..=0x7E).contains(&hi) {
                // Strong negative signal: shifted UTF-16LE ASCII (`[0x00, ascii]`)
                nul_even_ascii += 1;
            } else if lo != 0 {
                let code = u16::from_le_bytes([lo, hi]);
                if (0x4E00..=0x9FFF).contains(&code)
                    || (0x3040..=0x30FF).contains(&code)
                    || (0xAC00..=0xD7AF).contains(&code)
                {
                    cjk_u16 += 1;
                }
            }
            sampled += 1;
            idx += stride;
        }
        let score = (nul_odd as isize) + (cjk_u16 as isize) * 2 - (nul_even_ascii as isize) * 3;
        if sampled > 0
            && (nul_odd * 5 >= sampled || cjk_u16 * 10 >= sampled)
            && score > best_u16_score
        {
            best_u16_score = score;
            best_u16_offset = align;
        }
    }

    if best_u16_score > 0 {
        let u16_text = extract_utf16le_readable_runs(&slice[best_u16_offset..], max_chars);
        if !u16_text.is_empty() {
            return u16_text;
        }
    }

    // Single-byte / multi-byte ANSI runs (honoring OLE2 SummaryInformation codepage or smart CJK decode)
    let mut out = String::new();
    let mut out_chars = 0usize;
    let mut run = Vec::new();
    let decode_run = |bytes: &[u8]| -> String {
        if let Some(cp) = doc_codepage {
            if cp != 1252 {
                return decode_ole2_codepage(bytes, cp);
            }
        }
        if bytes.iter().any(|&b| b >= 0x80) {
            crate::parsers::encoding::decode_text_smart(bytes, false).0
        } else {
            encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
        }
    };

    for &b in slice {
        if b == b'\r' || b == b'\n' || b == b'\x0B' || b == b'\x07' {
            if run.len() >= 2 {
                let line = decode_run(&run);
                let trimmed = line.trim();
                let has_cjk = trimmed.chars().any(is_cjk_char);
                let len = trimmed.chars().count();
                if (has_cjk && len >= 1) || len >= 3 {
                    if !out.is_empty() {
                        out.push('\n');
                        out_chars += 1;
                    }
                    out.push_str(trimmed);
                    out_chars += len;
                    if out_chars >= max_chars {
                        break;
                    }
                }
            }
            run.clear();
        } else if (0x20..=0x7E).contains(&b) || b == b'\t' || b >= 0x80 {
            run.push(b);
        } else {
            if run.len() >= 4 {
                let line = decode_run(&run);
                let trimmed = line.trim();
                let has_cjk = trimmed.chars().any(is_cjk_char);
                let len = trimmed.chars().count();
                if (has_cjk && len >= 2) || len >= 5 {
                    if !out.is_empty() {
                        out.push('\n');
                        out_chars += 1;
                    }
                    out.push_str(trimmed);
                    out_chars += len;
                    if out_chars >= max_chars {
                        break;
                    }
                }
            }
            run.clear();
        }
    }

    clean_preview_text(&out, max_chars)
}

fn is_cjk_char(c: char) -> bool {
    let cp = c as u32;
    (0x3040..=0x30FF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x4E00..=0x9FFF).contains(&cp)
        || (0xAC00..=0xD7AF).contains(&cp)
}

fn is_word_readable_char(c: char) -> bool {
    let cp = c as u32;
    c == '\t'
        || (0x20..=0x7E).contains(&cp)
        || (0xA0..=0x04FF).contains(&cp)
        || (0x2000..=0x27BF).contains(&cp)
        || (0x3000..=0x30FF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x4E00..=0x9FFF).contains(&cp)
        || (0xAC00..=0xD7AF).contains(&cp)
        || (0xFF00..=0xFFEF).contains(&cp)
}

/// Find the first embedded PNG or JPEG inside a binary OLE2 stream (`Pictures` / `Preview`).
/// Uses structure-aware JPEG segment parsing so embedded EXIF thumbnails (`FF D9`) never prematurely truncate the image.
fn extract_embedded_image_from_stream(data: &[u8]) -> Option<(&'static str, &[u8])> {
    if let Some(mime) = recognized_image_mime(data) {
        return Some((mime, data));
    }
    // Search for PNG header + IEND
    const PNG_SIG: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    const PNG_IEND: &[u8] = &[0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82];
    if let Some(start) = data.windows(PNG_SIG.len()).position(|w| w == PNG_SIG) {
        if let Some(rel_end) = data[start..]
            .windows(PNG_IEND.len())
            .position(|w| w == PNG_IEND)
        {
            let end = start + rel_end + PNG_IEND.len();
            if end - start > 64 {
                return Some(("image/png", &data[start..end]));
            }
        }
    }
    // Search for JPEG SOI + structure-aware EOI
    if let Some(start) = data.windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) {
        if let Some(end) = find_jpeg_eoi_structured(data, start) {
            if end - start > 128 {
                return Some(("image/jpeg", &data[start..end]));
            }
        }
    }
    None
}

fn find_jpeg_eoi_structured(buf: &[u8], start: usize) -> Option<usize> {
    if start + 4 > buf.len() || buf[start] != 0xFF || buf[start + 1] != 0xD8 {
        return None;
    }
    let mut i = start + 2;
    while i + 1 < buf.len() {
        if buf[i] != 0xFF {
            return None;
        }
        while i < buf.len() && buf[i] == 0xFF {
            i += 1;
        }
        if i >= buf.len() {
            return None;
        }
        let marker = buf[i];
        i += 1;
        if marker == 0xD9 {
            return Some(i);
        }
        if marker == 0x00 || (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > buf.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([buf[i], buf[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > buf.len() {
            return None;
        }
        i += seg_len;
        if marker == 0xDA {
            while i + 1 < buf.len() {
                if buf[i] == 0xFF {
                    let next = buf[i + 1];
                    if next == 0xD9 {
                        return Some(i + 2);
                    } else if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                        i += 2;
                        continue;
                    }
                }
                i += 1;
            }
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_mapi_codepage_and_decodes_gbk_html_and_ansi() {
        // 32-byte header + 16-byte property entry for PidTagInternetCodepage (0x3FDE, PT_LONG = 0x0003, val = 936)
        let mut props = vec![0u8; 48];
        props[32..34].copy_from_slice(&0x0003u16.to_le_bytes());
        props[34..36].copy_from_slice(&0x3FDEu16.to_le_bytes());
        props[40..44].copy_from_slice(&936u32.to_le_bytes());
        assert_eq!(extract_mapi_codepage(&props), Some(936));

        let (gbk_subj, _, _) = encoding_rs::GB18030.encode("财务报表");
        assert_eq!(decode_msg_ansi(&gbk_subj, Some(936), false), "财务报表");

        let (gbk_html, _, _) =
            encoding_rs::GB18030.encode("<html><head><meta charset=\"gb2312\"></head><body>中文邮件正文</body></html>");
        assert!(decode_msg_html_bytes(&gbk_html, None, false).contains("中文邮件正文"));
    }

    #[test]
    fn jtd_stream_filter_rejects_binary_property_set_header() {
        let mut binary_props = vec![0xFE, 0xFF, 0x00, 0x00, 0x05, 0x00, 0x02, 0x00];
        binary_props.extend_from_slice(&[0xAB, 0xCD, 0xEF, 0x12, 0x34, 0x56, 0x78, 0x90]);
        assert!(extract_readable_jtd_stream(&binary_props, 1800).is_none());
    }

    #[test]
    fn word_stream_fallback_decodes_cjk_after_ascii_header_and_keeps_short_cells() {
        let mut buf = Vec::new();
        // Leading ASCII padding followed by UTF-16LE short Chinese headings
        for ch in "Header Title\r摘要\r姓名\u{0007}张三\r".encode_utf16() {
            buf.extend_from_slice(&ch.to_le_bytes());
        }
        let text = extract_word_stream_text(&buf, Some(936), 1000);
        assert!(text.contains("摘要"));
        assert!(text.contains("姓名"));
        assert!(text.contains("张三"));
    }

    #[test]
    fn malformed_ole2_property_set_and_ppt_stream_never_panic() {
        // Property set with extreme section offset / relative offsets that would overflow unchecked adds
        let mut bad_props = vec![0u8; 64];
        bad_props[0] = 0xFE;
        bad_props[1] = 0xFF;
        bad_props[24..28].copy_from_slice(&1u32.to_le_bytes());
        bad_props[44..48].copy_from_slice(&u32::MAX.to_le_bytes());
        let parsed = parse_ole2_property_set(&bad_props);
        assert!(parsed.strings.is_empty());

        // Deeply nested PPT container bomb (rec_ver = 0x0F repeated)
        let mut ppt_bomb = Vec::new();
        for _ in 0..6000 {
            ppt_bomb.extend_from_slice(&0x000Fu16.to_le_bytes());
            ppt_bomb.extend_from_slice(&1006u16.to_le_bytes());
            ppt_bomb.extend_from_slice(&u32::MAX.to_le_bytes());
        }
        let (_slides, text) = extract_ppt_stream_text(&ppt_bomb, 1000);
        assert!(text.is_empty());
    }
}
