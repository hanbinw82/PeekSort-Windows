use crate::models::{
    EpubBookPreview, InfoCardField, MarkdownBlock, StructuredInfoCard, XMindOutlineNode,
    XMindPreview,
};
use crate::parsers::encoding::decode_text_smart;
use crate::parsers::rich_formats::{parse_markdown_blocks, strip_html_tags};
use crate::parsers::zip_reader::{archive_temp_dir, extract_zip_entry, list_zip_entries};
use base64::Engine;
use flate2::read::DeflateDecoder;
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn read_file_bounded(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let mut f = File::open(path).ok()?;
    let mut buf = Vec::new();
    (&mut f).take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// 1. Clip Studio Paint (`.clip`): locate `CHNKSQLi` SQLite 3 database & extract `CanvasPreview` PNG.
pub fn parse_clip_studio(path: &Path) -> Option<(String, Option<u32>, Option<u32>)> {
    let sqlite_bytes = extract_clip_sqlite(path)?;
    let tmp_dir = archive_temp_dir("clip");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let tmp = tmp_dir.join(format!("ck_clip_{}.sqlite", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, &sqlite_bytes).ok()?;
    let _guard = TempFileGuard(tmp.clone());

    let conn = Connection::open_with_flags(
        &tmp,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let row = conn
        .prepare("SELECT ImageData, ImageWidth, ImageHeight FROM CanvasPreview LIMIT 1")
        .ok()
        .and_then(|mut stmt| {
            stmt.query_row([], |r| {
                let blob: Vec<u8> = r.get(0)?;
                let w: Option<u32> = r.get(1).ok();
                let h: Option<u32> = r.get(2).ok();
                Ok((blob, w, h))
            })
            .ok()
        })
        .or_else(|| {
            conn.prepare("SELECT ImageData FROM CanvasPreview LIMIT 1")
                .ok()
                .and_then(|mut stmt| {
                    stmt.query_row([], |r| {
                        let blob: Vec<u8> = r.get(0)?;
                        Ok((blob, None, None))
                    })
                    .ok()
                })
        })?;
    if row.0.len() < 16 || row.0.len() > 12 * 1024 * 1024 {
        return None;
    }
    let (w, h) = if row.1.is_some() && row.2.is_some() {
        (row.1, row.2)
    } else {
        decode_image_dims(&row.0)
    };
    let mime = if row.0.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "image/png"
    } else if row.0.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else {
        return None;
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(&row.0);
    Some((format!("data:{mime};base64,{b64}"), w, h))
}

fn extract_clip_sqlite(path: &Path) -> Option<Vec<u8>> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    if file_len < 32 {
        return None;
    }

    let mut head = [0u8; 24];
    if f.read_exact(&mut head).is_ok() && &head[0..8] == b"CSFCHUNK" {
        let mut offset: u64 = 24;
        for _ in 0..256 {
            if offset.checked_add(16).map_or(true, |e| e > file_len) {
                break;
            }
            f.seek(SeekFrom::Start(offset)).ok()?;
            let mut ch = [0u8; 16];
            f.read_exact(&mut ch).ok()?;
            let tag = &ch[0..8];
            let payload_len = u64::from_be_bytes(ch[8..16].try_into().ok()?);
            let payload_off = offset + 16;

            if tag == b"CHNKSQLi" && (100..=64 * 1024 * 1024).contains(&payload_len) {
                if payload_off.checked_add(payload_len).map_or(false, |e| e <= file_len) {
                    let mut buf = Vec::with_capacity((payload_len as usize).min(256 * 1024));
                    (&mut f).take(payload_len).read_to_end(&mut buf).ok()?;
                    if buf.len() as u64 == payload_len && buf.starts_with(b"SQLite format 3\0") {
                        return Some(buf);
                    }
                }
                break;
            }
            if tag == b"CHNKFoot" || payload_len == 0 {
                break;
            }
            offset = payload_off.checked_add(payload_len)?;
        }
    }

    // Fallback scan first 32 MB for SQLite magic (looping via read_to_end avoids short reads)
    f.seek(SeekFrom::Start(0)).ok()?;
    let limit = file_len.min(32 * 1024 * 1024);
    let mut prefix = Vec::with_capacity((limit as usize).min(256 * 1024));
    (&mut f).take(limit).read_to_end(&mut prefix).ok()?;
    let magic = b"SQLite format 3\0";
    let start = prefix.windows(magic.len()).position(|w| w == magic)?;
    if start + 32 <= prefix.len() {
        let raw_ps = u16::from_be_bytes([prefix[start + 16], prefix[start + 17]]) as usize;
        let ps = if raw_ps == 1 { 65536 } else { raw_ps };
        let pc = u32::from_be_bytes(prefix[start + 28..start + 32].try_into().ok()?) as usize;
        if ps >= 512 && pc > 0 {
            let db_len = ps.saturating_mul(pc).min(prefix.len() - start);
            return Some(prefix[start..start + db_len].to_vec());
        }
    }
    None
}

/// 2. Affinity (`.afdesign` / `.afphoto` / `.afpub`): extract embedded PNG thumbnail + pixel dimensions.
pub fn parse_affinity_thumbnail(path: &Path) -> Option<(String, Option<u32>, Option<u32>)> {
    let mut f = File::open(path).ok()?;
    let mut buf = Vec::new();
    (&mut f).take(8 * 1024 * 1024).read_to_end(&mut buf).ok()?;
    let png_sig = [0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    let iend = [0x00u8, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44];
    let mut search_from = 0usize;

    while search_from + png_sig.len() < buf.len() {
        let rel = buf[search_from..]
            .windows(png_sig.len())
            .position(|w| w == png_sig)?;
        let start = search_from + rel;
        if let Some(iend_rel) = buf[start + 8..]
            .windows(iend.len())
            .position(|w| w == iend)
        {
            let end = start + 8 + iend_rel + iend.len() + 4; // + 4-byte CRC
            if end <= buf.len() && end - start >= 64 && end - start <= 8 * 1024 * 1024 {
                let png_slice = &buf[start..end];
                let (w, h) = decode_image_dims(png_slice);
                if w.unwrap_or(0) >= 16 && h.unwrap_or(0) >= 16 {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(png_slice);
                    return Some((format!("data:image/png;base64,{b64}"), w, h));
                }
            }
        }
        search_from = start + 8;
    }
    None
}

/// 3. Procreate ZIP-based embedded thumbnail + dimensions (with `*thumb*` fallback).
pub fn parse_procreate_thumbnail(path: &Path) -> Option<(String, Option<u32>, Option<u32>)> {
    let listing = list_zip_entries(path, 300).ok()?;
    let candidates = [
        "quicklook/thumbnail.png",
        "quicklook/thumbnail.jpg",
        "quicklook/preview.png",
        "quicklook/preview.jpg",
        "thumbnail.png",
        "thumbnail.jpg",
        "preview.png",
        "preview.jpg",
    ];
    for cand in candidates {
        if let Some(entry) = listing
            .entries
            .iter()
            .find(|e| !e.is_directory && e.path.to_lowercase() == cand)
        {
            if let Ok(bytes) = extract_zip_entry(path, &entry.path, 12 * 1024 * 1024) {
                if bytes.len() > 32 {
                    return Some(encode_thumb_with_dims(&bytes));
                }
            }
        }
    }
    if let Some(entry) = listing.entries.iter().find(|e| {
        let l = e.path.to_lowercase();
        !e.is_directory
            && l.contains("thumb")
            && (l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".jpeg"))
    }) {
        if let Ok(bytes) = extract_zip_entry(path, &entry.path, 12 * 1024 * 1024) {
            if bytes.len() > 32 {
                return Some(encode_thumb_with_dims(&bytes));
            }
        }
    }
    None
}

/// 4. GoodNotes (`.goodnotes`) & Notability (`.note`) container parser:
///    extracts embedded thumbnail, embedded PDF page counts & text snippets, and Session.plist text.
pub struct NoteContainerPreview {
    pub page_count: Option<usize>,
    pub snippet: Option<String>,
    pub thumbnail_data_url: Option<String>,
}

pub fn parse_note_container(path: &Path) -> Option<NoteContainerPreview> {
    let listing = list_zip_entries(path, 600).ok()?;
    let files: Vec<_> = listing
        .entries
        .iter()
        .filter(|e| !e.is_directory)
        .collect();
    if files.is_empty() {
        return None;
    }

    // 1. Embedded thumbnail
    let mut thumb_url = None;
    let priorities = [
        "thumbnail.jpg",
        "thumbnail.png",
        "quicklook/thumbnail.png",
        "quicklook/thumbnail.jpg",
        "quicklook/preview.jpg",
    ];
    for target in priorities {
        if let Some(m) = files.iter().find(|e| {
            let l = e.path.to_lowercase();
            l == target || l.ends_with(&format!("/{target}"))
        }) {
            if let Ok(bytes) = extract_zip_entry(path, &m.path, 8 * 1024 * 1024) {
                if bytes.len() > 32 {
                    thumb_url = Some(encode_thumb_with_dims(&bytes).0);
                    break;
                }
            }
        }
    }
    if thumb_url.is_none() {
        if let Some(m) = files.iter().find(|e| {
            let l = e.path.to_lowercase();
            (l.contains("thumb") || l.contains("preview"))
                && (l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".jpeg"))
        }) {
            if let Ok(bytes) = extract_zip_entry(path, &m.path, 8 * 1024 * 1024) {
                if bytes.len() > 32 {
                    thumb_url = Some(encode_thumb_with_dims(&bytes).0);
                }
            }
        }
    }

    // 2. Embedded PDFs: count pages and extract text
    let mut total_pdf_pages = 0usize;
    let mut text_parts = Vec::new();
    let pdf_entries: Vec<_> = files
        .iter()
        .filter(|e| e.path.to_lowercase().ends_with(".pdf"))
        .collect();
    for pdf_entry in pdf_entries.iter().take(3) {
        if let Ok(pdf_bytes) = extract_zip_entry(path, &pdf_entry.path, 16 * 1024 * 1024) {
            let parsed_pdf = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let doc = lopdf::Document::load_mem(&pdf_bytes).ok()?;
                let page_count = doc.get_pages().len();
                let mut per_page = Vec::new();
                if text_parts.is_empty() && page_count > 0 {
                    for page_num in 1..=(page_count.min(3) as u32) {
                        if let Ok(txt) = doc.extract_text(&[page_num]) {
                            let cleaned = txt.split_whitespace().collect::<Vec<_>>().join(" ");
                            if !cleaned.is_empty() {
                                per_page.push(cleaned);
                            }
                        }
                    }
                }
                Some((page_count, per_page))
            }))
            .ok()
            .flatten();
            if let Some((page_count, per_page)) = parsed_pdf {
                total_pdf_pages += page_count;
                if text_parts.is_empty() && !per_page.is_empty() {
                    text_parts.push(per_page.join("\n"));
                }
            }
        }
    }

    // 3. Notability Session.plist text fallback
    let mut note_strings = Vec::new();
    if text_parts.is_empty() {
        if let Some(sess) = files
            .iter()
            .find(|e| e.path.to_lowercase().ends_with("session.plist"))
        {
            if let Ok(bytes) = extract_zip_entry(path, &sess.path, 2 * 1024 * 1024) {
                if let Ok(plist::Value::Dictionary(dict)) = plist::from_bytes(&bytes) {
                    if let Some(plist::Value::Array(objs)) = dict.get("$objects") {
                        for obj in objs {
                            if let plist::Value::String(s) = obj {
                                let t = s.trim();
                                if t.len() >= 4
                                    && t.len() <= 200
                                    && !t.starts_with('$')
                                    && !t.starts_with("NS")
                                    && !t.starts_with("NB")
                                {
                                    note_strings.push(t.to_string());
                                    if note_strings.len() >= 16 {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let img_count = files
        .iter()
        .filter(|e| {
            let l = e.path.to_lowercase();
            l.ends_with(".png")
                || l.ends_with(".jpg")
                || l.ends_with(".jpeg")
                || l.ends_with(".heic")
        })
        .count();

    let mut final_snippet = text_parts.join("\n\n");
    if final_snippet.is_empty() && !note_strings.is_empty() {
        final_snippet = note_strings.join("\n");
    }
    if final_snippet.is_empty() {
        final_snippet = format!(
            "Note archive ({} entries · PDF: {}, Images: {})",
            files.len(),
            pdf_entries.len(),
            img_count
        );
    }

    Some(NoteContainerPreview {
        page_count: if total_pdf_pages > 0 {
            Some(total_pdf_pages)
        } else {
            None
        },
        snippet: Some(final_snippet.chars().take(1800).collect()),
        thumbnail_data_url: thumb_url,
    })
}

/// 5. MindNode (`.mindnode`) parser supporting both ZIP files and directory packages -> `XMindPreview`.
pub fn parse_mindnode(path: &Path) -> Option<XMindPreview> {
    let mut thumb_bytes: Option<Vec<u8>> = None;
    let contents_xml: Option<Vec<u8>>;

    let thumb_rels = [
        "QuickLook/Preview.jpg",
        "QuickLook/Thumbnail.jpg",
        "QuickLook/Preview.png",
        "QuickLook/Thumbnail.png",
    ];

    if path.is_dir() {
        for rel in thumb_rels {
            let p = path.join(rel);
            if let Some(d) = read_file_bounded(&p, 16 * 1024 * 1024) {
                if d.len() > 32 {
                    thumb_bytes = Some(d);
                    break;
                }
            }
        }
        contents_xml = read_file_bounded(&path.join("contents.xml"), 16 * 1024 * 1024);
    } else {
        let zip_entries: Vec<String> = list_zip_entries(path, 500)
            .ok()
            .map(|l| {
                l.entries
                    .into_iter()
                    .filter(|e| !e.is_directory)
                    .map(|e| e.path)
                    .collect()
            })
            .unwrap_or_default();
        let find_suffix = |rel: &str| -> Option<&String> {
            let rel_lower = rel.to_lowercase();
            let slash_suffix = format!("/{rel_lower}");
            zip_entries.iter().find(|p| {
                let l = p.to_lowercase();
                l == rel_lower || l.ends_with(&slash_suffix)
            })
        };
        for rel in thumb_rels {
            if let Some(actual) = find_suffix(rel) {
                if let Ok(d) = extract_zip_entry(path, actual, 8 * 1024 * 1024) {
                    if d.len() > 32 {
                        thumb_bytes = Some(d);
                        break;
                    }
                }
            }
        }
        contents_xml = find_suffix("contents.xml")
            .and_then(|actual| extract_zip_entry(path, actual, 4 * 1024 * 1024).ok());
    }

    let mut outline = Vec::new();
    let mut total = 0usize;
    if let Some(xml_bytes) = contents_xml {
        if let Ok(plist::Value::Dictionary(dict)) = plist::from_bytes(&xml_bytes) {
            if let Some(plist::Value::Dictionary(mm)) = dict.get("mindMap") {
                if let Some(main_node) = mm.get("mainNode") {
                    walk_mindnode(main_node, 0, &mut outline, &mut total);
                }
            } else if let Some(plist::Value::Array(mms)) = dict.get("mindMaps") {
                for m in mms.iter().take(4) {
                    if let plist::Value::Dictionary(md) = m {
                        if let Some(main_node) = md.get("mainNode") {
                            walk_mindnode(main_node, 0, &mut outline, &mut total);
                        }
                    }
                }
            }
        }
    }

    let thumbnail_data_url = thumb_bytes.map(|b| encode_thumb_with_dims(&b).0);
    if thumbnail_data_url.is_none() && outline.is_empty() {
        return None;
    }

    let sheet_title = outline
        .first()
        .map(|n| n.title.clone())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("MindNode")
                .to_string()
        });

    Some(XMindPreview {
        sheet_title,
        outline,
        total_nodes: total,
        thumbnail_data_url,
    })
}

fn walk_mindnode(
    val: &plist::Value,
    depth: usize,
    out: &mut Vec<XMindOutlineNode>,
    total: &mut usize,
) {
    if depth > 6 || out.len() >= 200 {
        return;
    }
    let dict = match val.as_dictionary() {
        Some(d) => d,
        None => return,
    };

    let raw_title = dict.get("title").and_then(|t| match t {
        plist::Value::String(s) => Some(s.as_str()),
        plist::Value::Dictionary(td) => td.get("text").and_then(|v| v.as_string()),
        _ => None,
    });

    if let Some(raw) = raw_title {
        let clean = strip_html_tags(raw);
        if !clean.is_empty() {
            *total += 1;
            out.push(XMindOutlineNode {
                id: format!("mn_{}", *total),
                title: clean,
                depth,
            });
        }
    }

    if let Some(plist::Value::Array(subs)) = dict.get("subnodes") {
        for sub in subs {
            walk_mindnode(sub, depth + 1, out, total);
        }
    }
}

/// 6. Jupyter Notebook (`.ipynb`): full Markdown AST rendering including execution counts, raw cells & outputs.
pub fn parse_jupyter_notebook(path: &Path) -> Option<(Vec<MarkdownBlock>, Vec<String>, String)> {
    const MAX_IPYNB_JSON_BYTES: usize = 24 * 1024 * 1024;
    let file_len = path.metadata().ok()?.len();
    let mut f = File::open(path).ok()?;

    if file_len > MAX_IPYNB_JSON_BYTES as u64 {
        let mut head = Vec::new();
        (&mut f).take(256 * 1024 + 1).read_to_end(&mut head).ok()?;
        let was_truncated = head.len() > 256 * 1024;
        let bounded = &head[..head.len().min(256 * 1024)];
        let (text, _) = decode_text_smart(bounded, was_truncated);
        let summary_md = format!(
            "> Jupyter Notebook ({:.1} MB) — exceeds 24 MB inline parse limit. Showing source head.",
            file_len as f64 / (1024.0 * 1024.0)
        );
        let blocks = parse_markdown_blocks(&summary_md);
        let source_lines: Vec<String> = text.lines().take(200).map(|s| s.to_string()).collect();
        return Some((blocks, source_lines, "Jupyter (Large)".to_string()));
    }

    let mut raw = Vec::new();
    (&mut f)
        .take((MAX_IPYNB_JSON_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .ok()?;
    let was_truncated = raw.len() > MAX_IPYNB_JSON_BYTES;
    let bounded = &raw[..raw.len().min(MAX_IPYNB_JSON_BYTES)];
    let (text, _) = decode_text_smart(bounded, was_truncated);
    let val: serde_json::Value = serde_json::from_str(&text).ok()?;
    let cells = val.get("cells")?.as_array()?;
    let language = val
        .pointer("/metadata/language_info/name")
        .or_else(|| val.pointer("/metadata/kernelspec/language"))
        .and_then(|v| v.as_str())
        .unwrap_or("python")
        .to_string();
    let kernel_title = val
        .pointer("/metadata/kernelspec/display_name")
        .and_then(|v| v.as_str())
        .unwrap_or(&language);

    let max_cells = 80usize;
    let mut md_parts: Vec<String> = Vec::new();
    md_parts.push(format!(
        "> Jupyter Notebook · **{kernel_title}** · {} cells",
        cells.len()
    ));

    for (idx, cell) in cells.iter().take(max_cells).enumerate() {
        let cell_type = cell
            .get("cell_type")
            .and_then(|v| v.as_str())
            .unwrap_or("code");
        let source = match cell.get("source") {
            Some(serde_json::Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(""),
            Some(serde_json::Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        let trimmed = source.trim();
        if trimmed.is_empty() {
            continue;
        }

        match cell_type {
            "markdown" => {
                md_parts.push(trimmed.to_string());
            }
            "raw" => {
                md_parts.push(format!("```text\n{trimmed}\n```"));
            }
            _ => {
                let exec_label = match cell.get("execution_count").and_then(|v| v.as_i64()) {
                    Some(n) => format!("In [{n}]"),
                    None => format!("Cell #{}", idx + 1),
                };
                let mut block = format!("###### {exec_label}\n```{language}\n{trimmed}\n```");

                if let Some(outputs) = cell.get("outputs").and_then(|v| v.as_array()) {
                    let mut out_snippets: Vec<String> = Vec::new();
                    for out in outputs.iter().take(3) {
                        if let Some(txt) = extract_json_lines(out.get("text")) {
                            let clean = strip_ansi_escapes(&txt);
                            if !clean.is_empty() {
                                out_snippets.push(clean.chars().take(400).collect());
                            }
                        } else if let Some(plain) =
                            extract_json_lines(out.pointer("/data/text~1plain"))
                        {
                            let clean = strip_ansi_escapes(&plain);
                            if !clean.is_empty() {
                                out_snippets.push(clean.chars().take(400).collect());
                            }
                        } else if let Some(html) =
                            extract_json_lines(out.pointer("/data/text~1html"))
                        {
                            let stripped = strip_html_tags(&html);
                            if !stripped.is_empty() {
                                out_snippets.push(stripped.chars().take(400).collect());
                            }
                        } else if out.pointer("/data/image~1png").is_some()
                            || out.pointer("/data/image~1jpeg").is_some()
                            || out.pointer("/data/image~1svg+xml").is_some()
                        {
                            out_snippets.push("[Embedded Plot / Image Output]".to_string());
                        } else if let Some(ename) = out.get("ename").and_then(|v| v.as_str()) {
                            let evalue = out.get("evalue").and_then(|v| v.as_str()).unwrap_or("");
                            let clean = strip_ansi_escapes(&format!("{ename}: {evalue}"));
                            out_snippets.push(clean);
                        }
                    }
                    if !out_snippets.is_empty() {
                        let quoted = out_snippets
                            .join("\n")
                            .lines()
                            .take(8)
                            .map(|l| format!("> {l}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        block.push_str("\n\n");
                        block.push_str(&quoted);
                    }
                }
                md_parts.push(block);
            }
        }
    }

    if cells.len() > max_cells {
        md_parts.push(format!(
            "---\n*… {} remaining cells omitted*",
            cells.len() - max_cells
        ));
    }

    let combined_md = md_parts.join("\n\n");
    let blocks = parse_markdown_blocks(&combined_md);
    let source_lines: Vec<String> = text.lines().take(600).map(|s| s.to_string()).collect();
    Some((blocks, source_lines, format!("Jupyter ({language})")))
}

fn strip_ansi_escapes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out.trim().to_string()
}

fn extract_json_lines(val: Option<&serde_json::Value>) -> Option<String> {
    let s = match val? {
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join(""),
        serde_json::Value::String(st) => st.clone(),
        _ => return None,
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// 7. Kindle `.mobi` / `.azw3` / `.azw` PalmDB + MOBI + EXTH full parser -> `EpubBookPreview`.
pub fn parse_kindle_ebook(path: &Path) -> Option<EpubBookPreview> {
    let meta_len = path.metadata().ok()?.len();
    if meta_len < 86 || meta_len > 80 * 1024 * 1024 {
        return None;
    }
    let mut f = File::open(path).ok()?;
    let mut buf = Vec::new();
    // Read up to 12 MB so cover image records in larger Kindle files are reachable
    (&mut f).take(12 * 1024 * 1024).read_to_end(&mut buf).ok()?;
    if buf.len() < 86 {
        return None;
    }

    let type_creator = std::str::from_utf8(&buf[60..68]).unwrap_or("");
    if type_creator != "BOOKMOBI" && type_creator != "TEXtREAd" {
        return None;
    }

    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Kindle Book")
        .to_string();
    let pdb_raw = match buf[0..32].iter().position(|&b| b == 0) {
        Some(z) => &buf[0..z],
        None => &buf[0..32],
    };
    let pdb_name = decode_text_smart(pdb_raw, false)
        .0
        .trim()
        .replace('_', " ");

    let num_records = u16::from_be_bytes([buf[76], buf[77]]) as usize;
    if num_records == 0 || 78 + num_records * 8 > buf.len() {
        return None;
    }

    let mut record_offsets = Vec::with_capacity(num_records);
    for i in 0..num_records {
        let base = 78 + i * 8;
        let off = u32::from_be_bytes(buf[base..base + 4].try_into().ok()?) as usize;
        record_offsets.push(off);
    }

    let rec0_start = record_offsets[0];
    let rec0_end = if num_records > 1 {
        record_offsets[1]
    } else {
        buf.len()
    };
    if rec0_start >= buf.len() || rec0_end <= rec0_start || rec0_end > buf.len() {
        return None;
    }
    let rec0 = &buf[rec0_start..rec0_end];

    if rec0.len() < 132 || &rec0[16..20] != b"MOBI" {
        return Some(EpubBookPreview {
            title: if pdb_name.is_empty() {
                fallback_title
            } else {
                pdb_name
            },
            author: None,
            publisher: None,
            description: None,
            language: None,
            chapters: vec![],
            excerpt: None,
            cover_data_url: None,
        });
    }

    let mobi_hdr_len = u32::from_be_bytes(rec0[20..24].try_into().ok()?) as usize;
    let text_enc_code = u32::from_be_bytes(rec0[28..32].try_into().ok()?);
    let full_name_off = u32::from_be_bytes(rec0[84..88].try_into().ok()?) as usize;
    let full_name_len = u32::from_be_bytes(rec0[88..92].try_into().ok()?) as usize;
    let first_image_idx = u32::from_be_bytes(rec0[108..112].try_into().ok()?) as usize;
    let exth_flags = u32::from_be_bytes(rec0[128..132].try_into().ok()?);

    let decode_mobi = |bytes: &[u8]| -> String { decode_mobi_bytes(bytes, text_enc_code) };

    let mut title = if full_name_off > 0
        && full_name_len > 0
        && full_name_off
            .checked_add(full_name_len)
            .map_or(false, |e| e <= rec0.len())
    {
        let s = decode_mobi(&rec0[full_name_off..full_name_off + full_name_len])
            .trim()
            .to_string();
        if s.is_empty() {
            fallback_title.clone()
        } else {
            s
        }
    } else if !pdb_name.is_empty() {
        pdb_name
    } else {
        fallback_title
    };

    let mut author: Option<String> = None;
    let mut publisher: Option<String> = None;
    let mut description: Option<String> = None;
    let mut language: Option<String> = None;
    let mut subjects: Vec<String> = Vec::new();
    let mut cover_offset: Option<usize> = None;
    let mut thumb_offset: Option<usize> = None;

    // Parse EXTH header when bit 6 (0x40) is set
    let exth_start = 16usize.saturating_add(mobi_hdr_len);
    if (exth_flags & 0x40) != 0
        && exth_start.checked_add(12).map_or(false, |e| e <= rec0.len())
        && &rec0[exth_start..exth_start + 4] == b"EXTH"
    {
        let exth_count = u32::from_be_bytes(rec0[exth_start + 8..exth_start + 12].try_into().ok()?)
            as usize;
        let mut pos = exth_start + 12;
        for _ in 0..exth_count.min(256) {
            if pos.checked_add(8).map_or(true, |e| e > rec0.len()) {
                break;
            }
            let rec_type = u32::from_be_bytes(rec0[pos..pos + 4].try_into().ok()?);
            let rec_len = u32::from_be_bytes(rec0[pos + 4..pos + 8].try_into().ok()?) as usize;
            let Some(rec_end) = pos.checked_add(rec_len) else {
                break;
            };
            if rec_len < 8 || rec_end > rec0.len() {
                break;
            }
            let payload = &rec0[pos + 8..rec_end];
            match rec_type {
                100 => {
                    let val = decode_mobi(payload).trim().to_string();
                    if !val.is_empty() {
                        author = Some(match author {
                            Some(prev) => format!("{prev}, {val}"),
                            None => val,
                        });
                    }
                }
                101 => {
                    let val = decode_mobi(payload).trim().to_string();
                    if !val.is_empty() {
                        publisher = Some(val);
                    }
                }
                103 => {
                    let val = strip_html_tags(&decode_mobi(payload));
                    if !val.is_empty() {
                        description = Some(val.chars().take(1200).collect());
                    }
                }
                105 => {
                    let val = decode_mobi(payload).trim().to_string();
                    if !val.is_empty() && subjects.len() < 12 {
                        subjects.push(val);
                    }
                }
                201 if payload.len() >= 4 => {
                    cover_offset =
                        Some(u32::from_be_bytes(payload[0..4].try_into().ok()?) as usize);
                }
                202 if payload.len() >= 4 => {
                    thumb_offset =
                        Some(u32::from_be_bytes(payload[0..4].try_into().ok()?) as usize);
                }
                503 => {
                    let val = decode_mobi(payload).trim().to_string();
                    if !val.is_empty() {
                        title = val;
                    }
                }
                524 => {
                    let val = decode_mobi(payload).trim().to_string();
                    if !val.is_empty() {
                        language = Some(val);
                    }
                }
                _ => {}
            }
            pos += rec_len;
        }
    }

    // Extract exact EXTH cover/thumb record if available (seek on disk if record lies past initial 12 MB buffer)
    let mut cover_data_url = None;
    if let Some(chosen) = cover_offset.or(thumb_offset) {
        if first_image_idx > 0 {
            let img_rec_idx = first_image_idx.saturating_add(chosen);
            if img_rec_idx >= 1 && img_rec_idx < record_offsets.len() {
                let start = record_offsets[img_rec_idx];
                let end = if img_rec_idx + 1 < record_offsets.len() {
                    record_offsets[img_rec_idx + 1]
                } else {
                    meta_len as usize
                };
                if start < end && end - start <= 8 * 1024 * 1024 && (end as u64) <= meta_len {
                    if end <= buf.len() {
                        let slice = &buf[start..end];
                        if decode_image_dims(slice).0.is_some() {
                            cover_data_url = Some(encode_thumb_with_dims(slice).0);
                        }
                    } else if f.seek(SeekFrom::Start(start as u64)).is_ok() {
                        let want = end - start;
                        let mut cover_buf = Vec::with_capacity(want.min(256 * 1024));
                        if (&mut f).take(want as u64).read_to_end(&mut cover_buf).is_ok()
                            && cover_buf.len() == want
                            && decode_image_dims(&cover_buf).0.is_some()
                        {
                            cover_data_url = Some(encode_thumb_with_dims(&cover_buf).0);
                        }
                    }
                }
            }
        }
    }

    // Do NOT mislabel EXTH subject tags as Table of Contents chapters; attach as tags inside description instead
    if !subjects.is_empty() {
        let tag_line = format!("Tags: {}", subjects.join(" · "));
        description = Some(match description {
            Some(desc) if !desc.is_empty() => format!("{desc}\n\n{tag_line}"),
            _ => tag_line,
        });
    }

    Some(EpubBookPreview {
        title,
        author,
        publisher,
        description,
        language,
        chapters: vec![],
        excerpt: None,
        cover_data_url,
    })
}

fn decode_mobi_bytes(bytes: &[u8], text_enc_code: u32) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if text_enc_code == 65001 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    // Many Calibre/KindleGen MOBI files store UTF-8 in EXTH metadata even when text_enc_code == 1252
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    match text_enc_code {
        936 | 54936 => encoding_rs::GB18030.decode(bytes).0.into_owned(),
        932 => encoding_rs::SHIFT_JIS.decode(bytes).0.into_owned(),
        949 => encoding_rs::EUC_KR.decode(bytes).0.into_owned(),
        950 => encoding_rs::BIG5.decode(bytes).0.into_owned(),
        _ => decode_text_smart(bytes, false).0,
    }
}

/// 8. macOS `.webloc` XML/Binary plist shortcut info card.
pub fn parse_webloc(path: &Path) -> Option<(StructuredInfoCard, Vec<String>, String)> {
    let raw = read_file_bounded(path, 256 * 1024)?;
    let val: plist::Value = plist::from_bytes(&raw).ok()?;
    let url = val.as_dictionary()?.get("URL")?.as_string()?.trim().to_string();
    if url.is_empty() {
        return None;
    }
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Web Shortcut")
        .to_string();
    let host = extract_url_host(&url);
    let mut fields = vec![InfoCardField {
        label: "Target URL".into(),
        value: url.clone(),
    }];
    if let Some(ref h) = host {
        fields.push(InfoCardField {
            label: "Domain".into(),
            value: h.clone(),
        });
    }
    let (decoded, _) = decode_text_smart(&raw[..raw.len().min(64 * 1024)], false);
    let raw_lines: Vec<String> = decoded
        .lines()
        .take(120)
        .map(|s| s.to_string())
        .collect();

    Some((
        StructuredInfoCard {
            title: name,
            subtitle: host,
            badge: "WEBLOC".into(),
            fields,
            preview_image_data_url: None,
            installed_hint: None,
            action_url: Some(url),
        },
        raw_lines,
        "Plist".into(),
    ))
}

/// 9. Windows `.url` Internet Shortcut / `.excalidraw` / `.drawio` info card.
pub fn parse_url_or_diagram(path: &Path) -> Option<(StructuredInfoCard, Vec<String>, String)> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    let cap = 512 * 1024usize;
    let mut f = File::open(path).ok()?;
    let mut raw = Vec::new();
    (&mut f).take((cap + 1) as u64).read_to_end(&mut raw).ok()?;
    let was_truncated = raw.len() > cap;
    let bounded = &raw[..raw.len().min(cap)];
    let (text, enc) = decode_text_smart(bounded, was_truncated);
    let lines: Vec<String> = text.lines().take(200).map(|s| s.to_string()).collect();
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("File")
        .to_string();

    if ext == "url" {
        let target_url = lines
            .iter()
            .find_map(|l| {
                let t = l.trim();
                let (prefix, rest) = (t.get(..4)?, t.get(4..)?);
                if prefix.eq_ignore_ascii_case("url=") {
                    Some(rest.trim().to_string())
                } else {
                    None
                }
            })
            .filter(|s| !s.is_empty());
        let host = target_url.as_deref().and_then(extract_url_host);
        let mut fields = Vec::new();
        if let Some(ref u) = target_url {
            fields.push(InfoCardField {
                label: "Target URL".into(),
                value: u.clone(),
            });
        }
        if let Some(ref h) = host {
            fields.push(InfoCardField {
                label: "Domain".into(),
                value: h.clone(),
            });
        }
        return Some((
            StructuredInfoCard {
                title: name,
                subtitle: host.or_else(|| target_url.clone()),
                badge: "URL SHORTCUT".into(),
                fields,
                preview_image_data_url: None,
                installed_hint: None,
                action_url: target_url,
            },
            lines,
            enc,
        ));
    }

    if ext == "excalidraw" {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            let elements = v.get("elements").and_then(|e| e.as_array())?;
            let mut active_count = 0usize;
            let mut type_counts: HashMap<String, usize> = HashMap::new();
            let mut texts: Vec<String> = Vec::new();

            for el in elements {
                if el.get("isDeleted").and_then(|b| b.as_bool()) == Some(true) {
                    continue;
                }
                active_count += 1;
                let t = el
                    .get("type")
                    .and_then(|x| x.as_str())
                    .unwrap_or("other")
                    .to_string();
                *type_counts.entry(t.clone()).or_insert(0) += 1;
                if t == "text" {
                    if let Some(txt) = el.get("text").and_then(|x| x.as_str()) {
                        let clean = txt.trim().replace('\n', " ");
                        if !clean.is_empty() && texts.len() < 20 {
                            texts.push(clean);
                        }
                    }
                }
            }

            let mut sorted_types: Vec<_> = type_counts.into_iter().collect();
            sorted_types.sort_by(|a, b| b.1.cmp(&a.1));
            let breakdown = sorted_types
                .into_iter()
                .take(5)
                .map(|(k, c)| format!("{k}: {c}"))
                .collect::<Vec<_>>()
                .join(" · ");

            let mut fields = vec![InfoCardField {
                label: "Canvas Elements".into(),
                value: format!("{active_count} visible objects"),
            }];
            if !breakdown.is_empty() {
                fields.push(InfoCardField {
                    label: "Breakdown".into(),
                    value: breakdown,
                });
            }
            if !texts.is_empty() {
                fields.push(InfoCardField {
                    label: "Labels".into(),
                    value: texts.join(" / "),
                });
            }
            return Some((
                StructuredInfoCard {
                    title: name,
                    subtitle: Some(format!(
                        "{active_count} elements · {} text labels",
                        texts.len()
                    )),
                    badge: "EXCALIDRAW".into(),
                    fields,
                    preview_image_data_url: None,
                    installed_hint: None,
                    action_url: None,
                },
                lines,
                enc,
            ));
        }
    }

    if ext == "drawio" {
        if !text.contains("<mxfile") && !text.contains("<mxGraphModel") && !text.contains("<diagram")
        {
            return None;
        }
        let (page_names, cell_count, labels) = parse_drawio_xml(text.as_bytes());
        let mut fields = Vec::new();
        if !page_names.is_empty() {
            fields.push(InfoCardField {
                label: format!("Pages ({})", page_names.len()),
                value: page_names.join(" / "),
            });
        }
        if cell_count > 0 {
            fields.push(InfoCardField {
                label: "Nodes / Edges".into(),
                value: format!("{cell_count} diagram cells"),
            });
        }
        if !labels.is_empty() {
            fields.push(InfoCardField {
                label: "Node Labels".into(),
                value: labels.into_iter().take(18).collect::<Vec<_>>().join(" · "),
            });
        }
        if fields.is_empty() {
            fields.push(InfoCardField {
                label: "Format".into(),
                value: "draw.io XML Diagram".into(),
            });
        }
        return Some((
            StructuredInfoCard {
                title: name,
                subtitle: page_names
                    .first()
                    .cloned()
                    .or_else(|| Some("diagrams.net / Draw.io Diagram".into())),
                badge: "DRAW.IO".into(),
                fields,
                preview_image_data_url: None,
                installed_hint: None,
                action_url: None,
            },
            lines,
            enc,
        ));
    }

    None
}

fn parse_drawio_xml(bytes: &[u8]) -> (Vec<String>, usize, Vec<String>) {
    let mut page_names = Vec::new();
    let mut cell_count = 0usize;
    let mut labels = Vec::new();
    parse_drawio_xml_inner(bytes, &mut page_names, &mut cell_count, &mut labels, false);
    (page_names, cell_count, labels)
}

fn parse_drawio_xml_inner(
    bytes: &[u8],
    page_names: &mut Vec<String>,
    cell_count: &mut usize,
    labels: &mut Vec<String>,
    is_nested: bool,
) {
    let mut reader = XmlReader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut in_diagram = false;
    let mut diagram_text = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "diagram" && !is_nested {
                    in_diagram = true;
                    diagram_text.clear();
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"name" {
                            if let Ok(v) = attr.unescape_value() {
                                let t = v.trim();
                                if !t.is_empty() {
                                    page_names.push(t.to_string());
                                }
                            }
                        }
                    }
                } else if name == "mxCell" {
                    collect_drawio_cell(e, cell_count, labels);
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "diagram" && !is_nested {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"name" {
                            if let Ok(v) = attr.unescape_value() {
                                let t = v.trim();
                                if !t.is_empty() {
                                    page_names.push(t.to_string());
                                }
                            }
                        }
                    }
                } else if name == "mxCell" {
                    collect_drawio_cell(e, cell_count, labels);
                }
            }
            Ok(Event::Text(ref e)) if in_diagram => {
                if let Ok(t) = e.unescape() {
                    if diagram_text.len() < 1024 * 1024 {
                        diagram_text.push_str(&t);
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "diagram" && in_diagram {
                    in_diagram = false;
                    let payload = diagram_text.trim();
                    if !payload.is_empty() && !payload.starts_with('<') {
                        if let Some(inflated) = inflate_drawio_diagram_payload(payload) {
                            parse_drawio_xml_inner(
                                inflated.as_bytes(),
                                page_names,
                                cell_count,
                                labels,
                                true,
                            );
                        }
                    }
                    diagram_text.clear();
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
}

fn collect_drawio_cell(
    e: &quick_xml::events::BytesStart<'_>,
    cell_count: &mut usize,
    labels: &mut Vec<String>,
) {
    *cell_count += 1;
    if labels.len() < 24 {
        for attr in e.attributes().flatten() {
            if attr.key.as_ref() == b"value" {
                if let Ok(v) = attr.unescape_value() {
                    let clean = strip_html_tags(&v);
                    if !clean.is_empty() {
                        labels.push(clean);
                    }
                }
            }
        }
    }
}

/// Inflate standard diagrams.net compressed `<diagram>` content: Base64 -> raw Deflate -> URL percent-decode.
fn inflate_drawio_diagram_payload(b64_text: &str) -> Option<String> {
    let compact: String = b64_text.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() || compact.len() > 1024 * 1024 {
        return None;
    }
    let compressed = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .ok()?;
    let mut decoder = DeflateDecoder::new(compressed.as_slice());
    let mut raw = Vec::new();
    (&mut decoder)
        .take(4 * 1024 * 1024)
        .read_to_end(&mut raw)
        .ok()?;
    let encoded = String::from_utf8(raw).ok()?;
    let decoded = percent_decode_utf8(&encoded);
    if decoded.contains("<mxGraphModel") || decoded.contains("<mxCell") {
        Some(decoded)
    } else {
        None
    }
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 10. Windows/macOS Installer info card (`.exe`, `.msi`, `.msix`, `.iso`, `.dmg`, `.pkg`)
///    with installed-app check (Windows Uninstall Registry / macOS `/Applications`).
pub fn parse_installer_card(path: &Path, installed_apps: &[String]) -> StructuredInfoCard {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Installer")
        .to_string();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("exe")
        .to_uppercase();
    let size = path.metadata().map(|m| m.len()).unwrap_or(0);

    let matched_app = find_matching_installed_app(&stem, installed_apps);

    let mut fields = vec![
        InfoCardField {
            label: "Package Type".into(),
            value: ext.clone(),
        },
        InfoCardField {
            label: "File Size".into(),
            value: format!("{:.1} MB", size as f64 / (1024.0 * 1024.0)),
        },
    ];

    if let Some(app) = &matched_app {
        fields.push(InfoCardField {
            label: "Installed Status".into(),
            value: format!("Detected: {app}"),
        });
    }

    StructuredInfoCard {
        title: name,
        subtitle: Some("Software Installer / Disk Image".into()),
        badge: ext,
        fields,
        preview_image_data_url: None,
        installed_hint: matched_app,
        action_url: None,
    }
}

pub fn find_matching_installed_app(
    installer_stem: &str,
    installed_apps: &[String],
) -> Option<String> {
    let cleaned: String = installer_stem
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|tok| {
            !tok.is_empty()
                && !matches!(
                    *tok,
                    "setup"
                        | "installer"
                        | "install"
                        | "win64"
                        | "win32"
                        | "x64"
                        | "x86"
                        | "arm64"
                        | "universal"
                        | "mac"
                        | "windows"
                        | "portable"
                        | "release"
                        | "final"
                )
                && !tok.chars().all(|c| c.is_ascii_digit() || c == 'v')
        })
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");

    if cleaned.len() < 3 {
        return None;
    }

    for app in installed_apps {
        let lower_app = app.to_lowercase();
        if lower_app.contains(&cleaned) || (cleaned.contains(&lower_app) && lower_app.len() >= 4) {
            return Some(app.clone());
        }
    }
    None
}

fn decode_image_dims(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .map(|(w, h)| (Some(w), Some(h)))
        .unwrap_or((None, None))
}

fn encode_thumb_with_dims(bytes: &[u8]) -> (String, Option<u32>, Option<u32>) {
    let (w, h) = decode_image_dims(bytes);
    let mime = if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "image/png"
    } else if bytes.starts_with(b"RIFF") && bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    (format!("data:{mime};base64,{b64}"), w, h)
}

fn extract_url_host(url: &str) -> Option<String> {
    let after_scheme = url.split_once("://").map(|(_, rest)| rest)?;
    let host_port = after_scheme.split('/').next()?;
    let host = host_port.split('@').last()?.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_drawio_pages_and_cells() {
        let xml = br#"<mxfile><diagram name="Architecture"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" value="&lt;b&gt;API Gateway&lt;/b&gt;"/><mxCell id="2" value="Database"/></root></mxGraphModel></diagram><diagram name="Flow"></diagram></mxfile>"#;
        let (pages, cells, labels) = parse_drawio_xml(xml);
        assert_eq!(pages, vec!["Architecture", "Flow"]);
        assert_eq!(cells, 3);
        assert_eq!(labels, vec!["API Gateway", "Database"]);
    }

    #[test]
    fn parses_compressed_drawio_diagram_xml() {
        use flate2::write::DeflateEncoder;
        use flate2::Compression;
        use std::io::Write;

        let inner = r#"<mxGraphModel><root><mxCell id="0"/><mxCell id="1" value="订单服务"/><mxCell id="2" value="支付网关"/></root></mxGraphModel>"#;
        // URL-encode UTF-8 bytes then raw-deflate + base64 (exact diagrams.net format)
        let mut pct = String::new();
        for b in inner.as_bytes() {
            if b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~') {
                pct.push(*b as char);
            } else {
                pct.push_str(&format!("%{:02X}", b));
            }
        }
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(pct.as_bytes()).unwrap();
        let compressed = enc.finish().unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&compressed);

        let wrapped = format!(r#"<mxfile><diagram name="系统架构">{b64}</diagram></mxfile>"#);
        let (pages, cells, labels) = parse_drawio_xml(wrapped.as_bytes());
        assert_eq!(pages, vec!["系统架构"]);
        assert_eq!(cells, 3);
        assert_eq!(labels, vec!["订单服务", "支付网关"]);
    }

    #[test]
    fn decodes_mobi_utf8_and_cjk_metadata_without_cp1252_mojibake() {
        assert_eq!(decode_mobi_bytes("三体".as_bytes(), 1252), "三体");
        let (gbk_bytes, _, _) = encoding_rs::GB18030.encode("红楼梦");
        assert_eq!(decode_mobi_bytes(&gbk_bytes, 936), "红楼梦");
    }

    #[test]
    fn strips_ansi_escape_codes_in_jupyter_outputs() {
        let raw = "\x1b[0;31mValueError\x1b[0m: invalid shape";
        assert_eq!(strip_ansi_escapes(raw), "ValueError: invalid shape");
    }

    #[test]
    fn parses_url_file_with_cjk_lines_without_utf8_panic() {
        let dir = tempfile::tempdir().unwrap();
        let url_file = dir.path().join("中文快捷方式.url");
        std::fs::write(
            &url_file,
            "[InternetShortcut]\r\n中文注释=测试\r\nURL=https://example.com/path\r\n",
        )
        .unwrap();
        let (card, _, _) = parse_url_or_diagram(&url_file).expect("should parse .url safely");
        assert!(card
            .fields
            .iter()
            .any(|f| f.value == "https://example.com/path"));
    }
}
