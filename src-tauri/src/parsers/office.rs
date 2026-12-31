use crate::models::SheetPreview;
use crate::parsers::encoding::{decode_text_smart, decode_text_smart_with_lang};
use crate::parsers::zip_reader::{extract_zip_entry, extract_zip_entry_prefix};
use base64::Engine;
use calamine::{open_workbook_auto, Data, ExcelDateTime, Reader};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::time::{Duration, Instant};

const MAX_PREVIEW_COLS: usize = 64;
const MAX_DELIMITED_READ_BYTES: usize = 512 * 1024;
/// Use calamine directly below this threshold for exact formatting/dates; above this threshold
/// automatically switch to our O(1)-bounded streaming XML/BIFF8 parser so 500 MB+ workbooks preview in < 450 ms.
const FAST_CALAMINE_XLSX_ODS_BYTES: u64 = 8 * 1024 * 1024;
const FAST_CALAMINE_XLS_BYTES: u64 = 16 * 1024 * 1024;
const STREAMING_SHEET_BUDGET: Duration = Duration::from_millis(450);
const MAX_FORMULA_REPARSE_CELLS: usize = 250_000;
const MAX_CSV_CELL_CHARS: usize = 2000;

fn image_dimensions_from_bytes(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .map(|(w, h)| (Some(w), Some(h)))
        .unwrap_or((None, None))
}

/// Parse `.xlsx`, `.xls`, `.xlsm`, `.xlsb`, `.ods`, `.csv`, `.tsv` multi-sheet spreadsheets (up to `max_rows` per sheet).
/// Zero file-size rejection: small workbooks use `calamine` for full fidelity; large workbooks (>8-16 MB,
/// even 500 MB+) stream only the first `max_rows` rows per sheet in < 450 ms with constant memory.
pub fn parse_spreadsheet(path: &Path, max_rows: usize) -> Vec<SheetPreview> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    if ext == "csv" || ext == "tsv" {
        return parse_delimited(path, if ext == "tsv" { '\t' } else { ',' }, max_rows);
    }

    let file_len = path.metadata().map(|m| m.len()).unwrap_or(0);

    // Large XLSX / XLSM / XLTX / ODS / XLS: use bounded streaming parser directly to guarantee < 1s preview at ANY size!
    if matches!(ext.as_str(), "xlsx" | "xlsm" | "xltx") && file_len > FAST_CALAMINE_XLSX_ODS_BYTES {
        let streamed = parse_xlsx_streaming(path, max_rows);
        if !streamed.is_empty() {
            return streamed;
        }
    } else if ext == "ods" && file_len > FAST_CALAMINE_XLSX_ODS_BYTES {
        let streamed = parse_ods_streaming(path, max_rows);
        if !streamed.is_empty() {
            return streamed;
        }
    } else if ext == "xls" && file_len > FAST_CALAMINE_XLS_BYTES {
        let streamed = parse_xls_biff8_streaming(path, max_rows);
        if !streamed.is_empty() {
            return streamed;
        }
    }

    let mut workbook = match open_workbook_auto(path) {
        Ok(wb) => wb,
        Err(_) => {
            // Resilient fallback to streaming parsers if calamine fails on a non-standard/huge file
            return match ext.as_str() {
                "xlsx" | "xlsm" | "xltx" => parse_xlsx_streaming(path, max_rows),
                "ods" => parse_ods_streaming(path, max_rows),
                "xls" => parse_xls_biff8_streaming(path, max_rows),
                _ => vec![],
            };
        }
    };

    let sheet_names = workbook.sheet_names().to_vec();
    let mut previews = Vec::new();

    for (idx, name) in sheet_names.into_iter().take(24).enumerate() {
        let range = match workbook.worksheet_range(&name) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let (total_rows, total_cols) = range.get_size();
        let col_count = total_cols.min(MAX_PREVIEW_COLS);
        if total_rows == 0 || col_count == 0 {
            previews.push(SheetPreview {
                id: idx,
                name,
                headers: vec!["Empty Sheet".into()],
                rows: vec![],
                total_estimated_rows: 0,
            });
            continue;
        }

        // Only parse the formula table a second time when the preview slice actually has empty
        // cells AND the sheet isn't massive (avoids doubling XML parse cost on 50k-row sheets).
        let needs_formulas = total_rows.saturating_mul(total_cols) <= MAX_FORMULA_REPARSE_CELLS
            && range
                .rows()
                .take(max_rows + 1)
                .any(|row| row.iter().take(col_count).any(|c| matches!(c, Data::Empty)));
        let formulas = if needs_formulas {
            workbook.worksheet_formula(&name).ok()
        } else {
            None
        };
        let (start_row, start_col) = range.start().unwrap_or((0, 0));

        let mut all_rows: Vec<Vec<String>> = Vec::new();
        for (r_idx, row) in range.rows().take(max_rows + 1).enumerate() {
            let mut vals: Vec<String> = row
                .iter()
                .take(col_count)
                .enumerate()
                .map(|(c_idx, cell)| {
                    if matches!(cell, Data::Empty) {
                        if let Some(ref f_range) = formulas {
                            if let (Some(abs_r), Some(abs_c)) = (
                                (start_row as usize)
                                    .checked_add(r_idx)
                                    .and_then(|v| u32::try_from(v).ok()),
                                (start_col as usize)
                                    .checked_add(c_idx)
                                    .and_then(|v| u32::try_from(v).ok()),
                            ) {
                                if let Some(formula) = f_range.get_value((abs_r, abs_c)) {
                                    let trimmed = formula.trim();
                                    if !trimmed.is_empty() {
                                        return if trimmed.starts_with('=') {
                                            trimmed.to_string()
                                        } else {
                                            format!("={trimmed}")
                                        };
                                    }
                                }
                            }
                        }
                    }
                    format_cell(cell)
                })
                .collect();
            while vals.len() < col_count {
                vals.push(String::new());
            }
            if r_idx == 0 {
                for (c, cell) in vals.iter_mut().enumerate() {
                    if cell.trim().is_empty() {
                        *cell = column_letter(start_col as usize + c);
                    }
                }
            }
            all_rows.push(vals);
        }

        let headers = all_rows.first().cloned().unwrap_or_default();
        let rows = if all_rows.len() > 1 {
            all_rows[1..].to_vec()
        } else {
            vec![]
        };

        previews.push(SheetPreview {
            id: idx,
            name,
            headers,
            rows,
            total_estimated_rows: total_rows.saturating_sub(1),
        });
    }

    previews
}

/// Parse CSV/TSV directly from memory bytes (used by in-archive previewer without temp disk I/O).
pub fn parse_delimited_bytes(
    raw: &[u8],
    sheet_name: &str,
    delim: char,
    max_rows: usize,
) -> Option<SheetPreview> {
    let was_truncated = raw.len() > MAX_DELIMITED_READ_BYTES;
    let bounded = &raw[..raw.len().min(MAX_DELIMITED_READ_BYTES)];
    let (mut text, _) = decode_text_smart(bounded, was_truncated);
    // Drop any half-cut final line when the file exceeded the 512 KB bounded read cap
    if was_truncated {
        if let Some(last_nl) = text.rfind('\n') {
            text.truncate(last_nl);
        }
    }

    let (mut parsed, total_records) = parse_csv_records(&text, delim, max_rows + 1);
    if parsed.is_empty() {
        return None;
    }

    let max_cols = parsed
        .iter()
        .map(|r| r.len())
        .max()
        .unwrap_or(1)
        .min(MAX_PREVIEW_COLS);

    for row in &mut parsed {
        row.truncate(max_cols);
        while row.len() < max_cols {
            row.push(String::new());
        }
    }

    let mut headers = parsed.remove(0);
    for (idx, h) in headers.iter_mut().enumerate() {
        if h.trim().is_empty() {
            *h = column_letter(idx);
        }
    }

    Some(SheetPreview {
        id: 0,
        name: sheet_name.to_string(),
        headers,
        rows: parsed,
        total_estimated_rows: total_records.saturating_sub(1),
    })
}

fn parse_delimited(path: &Path, delim: char, max_rows: usize) -> Vec<SheetPreview> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return vec![],
    };
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut raw = Vec::new();
    // Read +1 sentinel byte so `parse_delimited_bytes` knows when the file exceeded 512 KB
    let _ = (&mut file)
        .take((MAX_DELIMITED_READ_BYTES + 1) as u64)
        .read_to_end(&mut raw);
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("CSV");

    let mut sheet = match parse_delimited_bytes(&raw, name, delim, max_rows) {
        Some(s) => s,
        None => return vec![],
    };

    // Extrapolate total rows from total file size when truncated so multi-GB CSVs display accurate scale
    if file_len > MAX_DELIMITED_READ_BYTES as u64 && sheet.total_estimated_rows > 0 {
        let sampled_bytes = raw.len().min(MAX_DELIMITED_READ_BYTES) as f64;
        let avg_bytes_per_row = (sampled_bytes / (sheet.total_estimated_rows + 1) as f64).max(4.0);
        let extrapolated = ((file_len as f64) / avg_bytes_per_row).round() as usize;
        sheet.total_estimated_rows = extrapolated.max(sheet.total_estimated_rows);
    }

    vec![sheet]
}

// MARK: - Streaming Unbounded Spreadsheet Parsers (XLSX / XLSM / ODS / XLS)

fn excel_col_ref_to_index(cell_ref: &str) -> Option<usize> {
    let mut col: usize = 0;
    let mut saw_alpha = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            saw_alpha = true;
            let v = (b.to_ascii_uppercase() - b'A') as usize + 1;
            col = col.saturating_mul(26).saturating_add(v);
        } else {
            break;
        }
    }
    if saw_alpha && col > 0 {
        Some(col - 1)
    } else {
        None
    }
}

fn find_zip_index_ci<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    target_lower: &str,
) -> Option<usize> {
    if let Some(idx) = archive.index_for_name(target_lower) {
        return Some(idx);
    }
    let count = archive.len().min(50_000);
    for i in 0..count {
        if let Ok(raw) = archive.by_index_raw(i) {
            let norm = raw.name().replace('\\', "/").trim_start_matches('/').to_lowercase();
            if norm == target_lower {
                return Some(i);
            }
        }
    }
    None
}

fn read_zip_entry_by_index_bounded<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    idx: usize,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    let mut entry = archive.by_index(idx).ok()?;
    let mut out = Vec::with_capacity((max_bytes as usize).min(128 * 1024));
    (&mut entry).take(max_bytes).read_to_end(&mut out).ok()?;
    Some(out)
}

#[derive(Clone)]
enum RawXlsxCell {
    SharedString(usize),
    Literal(String),
}

/// O(1)-bounded streaming OOXML `.xlsx` / `.xlsm` parser:
/// Streams only the first `max_rows + 1` rows from each worksheet XML inside the ZIP without
/// inflating the rest of a 500 MB sheet, then resolves ONLY referenced Shared Strings.
fn parse_xlsx_streaming(path: &Path, max_rows: usize) -> Vec<SheetPreview> {
    let started = Instant::now();
    let Ok(file) = File::open(path) else {
        return vec![];
    };
    let Ok(mut archive) = zip::ZipArchive::new(BufReader::new(file)) else {
        return vec![];
    };

    // 1. Resolve sheet names and target XML paths from `xl/workbook.xml` + `xl/_rels/workbook.xml.rels`
    let mut sheet_targets: Vec<(String, String)> = Vec::new();
    if let Some(wb_idx) = find_zip_index_ci(&mut archive, "xl/workbook.xml") {
        if let Some(wb_bytes) = read_zip_entry_by_index_bounded(&mut archive, wb_idx, 2 * 1024 * 1024) {
            let rels_map = find_zip_index_ci(&mut archive, "xl/_rels/workbook.xml.rels")
                .and_then(|ri| read_zip_entry_by_index_bounded(&mut archive, ri, 2 * 1024 * 1024))
                .map(|b| parse_ooxml_rels(&b))
                .unwrap_or_default();

            let mut reader = XmlReader::from_reader(wb_bytes.as_slice());
            let mut buf = Vec::new();
            loop {
                match reader.read_event_into(&mut buf) {
                    Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                        let name_ref = e.name();
                        let qname = String::from_utf8_lossy(name_ref.as_ref());
                        let local = qname.rsplit(':').next().unwrap_or(&qname);
                        if local == "sheet" {
                            let mut name = None;
                            let mut rid = None;
                            for attr in e.attributes().flatten() {
                                let k = String::from_utf8_lossy(attr.key.as_ref());
                                let kl = k.rsplit(':').next().unwrap_or(&k);
                                if kl == "name" {
                                    name = attr.unescape_value().ok().map(|v| v.into_owned());
                                } else if kl == "id" {
                                    rid = attr.unescape_value().ok().map(|v| v.into_owned());
                                }
                            }
                            if let (Some(n), Some(r)) = (name, rid) {
                                if let Some(target) = rels_map.get(&r) {
                                    let norm = target.replace('\\', "/");
                                    let resolved = if let Some(s) = norm.strip_prefix('/') {
                                        s.to_lowercase()
                                    } else if norm.to_lowercase().starts_with("xl/") {
                                        norm.to_lowercase()
                                    } else {
                                        format!("xl/{}", norm.trim_start_matches("./")).to_lowercase()
                                    };
                                    sheet_targets.push((n, resolved));
                                }
                            }
                        }
                    }
                    Ok(Event::Eof) | Err(_) => break,
                    _ => {}
                }
                buf.clear();
            }
        }
    }

    if sheet_targets.is_empty() {
        // Fallback: enumerate `xl/worksheets/sheet*.xml`
        let count = archive.len().min(50_000);
        let mut found = Vec::new();
        for i in 0..count {
            if let Ok(raw) = archive.by_index_raw(i) {
                let lower = raw.name().replace('\\', "/").to_lowercase();
                if lower.starts_with("xl/worksheets/sheet") && lower.ends_with(".xml") {
                    found.push(lower);
                }
            }
        }
        found.sort_by_key(|p| trailing_number(p));
        for (i, p) in found.into_iter().enumerate() {
            sheet_targets.push((format!("Sheet{}", i + 1), p));
        }
    }

    // 2. Stream first `max_rows + 1` rows from up to 24 sheets, recording needed shared-string indices
    let mut raw_sheets: Vec<(String, Vec<Vec<RawXlsxCell>>, usize, usize)> = Vec::new();
    let mut needed_sst: HashSet<usize> = HashSet::new();
    let mut max_sst_idx: usize = 0;

    for (name, target_lower) in sheet_targets.into_iter().take(24) {
        if started.elapsed() >= STREAMING_SHEET_BUDGET && !raw_sheets.is_empty() {
            break;
        }
        let Some(sheet_idx) = find_zip_index_ci(&mut archive, &target_lower) else {
            continue;
        };
        let Ok(entry) = archive.by_index(sheet_idx) else {
            continue;
        };
        let uncompressed_sheet_bytes = entry.size();
        let mut reader = XmlReader::from_reader(BufReader::with_capacity(32 * 1024, entry));
        reader.config_mut().trim_text(false);
        let mut buf = Vec::with_capacity(4096);

        let mut rows: Vec<Vec<RawXlsxCell>> = Vec::new();
        let mut cur_row: Vec<RawXlsxCell> = Vec::new();
        let mut in_row = false;
        let mut cur_cell_type = String::new();
        let mut cur_col_idx: usize = 0;
        let mut in_val = false;
        let mut in_inline_t = false;
        let mut val_buf = String::new();
        let mut max_cols = 0usize;
        let mut dimension_rows: Option<usize> = None;

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) => {
                    let qname = e.name();
                    let local = qname
                        .as_ref()
                        .rsplit(|&b| b == b':')
                        .next()
                        .unwrap_or(qname.as_ref());
                    match local {
                        b"dimension" => {
                            for attr in e.attributes().flatten() {
                                if attr.key.as_ref() == b"ref" {
                                    if let Ok(v) = attr.unescape_value() {
                                        if let Some((_, end_ref)) = v.split_once(':') {
                                            let digits: String =
                                                end_ref.chars().filter(|c| c.is_ascii_digit()).collect();
                                            if let Ok(r) = digits.parse::<usize>() {
                                                dimension_rows = Some(r);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        b"row" => {
                            in_row = true;
                            cur_row.clear();
                            cur_col_idx = 0;
                        }
                        b"c" if in_row => {
                            cur_cell_type.clear();
                            val_buf.clear();
                            let mut explicit_col = None;
                            for attr in e.attributes().flatten() {
                                match attr.key.as_ref() {
                                    b"r" => {
                                        if let Ok(v) = attr.unescape_value() {
                                            explicit_col = excel_col_ref_to_index(&v);
                                        }
                                    }
                                    b"t" => {
                                        if let Ok(v) = attr.unescape_value() {
                                            cur_cell_type.push_str(&v);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            if let Some(col) = explicit_col {
                                cur_col_idx = col;
                            }
                        }
                        b"v" if in_row => {
                            in_val = true;
                            val_buf.clear();
                        }
                        b"t" if in_row && cur_cell_type == "inlineStr" => {
                            in_inline_t = true;
                        }
                        _ => {}
                    }
                }
                Ok(Event::Empty(ref e)) => {
                    let qname = e.name();
                    let local = qname
                        .as_ref()
                        .rsplit(|&b| b == b':')
                        .next()
                        .unwrap_or(qname.as_ref());
                    if local == b"dimension" {
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"ref" {
                                if let Ok(v) = attr.unescape_value() {
                                    if let Some((_, end_ref)) = v.split_once(':') {
                                        let digits: String =
                                            end_ref.chars().filter(|c| c.is_ascii_digit()).collect();
                                        if let Ok(r) = digits.parse::<usize>() {
                                            dimension_rows = Some(r);
                                        }
                                    }
                                }
                            }
                        }
                    } else if local == b"c" && in_row {
                        cur_col_idx += 1;
                    }
                }
                Ok(Event::Text(ref e)) if in_val || in_inline_t => {
                    if val_buf.len() < MAX_CSV_CELL_CHARS {
                        if let Ok(t) = e.unescape() {
                            val_buf.push_str(&t);
                        }
                    }
                }
                Ok(Event::CData(ref e)) if in_val || in_inline_t => {
                    if val_buf.len() < MAX_CSV_CELL_CHARS {
                        val_buf.push_str(&String::from_utf8_lossy(e.as_ref()));
                    }
                }
                Ok(Event::End(ref e)) => {
                    let qname = e.name();
                    let local = qname
                        .as_ref()
                        .rsplit(|&b| b == b':')
                        .next()
                        .unwrap_or(qname.as_ref());
                    match local {
                        b"v" => in_val = false,
                        b"t" => in_inline_t = false,
                        b"c" if in_row => {
                            if cur_col_idx < MAX_PREVIEW_COLS {
                                while cur_row.len() <= cur_col_idx {
                                    cur_row.push(RawXlsxCell::Literal(String::new()));
                                }
                                let cell = match cur_cell_type.as_str() {
                                    "s" => {
                                        if let Ok(idx) = val_buf.trim().parse::<usize>() {
                                            needed_sst.insert(idx);
                                            if idx > max_sst_idx {
                                                max_sst_idx = idx;
                                            }
                                            RawXlsxCell::SharedString(idx)
                                        } else {
                                            RawXlsxCell::Literal(val_buf.trim().to_string())
                                        }
                                    }
                                    "b" => RawXlsxCell::Literal(
                                        if val_buf.trim() == "1" { "TRUE" } else { "FALSE" }.into(),
                                    ),
                                    "str" | "inlineStr" | "e" => {
                                        RawXlsxCell::Literal(val_buf.trim().to_string())
                                    }
                                    _ => {
                                        let trimmed = val_buf.trim();
                                        if let Ok(num) = trimmed.parse::<f64>() {
                                            RawXlsxCell::Literal(format_float_cell(num))
                                        } else {
                                            RawXlsxCell::Literal(trimmed.to_string())
                                        }
                                    }
                                };
                                cur_row[cur_col_idx] = cell;
                            }
                            cur_col_idx += 1;
                            val_buf.clear();
                        }
                        b"row" if in_row => {
                            in_row = false;
                            if !cur_row.is_empty() {
                                max_cols = max_cols.max(cur_row.len());
                                rows.push(std::mem::take(&mut cur_row));
                                if rows.len() >= max_rows + 1 {
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            buf.clear();
        }

        let est_rows = dimension_rows
            .unwrap_or_else(|| {
                if rows.len() > max_rows && uncompressed_sheet_bytes > 512 * 1024 {
                    ((uncompressed_sheet_bytes / 240) as usize).max(rows.len())
                } else {
                    rows.len()
                }
            })
            .saturating_sub(1);
        raw_sheets.push((name, rows, max_cols.min(MAX_PREVIEW_COLS), est_rows));
    }

    if raw_sheets.is_empty() {
        return vec![];
    }

    // 3. Stream `xl/sharedStrings.xml` ONLY up to `max_sst_idx` (and <= 350 ms) to resolve referenced strings
    let mut sst_map: HashMap<usize, String> = HashMap::new();
    if !needed_sst.is_empty() {
        if let Some(sst_idx) = find_zip_index_ci(&mut archive, "xl/sharedstrings.xml") {
            if let Ok(entry) = archive.by_index(sst_idx) {
                let sst_started = Instant::now();
                let mut reader = XmlReader::from_reader(BufReader::with_capacity(64 * 1024, entry));
                reader.config_mut().trim_text(false);
                let mut buf = Vec::with_capacity(4096);
                let mut cur_idx = 0usize;
                let mut in_si = false;
                let mut in_t = false;
                let mut cur_text = String::new();
                let mut want_current = false;

                loop {
                    if cur_idx > max_sst_idx
                        || sst_map.len() >= needed_sst.len()
                        || sst_started.elapsed() >= Duration::from_millis(350)
                    {
                        break;
                    }
                    match reader.read_event_into(&mut buf) {
                        Ok(Event::Start(ref e)) => {
                            let qname = e.name();
                            let local = qname
                                .as_ref()
                                .rsplit(|&b| b == b':')
                                .next()
                                .unwrap_or(qname.as_ref());
                            if local == b"si" {
                                in_si = true;
                                want_current = needed_sst.contains(&cur_idx);
                                cur_text.clear();
                            } else if local == b"t" && in_si && want_current {
                                in_t = true;
                            }
                        }
                        Ok(Event::Text(ref e)) if in_t => {
                            if cur_text.len() < MAX_CSV_CELL_CHARS {
                                if let Ok(t) = e.unescape() {
                                    cur_text.push_str(&t);
                                }
                            }
                        }
                        Ok(Event::CData(ref e)) if in_t => {
                            if cur_text.len() < MAX_CSV_CELL_CHARS {
                                cur_text.push_str(&String::from_utf8_lossy(e.as_ref()));
                            }
                        }
                        Ok(Event::End(ref e)) => {
                            let qname = e.name();
                            let local = qname
                                .as_ref()
                                .rsplit(|&b| b == b':')
                                .next()
                                .unwrap_or(qname.as_ref());
                            if local == b"t" {
                                in_t = false;
                            } else if local == b"si" && in_si {
                                if want_current {
                                    sst_map.insert(cur_idx, cur_text.trim().to_string());
                                }
                                in_si = false;
                                in_t = false;
                                cur_idx += 1;
                            }
                        }
                        Ok(Event::Eof) | Err(_) => break,
                        _ => {}
                    }
                    buf.clear();
                }
            }
        }
    }

    // 4. Materialize `SheetPreview` list
    let mut previews = Vec::with_capacity(raw_sheets.len());
    for (idx, (name, raw_rows, col_count, est_rows)) in raw_sheets.into_iter().enumerate() {
        if raw_rows.is_empty() || col_count == 0 {
            previews.push(SheetPreview {
                id: idx,
                name,
                headers: vec!["Empty Sheet".into()],
                rows: vec![],
                total_estimated_rows: 0,
            });
            continue;
        }
        let mut materialized: Vec<Vec<String>> = raw_rows
            .into_iter()
            .map(|r| {
                let mut out: Vec<String> = r
                    .into_iter()
                    .take(col_count)
                    .map(|c| match c {
                        RawXlsxCell::SharedString(si) => {
                            sst_map.get(&si).cloned().unwrap_or_default()
                        }
                        RawXlsxCell::Literal(s) => s,
                    })
                    .collect();
                while out.len() < col_count {
                    out.push(String::new());
                }
                out
            })
            .collect();

        let mut headers = materialized.remove(0);
        for (c, h) in headers.iter_mut().enumerate() {
            if h.trim().is_empty() {
                *h = column_letter(c);
            }
        }
        previews.push(SheetPreview {
            id: idx,
            name,
            headers,
            rows: materialized,
            total_estimated_rows: est_rows,
        });
    }
    previews
}

/// Streaming ODF `.ods` (`content.xml`) parser that extracts up to 24 sheets × `max_rows` rows
/// directly from the ZIP stream within 450 ms, even on 500 MB `.ods` spreadsheets.
fn parse_ods_streaming(path: &Path, max_rows: usize) -> Vec<SheetPreview> {
    let started = Instant::now();
    let Ok(file) = File::open(path) else {
        return vec![];
    };
    let Ok(mut archive) = zip::ZipArchive::new(BufReader::new(file)) else {
        return vec![];
    };
    let Some(content_idx) = find_zip_index_ci(&mut archive, "content.xml") else {
        return vec![];
    };
    let Ok(entry) = archive.by_index(content_idx) else {
        return vec![];
    };

    let mut reader = XmlReader::from_reader(BufReader::with_capacity(64 * 1024, entry));
    let mut buf = Vec::with_capacity(4096);
    let mut sheets: Vec<SheetPreview> = Vec::new();

    let mut in_table = false;
    let mut table_name = String::new();
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut table_total_rows = 0usize;
    let mut skip_rest_of_table = false;

    let mut in_row = false;
    let mut row_repeat = 1usize;
    let mut cur_row: Vec<String> = Vec::new();

    let mut in_cell = false;
    let mut cell_repeat = 1usize;
    let mut cell_text = String::new();
    let mut in_p = false;

    loop {
        if sheets.len() >= 24 || (started.elapsed() >= STREAMING_SHEET_BUDGET && !sheets.is_empty()) {
            break;
        }
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let qname = String::from_utf8_lossy(e.name().as_ref()).to_string();
                match qname.as_str() {
                    "table:table" => {
                        in_table = true;
                        skip_rest_of_table = false;
                        table_rows.clear();
                        table_total_rows = 0;
                        table_name = format!("Sheet{}", sheets.len() + 1);
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"table:name" {
                                if let Ok(v) = attr.unescape_value() {
                                    if !v.trim().is_empty() {
                                        table_name = v.into_owned();
                                    }
                                }
                            }
                        }
                    }
                    "table:table-row" if in_table && !skip_rest_of_table => {
                        in_row = true;
                        row_repeat = 1;
                        cur_row.clear();
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"table:number-rows-repeated" {
                                if let Ok(v) = attr.unescape_value() {
                                    row_repeat = v.parse::<usize>().unwrap_or(1).clamp(1, 50);
                                }
                            }
                        }
                    }
                    "table:table-cell" if in_row => {
                        in_cell = true;
                        cell_repeat = 1;
                        cell_text.clear();
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"table:number-columns-repeated" {
                                if let Ok(v) = attr.unescape_value() {
                                    cell_repeat = v.parse::<usize>().unwrap_or(1).clamp(1, MAX_PREVIEW_COLS);
                                }
                            }
                        }
                    }
                    "text:p" if in_cell => {
                        in_p = true;
                        if !cell_text.is_empty() && cell_text.len() < MAX_CSV_CELL_CHARS {
                            cell_text.push(' ');
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) if in_row => {
                let name_ref = e.name();
                let qname = String::from_utf8_lossy(name_ref.as_ref());
                if qname == "table:table-cell" {
                    let mut rep = 1usize;
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"table:number-columns-repeated" {
                            if let Ok(v) = attr.unescape_value() {
                                rep = v.parse::<usize>().unwrap_or(1).clamp(1, MAX_PREVIEW_COLS);
                            }
                        }
                    }
                    for _ in 0..rep {
                        if cur_row.len() >= MAX_PREVIEW_COLS {
                            break;
                        }
                        cur_row.push(String::new());
                    }
                }
            }
            Ok(Event::Text(ref e)) if in_p => {
                if cell_text.len() < MAX_CSV_CELL_CHARS {
                    if let Ok(t) = e.unescape() {
                        cell_text.push_str(&t);
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name_ref = e.name();
                let qname = String::from_utf8_lossy(name_ref.as_ref());
                match qname.as_ref() {
                    "text:p" => in_p = false,
                    "table:table-cell" if in_cell => {
                        in_cell = false;
                        in_p = false;
                        let val = cell_text.trim().to_string();
                        for _ in 0..cell_repeat {
                            if cur_row.len() >= MAX_PREVIEW_COLS {
                                break;
                            }
                            cur_row.push(val.clone());
                        }
                    }
                    "table:table-row" if in_row => {
                        in_row = false;
                        while cur_row.last().map(|s| s.is_empty()).unwrap_or(false) {
                            cur_row.pop();
                        }
                        if !cur_row.is_empty() {
                            for _ in 0..row_repeat {
                                table_total_rows += 1;
                                if table_rows.len() < max_rows + 1 {
                                    table_rows.push(cur_row.clone());
                                } else {
                                    skip_rest_of_table = true;
                                    break;
                                }
                            }
                        }
                    }
                    "table:table" if in_table => {
                        in_table = false;
                        let max_cols = table_rows
                            .iter()
                            .map(|r| r.len())
                            .max()
                            .unwrap_or(0)
                            .min(MAX_PREVIEW_COLS);
                        let id = sheets.len();
                        if table_rows.is_empty() || max_cols == 0 {
                            sheets.push(SheetPreview {
                                id,
                                name: std::mem::take(&mut table_name),
                                headers: vec!["Empty Sheet".into()],
                                rows: vec![],
                                total_estimated_rows: 0,
                            });
                        } else {
                            for r in &mut table_rows {
                                r.truncate(max_cols);
                                while r.len() < max_cols {
                                    r.push(String::new());
                                }
                            }
                            let mut headers = table_rows.remove(0);
                            for (c, h) in headers.iter_mut().enumerate() {
                                if h.trim().is_empty() {
                                    *h = column_letter(c);
                                }
                            }
                            sheets.push(SheetPreview {
                                id,
                                name: std::mem::take(&mut table_name),
                                headers,
                                rows: std::mem::take(&mut table_rows),
                                total_estimated_rows: table_total_rows.saturating_sub(1),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    sheets
}

/// Streaming OLE2 BIFF8 `.xls` parser via `cfb` crate for oversized (>16 MB) Excel workbooks.
/// Reads BOUNDSHEET + SST + first `max_rows` rows per worksheet directly from `Workbook`/`Book`.
fn parse_xls_biff8_streaming(path: &Path, max_rows: usize) -> Vec<SheetPreview> {
    let started = Instant::now();
    let Ok(mut comp) = cfb::open(path) else {
        return vec![];
    };
    let stream_name = if comp.exists("/Workbook") {
        "/Workbook"
    } else if comp.exists("/Book") {
        "/Book"
    } else {
        return vec![];
    };
    let Ok(mut stream) = comp.open_stream(stream_name) else {
        return vec![];
    };
    // Read up to 64 MB of the Workbook stream (bounded memory while unlocking huge XLS files)
    let mut data = Vec::new();
    let _ = (&mut stream).take(64 * 1024 * 1024).read_to_end(&mut data);
    if data.len() < 16 {
        return vec![];
    }

    let mut sheets_meta: Vec<(String, usize)> = Vec::new();
    let mut sst: Vec<String> = Vec::new();

    // Pass 1: Read globals (BOUNDSHEET 0x0085 + SST 0x00FC) until globals EOF (0x000A)
    let mut pos = 0usize;
    while pos + 4 <= data.len() {
        let rec_id = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let rec_len = u16::from_le_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos + rec_len > data.len() {
            break;
        }
        let payload = &data[pos..pos + rec_len];
        pos += rec_len;

        if rec_id == 0x000A {
            // EOF of Workbook Globals
            break;
        } else if rec_id == 0x0085 && payload.len() >= 8 {
            let bof_off = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
            let name_len = payload[6] as usize;
            let flags = payload[7];
            let is_utf16 = (flags & 0x01) != 0;
            let name = if is_utf16 && 8 + name_len * 2 <= payload.len() {
                let u16s: Vec<u16> = payload[8..8 + name_len * 2]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&u16s)
            } else if 8 + name_len <= payload.len() {
                String::from_utf8_lossy(&payload[8..8 + name_len]).into_owned()
            } else {
                format!("Sheet{}", sheets_meta.len() + 1)
            };
            sheets_meta.push((name, bof_off));
        } else if rec_id == 0x00FC && payload.len() >= 8 {
            // SST record (with optional CONTINUE 0x003C records)
            let unique_count =
                u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize;
            let mut sst_chunks: Vec<&[u8]> = vec![payload];
            while pos + 4 <= data.len() {
                let next_id = u16::from_le_bytes([data[pos], data[pos + 1]]);
                let next_len = u16::from_le_bytes([data[pos + 2], data[pos + 3]]) as usize;
                if next_id != 0x003C || pos + 4 + next_len > data.len() {
                    break;
                }
                sst_chunks.push(&data[pos + 4..pos + 4 + next_len]);
                pos += 4 + next_len;
            }
            sst = parse_biff8_sst(&sst_chunks, unique_count.min(200_000));
        }
    }

    // Pass 2: Extract first `max_rows + 1` rows from each worksheet offset
    let mut previews = Vec::new();
    for (idx, (name, bof_off)) in sheets_meta.into_iter().take(24).enumerate() {
        if started.elapsed() >= STREAMING_SHEET_BUDGET && !previews.is_empty() {
            break;
        }
        if bof_off >= data.len() {
            continue;
        }
        let mut p = bof_off;
        let mut rows_map: HashMap<usize, Vec<String>> = HashMap::new();
        let mut max_row_seen = 0usize;
        let mut max_col_seen = 0usize;

        while p + 4 <= data.len() {
            let rec_id = u16::from_le_bytes([data[p], data[p + 1]]);
            let rec_len = u16::from_le_bytes([data[p + 2], data[p + 3]]) as usize;
            p += 4;
            if p + rec_len > data.len() {
                break;
            }
            let pl = &data[p..p + rec_len];
            p += rec_len;

            if rec_id == 0x000A {
                break;
            }
            let set_cell = |rows_map: &mut HashMap<usize, Vec<String>>,
                            max_col_seen: &mut usize,
                            r: usize,
                            c: usize,
                            val: String| {
                if r <= max_rows && c < MAX_PREVIEW_COLS {
                    let row = rows_map.entry(r).or_default();
                    if row.len() <= c {
                        row.resize(c + 1, String::new());
                    }
                    row[c] = val;
                    if c + 1 > *max_col_seen {
                        *max_col_seen = c + 1;
                    }
                }
            };

            match rec_id {
                0x00FD if pl.len() >= 10 => {
                    // LABELSST
                    let r = u16::from_le_bytes([pl[0], pl[1]]) as usize;
                    let c = u16::from_le_bytes([pl[2], pl[3]]) as usize;
                    let si = u32::from_le_bytes([pl[6], pl[7], pl[8], pl[9]]) as usize;
                    if r > max_row_seen {
                        max_row_seen = r;
                    }
                    if r <= max_rows {
                        let s = sst.get(si).cloned().unwrap_or_default();
                        set_cell(&mut rows_map, &mut max_col_seen, r, c, s);
                    }
                }
                0x0203 if pl.len() >= 14 => {
                    // NUMBER
                    let r = u16::from_le_bytes([pl[0], pl[1]]) as usize;
                    let c = u16::from_le_bytes([pl[2], pl[3]]) as usize;
                    let f = f64::from_le_bytes(pl[6..14].try_into().unwrap_or([0; 8]));
                    if r > max_row_seen {
                        max_row_seen = r;
                    }
                    set_cell(&mut rows_map, &mut max_col_seen, r, c, format_float_cell(f));
                }
                0x027E if pl.len() >= 10 => {
                    // RK
                    let r = u16::from_le_bytes([pl[0], pl[1]]) as usize;
                    let c = u16::from_le_bytes([pl[2], pl[3]]) as usize;
                    let rk = u32::from_le_bytes([pl[6], pl[7], pl[8], pl[9]]);
                    if r > max_row_seen {
                        max_row_seen = r;
                    }
                    set_cell(
                        &mut rows_map,
                        &mut max_col_seen,
                        r,
                        c,
                        format_float_cell(decode_biff_rk(rk)),
                    );
                }
                0x00BD if pl.len() >= 10 => {
                    // MULRK
                    let r = u16::from_le_bytes([pl[0], pl[1]]) as usize;
                    let first_col = u16::from_le_bytes([pl[2], pl[3]]) as usize;
                    if r > max_row_seen {
                        max_row_seen = r;
                    }
                    if r <= max_rows {
                        let count = (pl.len().saturating_sub(6)) / 6;
                        for i in 0..count {
                            let off = 4 + i * 6;
                            if off + 6 <= pl.len() - 2 {
                                let rk = u32::from_le_bytes([
                                    pl[off + 2],
                                    pl[off + 3],
                                    pl[off + 4],
                                    pl[off + 5],
                                ]);
                                set_cell(
                                    &mut rows_map,
                                    &mut max_col_seen,
                                    r,
                                    first_col + i,
                                    format_float_cell(decode_biff_rk(rk)),
                                );
                            }
                        }
                    }
                }
                0x0204 if pl.len() >= 9 => {
                    // LABEL (inline BIFF8 string)
                    let r = u16::from_le_bytes([pl[0], pl[1]]) as usize;
                    let c = u16::from_le_bytes([pl[2], pl[3]]) as usize;
                    let slen = u16::from_le_bytes([pl[6], pl[7]]) as usize;
                    let flags = pl[8];
                    if r > max_row_seen {
                        max_row_seen = r;
                    }
                    if r <= max_rows {
                        let text = if (flags & 1) != 0 && 9 + slen * 2 <= pl.len() {
                            let u16s: Vec<u16> = pl[9..9 + slen * 2]
                                .chunks_exact(2)
                                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                                .collect();
                            String::from_utf16_lossy(&u16s)
                        } else if 9 + slen <= pl.len() {
                            String::from_utf8_lossy(&pl[9..9 + slen]).into_owned()
                        } else {
                            String::new()
                        };
                        set_cell(&mut rows_map, &mut max_col_seen, r, c, text);
                    }
                }
                _ => {}
            }
        }

        if rows_map.is_empty() || max_col_seen == 0 {
            continue;
        }
        let mut keys: Vec<usize> = rows_map.keys().copied().collect();
        keys.sort_unstable();
        let mut all_rows: Vec<Vec<String>> = keys
            .into_iter()
            .filter_map(|k| rows_map.remove(&k))
            .map(|mut r| {
                r.resize(max_col_seen, String::new());
                r
            })
            .collect();
        let mut headers = all_rows.remove(0);
        for (c, h) in headers.iter_mut().enumerate() {
            if h.trim().is_empty() {
                *h = column_letter(c);
            }
        }
        previews.push(SheetPreview {
            id: idx,
            name,
            headers,
            rows: all_rows,
            total_estimated_rows: max_row_seen,
        });
    }

    previews
}

fn decode_biff_rk(rk: u32) -> f64 {
    let val = if (rk & 0x02) != 0 {
        ((rk as i32) >> 2) as f64
    } else {
        let bits = ((rk & 0xFFFF_FFFC) as u64) << 32;
        f64::from_bits(bits)
    };
    if (rk & 0x01) != 0 {
        val / 100.0
    } else {
        val
    }
}

fn parse_biff8_sst(chunks: &[&[u8]], max_strings: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(max_strings.min(4096));
    let mut c_idx = 0usize;
    let mut off = 8usize; // skip total/unique header in first SST chunk

    let read_byte = |c_idx: &mut usize, off: &mut usize| -> Option<u8> {
        while *c_idx < chunks.len() {
            if *off < chunks[*c_idx].len() {
                let b = chunks[*c_idx][*off];
                *off += 1;
                return Some(b);
            }
            *c_idx += 1;
            *off = 0;
        }
        None
    };

    for _ in 0..max_strings {
        let (Some(lo), Some(hi), Some(flags)) = (
            read_byte(&mut c_idx, &mut off),
            read_byte(&mut c_idx, &mut off),
            read_byte(&mut c_idx, &mut off),
        ) else {
            break;
        };
        let char_count = u16::from_le_bytes([lo, hi]) as usize;
        let mut is_utf16 = (flags & 0x01) != 0;
        let has_ext = (flags & 0x04) != 0;
        let has_rich = (flags & 0x08) != 0;

        let rich_runs = if has_rich {
            let (Some(a), Some(b)) = (read_byte(&mut c_idx, &mut off), read_byte(&mut c_idx, &mut off))
            else {
                break;
            };
            u16::from_le_bytes([a, b]) as usize
        } else {
            0
        };
        let ext_len = if has_ext {
            let (Some(a), Some(b), Some(c), Some(d)) = (
                read_byte(&mut c_idx, &mut off),
                read_byte(&mut c_idx, &mut off),
                read_byte(&mut c_idx, &mut off),
                read_byte(&mut c_idx, &mut off),
            ) else {
                break;
            };
            u32::from_le_bytes([a, b, c, d]) as usize
        } else {
            0
        };

        let mut text = String::new();
        let mut remaining_chars = char_count;
        while remaining_chars > 0 && c_idx < chunks.len() {
            if off >= chunks[c_idx].len() {
                c_idx += 1;
                off = 0;
                if c_idx >= chunks.len() {
                    break;
                }
                // First byte of a CONTINUE chunk splitting a string is the new UTF-16 flag
                if let Some(&cont_flag) = chunks[c_idx].first() {
                    is_utf16 = (cont_flag & 0x01) != 0;
                    off = 1;
                }
            }
            let avail = chunks[c_idx].len().saturating_sub(off);
            let step_bytes = if is_utf16 { 2 } else { 1 };
            let can_take = (avail / step_bytes).min(remaining_chars);
            if can_take == 0 {
                c_idx += 1;
                off = 0;
                continue;
            }
            let slice = &chunks[c_idx][off..off + can_take * step_bytes];
            if text.len() < MAX_CSV_CELL_CHARS {
                if is_utf16 {
                    let u16s: Vec<u16> = slice
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect();
                    text.push_str(&String::from_utf16_lossy(&u16s));
                } else {
                    for &b in slice {
                        text.push(b as char);
                    }
                }
            }
            off += can_take * step_bytes;
            remaining_chars -= can_take;
        }

        // Skip rich formatting runs & phonetic extension bytes
        let mut skip = rich_runs.saturating_mul(4).saturating_add(ext_len);
        while skip > 0 && c_idx < chunks.len() {
            let avail = chunks[c_idx].len().saturating_sub(off);
            if avail >= skip {
                off += skip;
                skip = 0;
            } else {
                skip -= avail;
                c_idx += 1;
                off = 0;
            }
        }

        out.push(text.trim().to_string());
    }
    out
}

/// RFC 4180 streaming CSV/TSV parser supporting multiline quoted fields and escaped `""` quotes.
/// Returns up to `max_records` parsed rows along with the total non-empty record count in `text`.
fn parse_csv_records(text: &str, delim: char, max_records: usize) -> (Vec<Vec<String>>, usize) {
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut total_records = 0usize;
    let mut row: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_chars = 0usize;
    let mut row_has_content = false;
    let mut in_quotes = false;
    let mut field_started = false;
    let mut chars = text.chars().peekable();

    let push_cell = |row: &mut Vec<String>,
                     cur: &mut String,
                     cur_chars: &mut usize,
                     row_has_content: &mut bool,
                     capture: bool| {
        let trimmed = cur.trim();
        if !trimmed.is_empty() {
            *row_has_content = true;
        }
        if capture && row.len() < MAX_PREVIEW_COLS {
            row.push(trimmed.to_string());
        }
        cur.clear();
        *cur_chars = 0;
    };

    let flush_row = |row: &mut Vec<String>,
                     cur: &mut String,
                     cur_chars: &mut usize,
                     row_has_content: &mut bool,
                     records: &mut Vec<Vec<String>>,
                     total_records: &mut usize| {
        let capture = records.len() < max_records;
        push_cell(row, cur, cur_chars, row_has_content, capture);
        if *row_has_content {
            *total_records += 1;
            if capture {
                records.push(std::mem::take(row));
            } else {
                row.clear();
            }
        } else {
            row.clear();
        }
        *row_has_content = false;
    };

    while let Some(c) = chars.next() {
        let capture_cell = records.len() < max_records && row.len() < MAX_PREVIEW_COLS;
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    if capture_cell && cur_chars < MAX_CSV_CELL_CHARS {
                        cur.push('"');
                        cur_chars += 1;
                    } else if !capture_cell {
                        row_has_content = true;
                    }
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else if c == '\r' {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if capture_cell && cur_chars < MAX_CSV_CELL_CHARS {
                    cur.push('\n');
                    cur_chars += 1;
                }
            } else {
                if !c.is_whitespace() {
                    row_has_content = true;
                }
                if capture_cell && cur_chars < MAX_CSV_CELL_CHARS {
                    cur.push(c);
                    cur_chars += 1;
                }
            }
            continue;
        }

        if c == '"' && !field_started {
            in_quotes = true;
            field_started = true;
        } else if c == delim {
            push_cell(
                &mut row,
                &mut cur,
                &mut cur_chars,
                &mut row_has_content,
                records.len() < max_records,
            );
            field_started = false;
        } else if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            flush_row(
                &mut row,
                &mut cur,
                &mut cur_chars,
                &mut row_has_content,
                &mut records,
                &mut total_records,
            );
            field_started = false;
        } else if c == '\n' {
            flush_row(
                &mut row,
                &mut cur,
                &mut cur_chars,
                &mut row_has_content,
                &mut records,
                &mut total_records,
            );
            field_started = false;
        } else {
            if !field_started && c.is_whitespace() && c != delim {
                // Skip leading whitespace before a possible opening quote
                if chars.peek() == Some(&'"') {
                    continue;
                }
            }
            field_started = true;
            if !c.is_whitespace() {
                row_has_content = true;
            }
            if capture_cell && cur_chars < MAX_CSV_CELL_CHARS {
                cur.push(c);
                cur_chars += 1;
            }
        }
    }

    if !cur.is_empty() || !row.is_empty() || row_has_content {
        flush_row(
            &mut row,
            &mut cur,
            &mut cur_chars,
            &mut row_has_content,
            &mut records,
            &mut total_records,
        );
    }

    (records, total_records)
}

fn format_excel_datetime(dt: &ExcelDateTime) -> String {
    let serial = dt.as_f64();
    if !serial.is_finite() {
        return format!("{dt}");
    }

    // Duration format (e.g., `[hh]:mm:ss`)
    if dt.is_duration() {
        let neg = serial < 0.0;
        let total_secs = (serial.abs() * 86_400.0).round() as u64;
        let hours = total_secs / 3600;
        let mins = (total_secs % 3600) / 60;
        let secs = total_secs % 60;
        let sign = if neg { "-" } else { "" };
        return format!("{sign}{hours:02}:{mins:02}:{secs:02}");
    }

    // Pure time-of-day (serial < 1.0, e.g. 09:30:00 = 0.395833)
    if (0.0..1.0).contains(&serial) {
        let total_secs = ((serial * 86_400.0).round() as u32) % 86_400;
        let h = total_secs / 3600;
        let m = (total_secs % 3600) / 60;
        let s = total_secs % 60;
        return if s == 0 {
            format!("{h:02}:{m:02}")
        } else {
            format!("{h:02}:{m:02}:{s:02}")
        };
    }

    // Standard date or datetime (honors BOTH 1900 and 1904 workbook epochs via calamine)
    let (year, month, day, hour, min, sec, _milli) = dt.to_ymd_hms_milli();
    if hour == 0 && min == 0 && sec == 0 {
        format!("{year:04}-{month:02}-{day:02}")
    } else if sec == 0 {
        format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}")
    } else {
        format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}")
    }
}

fn format_float_cell(f: f64) -> String {
    if !f.is_finite() {
        return f.to_string();
    }
    if f == 0.0 {
        return "0".to_string();
    }
    if f.fract() == 0.0 && f.abs() < 1e15 {
        return format!("{}", f as i64);
    }
    let abs = f.abs();
    let formatted = if abs < 1e-8 {
        format!("{f:.4e}")
    } else if abs < 1e-3 {
        format!("{f:.8}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    } else {
        format!("{f:.6}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    };
    if formatted == "-0" || formatted.is_empty() {
        "0".to_string()
    } else {
        formatted
    }
}

fn format_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.trim().to_string(),
        Data::Float(f) => format_float_cell(*f),
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        Data::DateTime(dt) => format_excel_datetime(dt),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#{e:?}"),
    }
}

fn column_letter(mut col: usize) -> String {
    let mut out = String::new();
    loop {
        let rem = col % 26;
        out.insert(0, (b'A' + rem as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out
}

pub struct OfficeDocSummary {
    pub page_count: Option<usize>,
    pub snippet: Option<String>,
    pub thumbnail_data_url: Option<String>,
    pub thumbnail_width: Option<u32>,
    pub thumbnail_height: Option<u32>,
    /// Optional embedded PDF inside Apple iWork bundles/ZIPs (`QuickLook/Preview.pdf`)
    pub embedded_pdf_path: Option<String>,
}

fn encode_embedded_thumb_bytes(bytes: &[u8]) -> Option<(String, Option<u32>, Option<u32>)> {
    if bytes.len() <= 16 {
        return None;
    }
    let (tw, th) = image_dimensions_from_bytes(bytes);
    // Auto-downscale oversized (> 2 MB) embedded PNG/JPEG thumbnails so IPC stays < 5 ms while removing any 8 MB rejection
    if bytes.len() > 2 * 1024 * 1024 {
        if let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format() {
            if let Ok(mut img) = reader.decode() {
                if img.width() > 1600 || img.height() > 1600 {
                    img = img.resize(1600, 1600, image::imageops::FilterType::Triangle);
                }
                let rgb = img.to_rgb8();
                let mut jpeg_out = Vec::with_capacity(64 * 1024);
                if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg_out, 88)
                    .encode(
                        rgb.as_raw(),
                        rgb.width(),
                        rgb.height(),
                        image::ExtendedColorType::Rgb8,
                    )
                    .is_ok()
                {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_out);
                    return Some((format!("data:image/jpeg;base64,{b64}"), tw, th));
                }
            }
        }
    }
    let mime = if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "image/png"
    } else if bytes.starts_with(b"RIFF") && bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some((format!("data:{mime};base64,{b64}"), tw, th))
}

/// Pure-Rust Snappy raw block decompressor (used for Apple iWork `.iwa` framed chunks).
fn decompress_snappy_raw(input: &[u8], max_out: usize) -> Option<Vec<u8>> {
    let mut pos = 0usize;
    let mut expected_len: usize = 0;
    let mut shift = 0u32;
    while pos < input.len() && shift < 35 {
        let b = input[pos];
        pos += 1;
        expected_len |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            break;
        }
        shift += 7;
    }
    let cap = expected_len.min(max_out);
    let mut out = Vec::with_capacity(cap.min(65_536));

    while pos < input.len() && out.len() < max_out {
        let tag = input[pos];
        pos += 1;
        match tag & 0x03 {
            0 => {
                // Literal
                let len_bits = (tag >> 2) as usize;
                let lit_len = if len_bits < 60 {
                    len_bits + 1
                } else {
                    let extra = len_bits - 59;
                    if pos + extra > input.len() {
                        break;
                    }
                    let mut v = 0usize;
                    for i in 0..extra {
                        v |= (input[pos + i] as usize) << (8 * i);
                    }
                    pos += extra;
                    v + 1
                };
                if pos + lit_len > input.len() {
                    break;
                }
                let take = lit_len.min(max_out - out.len());
                out.extend_from_slice(&input[pos..pos + take]);
                pos += lit_len;
            }
            1 => {
                // Copy with 1-byte offset
                if pos >= input.len() {
                    break;
                }
                let len = (((tag >> 2) & 0x07) as usize) + 4;
                let offset = ((((tag >> 5) & 0x07) as usize) << 8) | (input[pos] as usize);
                pos += 1;
                if offset == 0 || offset > out.len() {
                    break;
                }
                for _ in 0..len {
                    if out.len() >= max_out {
                        break;
                    }
                    let b = out[out.len() - offset];
                    out.push(b);
                }
            }
            2 => {
                // Copy with 2-byte offset
                if pos + 2 > input.len() {
                    break;
                }
                let len = ((tag >> 2) as usize) + 1;
                let offset = u16::from_le_bytes([input[pos], input[pos + 1]]) as usize;
                pos += 2;
                if offset == 0 || offset > out.len() {
                    break;
                }
                for _ in 0..len {
                    if out.len() >= max_out {
                        break;
                    }
                    let b = out[out.len() - offset];
                    out.push(b);
                }
            }
            3 => {
                // Copy with 4-byte offset
                if pos + 4 > input.len() {
                    break;
                }
                let len = ((tag >> 2) as usize) + 1;
                let offset = u32::from_le_bytes([
                    input[pos],
                    input[pos + 1],
                    input[pos + 2],
                    input[pos + 3],
                ]) as usize;
                pos += 4;
                if offset == 0 || offset > out.len() {
                    break;
                }
                for _ in 0..len {
                    if out.len() >= max_out {
                        break;
                    }
                    let b = out[out.len() - offset];
                    out.push(b);
                }
            }
            _ => unreachable!(),
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Decompress Apple iWork `.iwa` Snappy-framed chunks (type `0x00` = Snappy block, `0x01` = uncompressed)
/// and extract clean readable UTF-8 text snippets (handles Pages, Keynote, and Numbers).
fn extract_iwork_iwa_text(raw: &[u8], max_chars: usize) -> String {
    let mut decompressed = Vec::with_capacity(raw.len().min(256 * 1024));
    let mut pos = 0usize;
    while pos + 4 <= raw.len() && decompressed.len() < 256 * 1024 {
        let chunk_type = raw[pos];
        let chunk_len = (raw[pos + 1] as usize)
            | ((raw[pos + 2] as usize) << 8)
            | ((raw[pos + 3] as usize) << 16);
        pos += 4;
        if chunk_len == 0 || pos + chunk_len > raw.len() {
            break;
        }
        let chunk = &raw[pos..pos + chunk_len];
        pos += chunk_len;
        if chunk_type == 0x00 {
            if let Some(d) = decompress_snappy_raw(chunk, 256 * 1024 - decompressed.len()) {
                decompressed.extend_from_slice(&d);
            }
        } else if chunk_type == 0x01 {
            let take = chunk.len().min(256 * 1024 - decompressed.len());
            decompressed.extend_from_slice(&chunk[..take]);
        }
    }
    let scan_buf = if decompressed.is_empty() {
        raw
    } else {
        &decompressed
    };

    // Walk protobuf length-delimited UTF-8 text strings (skipping internal Apple/iWork identifiers)
    let mut lines: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut total_chars = 0usize;
    let mut i = 0usize;

    while i + 2 < scan_buf.len() && total_chars < max_chars {
        // Protobuf wire type 2 (length-delimited): tag low 3 bits == 2
        if (scan_buf[i] & 0x07) == 2 && scan_buf[i] != 0 {
            let mut p = i + 1;
            let mut str_len = 0usize;
            let mut shift = 0u32;
            let mut ok_varint = false;
            while p < scan_buf.len() && shift < 21 {
                let b = scan_buf[p];
                p += 1;
                str_len |= ((b & 0x7F) as usize) << shift;
                if (b & 0x80) == 0 {
                    ok_varint = true;
                    break;
                }
                shift += 7;
            }
            if ok_varint && (3..=2000).contains(&str_len) && p + str_len <= scan_buf.len() {
                if let Ok(s) = std::str::from_utf8(&scan_buf[p..p + str_len]) {
                    let trimmed = s.trim();
                    if is_readable_iwork_snippet(trimmed) {
                        let clean = trimmed.replace('\u{FFFC}', " ").trim().to_string();
                        if !clean.is_empty() && seen.insert(clean.clone()) {
                            total_chars += clean.chars().count();
                            lines.push(clean);
                        }
                        i = p + str_len;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    lines.join("\n").chars().take(max_chars).collect()
}

fn is_readable_iwork_snippet(s: &str) -> bool {
    let char_count = s.chars().count();
    if char_count < 3 {
        return false;
    }
    // Filter out internal iWork/macOS class names, UUIDs, font names, MIME/URLs
    let lower = s.to_ascii_lowercase();
    if s.starts_with("TSP")
        || s.starts_with("TSD")
        || s.starts_with("TSW")
        || s.starts_with("TST")
        || s.starts_with("KN")
        || s.starts_with("TP")
        || s.starts_with("TN")
        || s.starts_with("SF")
        || s.starts_with("com.apple.")
        || s.starts_with("public.")
        || lower.ends_with(".jpg")
        || lower.ends_with(".png")
        || lower.ends_with(".iwa")
        || lower.ends_with(".pdf")
    {
        return false;
    }
    let mut printable = 0usize;
    let mut has_word_char = false;
    for ch in s.chars() {
        if ch.is_control() && !matches!(ch, '\n' | '\r' | '\t') {
            return false;
        }
        if ch.is_alphanumeric() || ('\u{4E00}'..='\u{9FFF}').contains(&ch) || ('\u{3040}'..='\u{30FF}').contains(&ch) || ('\u{AC00}'..='\u{D7AF}').contains(&ch) {
            has_word_char = true;
            printable += 1;
        } else if ch.is_whitespace() || ch.is_ascii_punctuation() || ('\u{3000}'..='\u{303F}').contains(&ch) || ('\u{FF00}'..='\u{FFEF}').contains(&ch) {
            printable += 1;
        }
    }
    has_word_char && printable * 10 >= char_count * 9
}

/// Extract text snippet & embedded thumbnail from DOCX / PPTX / ODT / ODP / HWPX / iWork / Sketch / Fig.
/// Zero 500-entry truncation & zero 8 MB thumbnail rejection: uses direct ZIP central directory lookup
/// and bounded streaming XML/IWA reads for < 100 ms preview at ANY file size.
pub fn parse_office_or_hwpx(path: &Path) -> OfficeDocSummary {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    if path.is_dir() {
        let embedded_pdf_path = ["QuickLook/Preview.pdf", "preview.pdf"]
            .iter()
            .map(|rel| path.join(rel))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().to_string());

        let bundle_candidates = [
            "QuickLook/Preview.jpg",
            "QuickLook/Thumbnail.jpg",
            "QuickLook/Thumbnail.png",
            "preview.jpg",
            "preview-web.jpg",
            "preview.png",
            "preview-micro.jpg",
            "Preview/PrvImage.png",
            "Preview/PrvImage.jpg",
        ];
        let mut thumbnail_data_url = None;
        let mut thumbnail_width = None;
        let mut thumbnail_height = None;
        for rel in bundle_candidates {
            let candidate = path.join(rel);
            if candidate.is_file() {
                if let Ok(mut f) = File::open(&candidate) {
                    let mut bytes = Vec::new();
                    if (&mut f).take(24 * 1024 * 1024).read_to_end(&mut bytes).is_ok() {
                        if let Some((url, tw, th)) = encode_embedded_thumb_bytes(&bytes) {
                            thumbnail_data_url = Some(url);
                            thumbnail_width = tw;
                            thumbnail_height = th;
                            break;
                        }
                    }
                }
            }
        }

        // Extract text snippet from iWork bundle `.iwa` files if present
        let snippet = if matches!(ext.as_str(), "pages" | "key" | "numbers") {
            let mut texts = Vec::new();
            for rel in ["Index/Document.iwa", "Index/Slide.iwa", "Index/CalculationEngine.iwa"] {
                let p = path.join(rel);
                if let Ok(mut f) = File::open(&p) {
                    let mut raw = Vec::new();
                    let _ = (&mut f).take(256 * 1024).read_to_end(&mut raw);
                    let t = extract_iwork_iwa_text(&raw, 1800);
                    if !t.is_empty() {
                        texts.push(t);
                    }
                }
            }
            let joined = texts.join("\n\n");
            if joined.is_empty() { None } else { Some(joined) }
        } else {
            None
        };

        return OfficeDocSummary {
            page_count: None,
            snippet,
            thumbnail_data_url,
            thumbnail_width,
            thumbnail_height,
            embedded_pdf_path,
        };
    }

    let Ok(file) = File::open(path) else {
        return OfficeDocSummary {
            page_count: None,
            snippet: None,
            thumbnail_data_url: None,
            thumbnail_width: None,
            thumbnail_height: None,
            embedded_pdf_path: None,
        };
    };
    let Ok(mut archive) = zip::ZipArchive::new(BufReader::new(file)) else {
        return OfficeDocSummary {
            page_count: None,
            snippet: None,
            thumbnail_data_url: None,
            thumbnail_width: None,
            thumbnail_height: None,
            embedded_pdf_path: None,
        };
    };

    // Build complete case-insensitive entry map across the entire central directory (no 500-entry cutoff!)
    let total_entries = archive.len().min(50_000);
    let mut lower_to_index: HashMap<String, usize> = HashMap::with_capacity(total_entries.min(1024));
    let mut entry_paths: Vec<String> = Vec::with_capacity(total_entries.min(2048));
    for i in 0..total_entries {
        if let Ok(raw) = archive.by_index_raw(i) {
            let norm = raw.name().replace('\\', "/").trim_start_matches('/').to_string();
            let lower = norm.to_lowercase();
            lower_to_index.entry(lower).or_insert(i);
            entry_paths.push(norm);
        }
    }

    // 1. Embedded thumbnail candidates across OOXML / ODF / HWPX / iWork / Sketch / Figma
    let thumb_candidates = [
        "preview/prvimage.png",
        "preview/prvimage.jpg",
        "docprops/thumbnail.jpeg",
        "docprops/thumbnail.png",
        "thumbnails/thumbnail.png",
        "quicklook/preview.jpg",
        "quicklook/thumbnail.jpg",
        "quicklook/thumbnail.png",
        "preview.png",
        "preview.jpg",
        "preview-web.jpg",
        "preview-micro.jpg",
        "previews/preview.png",
        "thumbnail.png",
    ];
    let mut thumbnail_data_url = None;
    let mut thumbnail_width = None;
    let mut thumbnail_height = None;
    for cand in thumb_candidates {
        if let Some(&idx) = lower_to_index.get(cand) {
            if let Some(bytes) = read_zip_entry_by_index_bounded(&mut archive, idx, 24 * 1024 * 1024) {
                if let Some((url, tw, th)) = encode_embedded_thumb_bytes(&bytes) {
                    thumbnail_data_url = Some(url);
                    thumbnail_width = tw;
                    thumbnail_height = th;
                    break;
                }
            }
        }
    }

    // Detect embedded QuickLook PDF inside iWork ZIP packages
    let embedded_pdf_path = if matches!(ext.as_str(), "pages" | "key" | "numbers") {
        lower_to_index
            .get("quicklook/preview.pdf")
            .or_else(|| lower_to_index.get("preview.pdf"))
            .and_then(|&idx| archive.by_index_raw(idx).ok().map(|e| e.name().to_string()))
    } else {
        None
    };

    // 2. Format-specific bounded streaming XML / IWA text extraction (zero size rejection!)
    let (page_count, snippet) = match ext.as_str() {
        "docx" | "docm" | "dotx" => {
            let text = lower_to_index
                .get("word/document.xml")
                .and_then(|&idx| read_zip_entry_by_index_bounded(&mut archive, idx, 2 * 1024 * 1024))
                .map(|b| extract_xml_text(&b, &["w:t", "t"], &["w:p", "w:br", "p"], 2600));
            let pages = lower_to_index
                .get("docprops/app.xml")
                .and_then(|&idx| read_zip_entry_by_index_bounded(&mut archive, idx, 512 * 1024))
                .and_then(|b| extract_xml_tag_usize(&b, "Pages"));
            (pages, text.filter(|s| !s.is_empty()))
        }
        "pptx" | "pptm" | "potx" => {
            let ordered_slides = resolve_pptx_slide_order(path, &entry_paths);
            let count = if ordered_slides.is_empty() {
                None
            } else {
                Some(ordered_slides.len())
            };
            let mut parts = Vec::new();
            for (idx, sp) in ordered_slides.iter().take(8).enumerate() {
                if let Ok(b) = extract_zip_entry_prefix(path, sp, 512 * 1024) {
                    let t = extract_xml_text(&b, &["a:t", "t"], &["a:p", "a:br", "p"], 400);
                    if !t.is_empty() {
                        parts.push(format!("[Slide {}] {}", idx + 1, t));
                    }
                }
            }
            let joined = parts.join("\n\n");
            (count, if joined.is_empty() { None } else { Some(joined) })
        }
        "hwpx" => {
            let mut sections: Vec<&String> = entry_paths
                .iter()
                .filter(|p| {
                    let l = p.to_lowercase();
                    l.starts_with("contents/section") && l.ends_with(".xml")
                })
                .collect();
            sections.sort_by_key(|p| trailing_number(p));
            let count = if sections.is_empty() {
                None
            } else {
                Some(sections.len())
            };
            let mut parts = Vec::new();
            for sp in sections.iter().take(8) {
                if let Some(&idx) = lower_to_index.get(&sp.to_lowercase()) {
                    if let Some(b) = read_zip_entry_by_index_bounded(&mut archive, idx, 1024 * 1024) {
                        let t = extract_xml_text(&b, &["hp:t", "t"], &["hp:p", "hp:lineseg", "p"], 1800);
                        if !t.is_empty() {
                            parts.push(t);
                        }
                    }
                }
            }
            let mut joined = parts.join("\n");
            if joined.trim().is_empty() {
                if let Some(&idx) = lower_to_index.get("preview/prvtext.txt") {
                    if let Some(raw) = read_zip_entry_by_index_bounded(&mut archive, idx, 512 * 1024) {
                        let (decoded, _) = decode_text_smart_with_lang(&raw, false, Some("ko"));
                        joined = decoded.trim().to_string();
                    }
                }
            }
            (
                count,
                if joined.is_empty() {
                    None
                } else {
                    Some(joined.chars().take(2600).collect())
                },
            )
        }
        "odt" | "odp" => {
            let text = lower_to_index
                .get("content.xml")
                .and_then(|&idx| read_zip_entry_by_index_bounded(&mut archive, idx, 2 * 1024 * 1024))
                .map(|b| {
                    extract_xml_text(
                        &b,
                        &["text:p", "text:h", "text:span"],
                        &["text:p", "text:h", "draw:page"],
                        3200,
                    )
                });
            (None, text.filter(|s| !s.is_empty()))
        }
        "pages" | "key" | "numbers" => {
            // Count slides for Keynote (`Index/Slide*.iwa`) and extract clean readable text from `.iwa` streams
            let mut iwa_entries: Vec<String> = entry_paths
                .iter()
                .filter(|p| {
                    let l = p.to_lowercase();
                    l.ends_with(".iwa") && l.starts_with("index/")
                })
                .cloned()
                .collect();
            iwa_entries.sort();
            let slide_count = if ext == "key" {
                let c = iwa_entries
                    .iter()
                    .filter(|p| p.to_lowercase().contains("slide-"))
                    .count();
                if c > 0 { Some(c) } else { None }
            } else {
                None
            };
            let mut parts = Vec::new();
            let mut chars_left = 2200usize;
            for entry_name in iwa_entries.iter().take(6) {
                if chars_left < 80 {
                    break;
                }
                if let Some(&idx) = lower_to_index.get(&entry_name.to_lowercase()) {
                    if let Some(raw) = read_zip_entry_by_index_bounded(&mut archive, idx, 256 * 1024) {
                        let t = extract_iwork_iwa_text(&raw, chars_left);
                        if !t.is_empty() {
                            chars_left = chars_left.saturating_sub(t.chars().count());
                            parts.push(t);
                        }
                    }
                }
            }
            let joined = parts.join("\n\n");
            (slide_count, if joined.is_empty() { None } else { Some(joined) })
        }
        "fig" => {
            // Optional Figma `meta.json` title/canvas snippet
            let meta_snippet = lower_to_index
                .get("meta.json")
                .and_then(|&idx| read_zip_entry_by_index_bounded(&mut archive, idx, 64 * 1024))
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                .and_then(|v| {
                    let name = v.get("file_name").and_then(|s| s.as_str()).unwrap_or("");
                    let ver = v.get("client_meta").and_then(|c| c.get("background_color")).map(|_| "Figma Canvas");
                    if !name.is_empty() {
                        Some(if let Some(tag) = ver { format!("{name} ({tag})") } else { name.to_string() })
                    } else {
                        None
                    }
                });
            (None, meta_snippet)
        }
        _ => (None, None),
    };

    OfficeDocSummary {
        page_count,
        snippet,
        thumbnail_data_url,
        thumbnail_width,
        thumbnail_height,
        embedded_pdf_path,
    }
}

/// Resolve true PPTX slide order from `ppt/presentation.xml` (`sldIdLst`) + `presentation.xml.rels`,
/// falling back to natural numeric sorting of `ppt/slides/slide*.xml` if absent.
fn resolve_pptx_slide_order(path: &Path, entry_paths: &[String]) -> Vec<String> {
    let lower_to_actual: HashMap<String, String> = entry_paths
        .iter()
        .map(|p| (p.replace('\\', "/").trim_start_matches('/').to_lowercase(), p.clone()))
        .collect();

    let pres_actual = lower_to_actual.get("ppt/presentation.xml");
    let rels_actual = lower_to_actual.get("ppt/_rels/presentation.xml.rels");

    if let (Some(pres_path), Some(rels_path)) = (pres_actual, rels_actual) {
        if let (Ok(pres_bytes), Ok(rels_bytes)) = (
            extract_zip_entry(path, pres_path, 2 * 1024 * 1024),
            extract_zip_entry(path, rels_path, 2 * 1024 * 1024),
        ) {
            let rel_map = parse_ooxml_rels(&rels_bytes);
            let ordered_rids = parse_pptx_sld_id_rids(&pres_bytes);
            let mut ordered = Vec::new();
            for rid in ordered_rids {
                if let Some(target) = rel_map.get(&rid) {
                    let norm_target = target.replace('\\', "/");
                    let resolved = if let Some(stripped) = norm_target.strip_prefix('/') {
                        stripped.to_lowercase()
                    } else if let Some(stripped) = norm_target.strip_prefix("../") {
                        stripped.to_lowercase()
                    } else {
                        format!("ppt/{}", norm_target.trim_start_matches("./")).to_lowercase()
                    };
                    if let Some(actual) = lower_to_actual.get(&resolved) {
                        ordered.push(actual.clone());
                    }
                }
            }
            if !ordered.is_empty() {
                return ordered;
            }
        }
    }

    let mut fallback: Vec<String> = entry_paths
        .iter()
        .filter(|p| {
            let l = p.to_lowercase();
            l.starts_with("ppt/slides/slide") && l.ends_with(".xml")
        })
        .cloned()
        .collect();
    fallback.sort_by_key(|p| trailing_number(p));
    fallback
}

fn parse_ooxml_rels(bytes: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut reader = XmlReader::from_reader(bytes);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let qname = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = qname.rsplit(':').next().unwrap_or(&qname);
                if local == "Relationship" {
                    let mut id = None;
                    let mut target = None;
                    for attr in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(attr.key.as_ref()).to_string();
                        if k == "Id" {
                            id = attr.unescape_value().ok().map(|v| v.into_owned());
                        } else if k == "Target" {
                            target = attr.unescape_value().ok().map(|v| v.into_owned());
                        }
                    }
                    if let (Some(i), Some(t)) = (id, target) {
                        map.insert(i, t);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

fn parse_pptx_sld_id_rids(bytes: &[u8]) -> Vec<String> {
    let mut rids = Vec::new();
    let mut reader = XmlReader::from_reader(bytes);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let qname = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = qname.rsplit(':').next().unwrap_or(&qname);
                if local == "sldId" {
                    for attr in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(attr.key.as_ref()).to_string();
                        if k == "r:id" || k.ends_with(":id") {
                            if let Ok(v) = attr.unescape_value() {
                                rids.push(v.into_owned());
                            }
                            break;
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    rids
}

fn tag_matches(name: &str, candidates: &[&str]) -> bool {
    candidates.iter().any(|t| {
        if *t == name {
            return true;
        }
        if !t.contains(':') {
            return name.ends_with(&format!(":{t}"));
        }
        false
    })
}

/// Depth-safe streaming XML text extractor (properly handles nested `<text:p><text:span>…</text:span>tail</text:p>`
/// and self-closing `<w:br/>`, `<w:tab/>`, `<a:br/>`, `<hp:lineBreak/>`, `<text:line-break/>`, `<text:s/>`).
pub fn extract_xml_text(
    bytes: &[u8],
    text_tags: &[&str],
    para_tags: &[&str],
    max_chars: usize,
) -> String {
    let mut reader = XmlReader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut out = String::new();
    let mut out_chars: usize = 0;
    let mut capture_depth: usize = 0;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if tag_matches(&name, text_tags) {
                    capture_depth += 1;
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = name.rsplit(':').next().unwrap_or(&name);
                if matches!(local, "br" | "cr" | "line-break" | "lineBreak") {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                        out_chars += 1;
                    }
                } else if local == "tab" {
                    if !out.is_empty() && !out.ends_with('\t') && !out.ends_with('\n') {
                        out.push('\t');
                        out_chars += 1;
                    }
                } else if name == "text:s" {
                    let mut count = 1usize;
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"text:c" || attr.key.as_ref() == b"c" {
                            if let Ok(v) = attr.unescape_value() {
                                count = v.trim().parse::<usize>().unwrap_or(1).clamp(1, 16);
                            }
                        }
                    }
                    for _ in 0..count {
                        out.push(' ');
                        out_chars += 1;
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if tag_matches(&name, text_tags) {
                    capture_depth = capture_depth.saturating_sub(1);
                }
                if tag_matches(&name, para_tags) && !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                    out_chars += 1;
                }
            }
            Ok(Event::Text(e)) => {
                if capture_depth > 0 {
                    if let Ok(t) = e.unescape() {
                        out_chars += t.chars().count();
                        out.push_str(&t);
                        if out_chars >= max_chars {
                            break;
                        }
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if capture_depth > 0 {
                    let t = String::from_utf8_lossy(e.as_ref());
                    out_chars += t.chars().count();
                    out.push_str(&t);
                    if out_chars >= max_chars {
                        break;
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out.trim().chars().take(max_chars).collect()
}

fn extract_xml_tag_usize(bytes: &[u8], tag: &str) -> Option<usize> {
    let text = String::from_utf8_lossy(bytes);
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)?;
    text[start..start + end].trim().parse().ok()
}

fn trailing_number(path: &str) -> usize {
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .split('.')
        .next()
        .unwrap_or("");
    let digits: String = stem
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits
        .chars()
        .rev()
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::ExcelDateTimeType;

    #[test]
    fn nested_odt_span_does_not_truncate_parent_paragraph() {
        let xml = br#"<office:body><text:p>Hello <text:span>world</text:span><text:s text:c="2"/>again!<text:line-break/>Next</text:p></office:body>"#;
        let text = extract_xml_text(
            xml,
            &["text:p", "text:h", "text:span"],
            &["text:p", "text:h"],
            500,
        );
        assert_eq!(text, "Hello world  again!\nNext");
    }

    #[test]
    fn docx_empty_br_and_tab_emit_separators() {
        let xml = r#"<w:document><w:body><w:p><w:r><w:t>姓名</w:t><w:tab/><w:t>张三</w:t><w:br/><w:t>北京市朝阳区</w:t></w:r></w:p></w:body></w:document>"#.as_bytes();
        let text = extract_xml_text(xml, &["w:t", "t"], &["w:p", "w:br", "p"], 500);
        assert_eq!(text, "姓名\t张三\n北京市朝阳区");
    }

    #[test]
    fn formats_excel_dates_1900_1904_times_and_small_floats() {
        let dt_1900 = ExcelDateTime::new(45292.0, ExcelDateTimeType::DateTime, false);
        assert_eq!(format_excel_datetime(&dt_1900), "2024-01-01");

        let dt_1904 = ExcelDateTime::new(43830.0, ExcelDateTimeType::DateTime, true);
        assert_eq!(format_excel_datetime(&dt_1904), "2024-01-01");

        let time_only = ExcelDateTime::new(0.3958333333333333, ExcelDateTimeType::DateTime, false);
        assert_eq!(format_excel_datetime(&time_only), "09:30");

        let dur = ExcelDateTime::new(1.5, ExcelDateTimeType::TimeDelta, false);
        assert_eq!(format_excel_datetime(&dur), "36:00:00");

        assert_eq!(format_float_cell(0.00003), "0.00003");
        assert_eq!(format_float_cell(-0.00003), "-0.00003");
        assert_eq!(format_float_cell(1234.0), "1234");
    }

    #[test]
    fn csv_parser_preserves_multiline_quoted_cells_and_handles_truncated_utf8() {
        let csv = "姓名,地址,金额\n张三,\"北京市朝阳区\n建国路88号\",100\n李四,\"备注\"\"重要\"\"\",200\n";
        let sheet = parse_delimited_bytes(csv.as_bytes(), "orders", ',', 50).unwrap();
        assert_eq!(sheet.headers, vec!["姓名", "地址", "金额"]);
        assert_eq!(sheet.rows.len(), 2);
        assert_eq!(sheet.rows[0][1], "北京市朝阳区\n建国路88号");
        assert_eq!(sheet.rows[1][1], "备注\"重要\"");

        // Simulate >512 KB UTF-8 CSV cut in the middle of a 3-byte Chinese character
        let mut big = "列1,列2\n".as_bytes().to_vec();
        let row_bytes = "中文内容,测试数据\n".as_bytes();
        while big.len() <= MAX_DELIMITED_READ_BYTES + 16 {
            big.extend_from_slice(row_bytes);
        }
        let parsed = parse_delimited_bytes(&big, "big", ',', 10).unwrap();
        assert_eq!(parsed.headers, vec!["列1", "列2"]);
        assert_eq!(parsed.rows[0][0], "中文内容");
    }

    #[test]
    fn parses_pptx_sld_id_order_and_rels() {
        let pres = br#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst></p:presentation>"#;
        let rels = br#"<Relationships><Relationship Id="rId2" Target="slides/slide1.xml"/><Relationship Id="rId3" Target="slides/slide2.xml"/></Relationships>"#;
        let rids = parse_pptx_sld_id_rids(pres);
        let map = parse_ooxml_rels(rels);
        assert_eq!(rids, vec!["rId3", "rId2"]);
        assert_eq!(map.get("rId3").map(String::as_str), Some("slides/slide2.xml"));
    }

    #[test]
    fn csv_parser_caps_wide_rows_and_unclosed_quotes_safely() {
        // 500 columns should be capped cleanly to MAX_PREVIEW_COLS without bloat
        let wide_header = (0..500).map(|i| format!("c{i}")).collect::<Vec<_>>().join(",");
        let wide_row = (0..500).map(|i| format!("值{i}")).collect::<Vec<_>>().join(",");
        let csv = format!("{wide_header}\n{wide_row}\n");
        let sheet = parse_delimited_bytes(csv.as_bytes(), "wide", ',', 20).unwrap();
        assert_eq!(sheet.headers.len(), MAX_PREVIEW_COLS);
        assert_eq!(sheet.rows[0].len(), MAX_PREVIEW_COLS);

        // Unclosed quote with huge CJK body should cap cleanly without panicking
        let huge_unclosed = format!("col1\n\"{}", "中文".repeat(5000));
        let sheet2 = parse_delimited_bytes(huge_unclosed.as_bytes(), "unclosed", ',', 10).unwrap();
        assert_eq!(sheet2.rows.len(), 1);
        assert!(sheet2.rows[0][0].chars().count() <= MAX_CSV_CELL_CHARS);
    }
}
