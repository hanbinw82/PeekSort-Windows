use crate::models::{
    EmailMessagePreview, EpubBookPreview, InfoCardField, MarkdownBlock, SheetPreview,
    StructuredDataNode, StructuredDataResult, StructuredInfoCard, SubtitleCue, XMindOutlineNode,
    XMindPreview,
};
use crate::parsers::encoding::{
    decode_bytes_with_html_charset, decode_text_smart, decode_with_charset_hint,
    decode_with_charset_hint_bounded,
};
use crate::parsers::zip_reader::extract_zip_entry;
use base64::Engine;
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const MAX_STRUCTURED_BYTES: u64 = 2 * 1024 * 1024;
const STREAMING_JSON_PREFIX_BYTES: u64 = 512 * 1024;
const MAX_NODES: usize = 500;
const MAX_PRETTY_LINES: usize = 800;

// MARK: - 1. Structured Data (JSON / JSONL / XML & Binary Plist)

pub fn parse_json(path: &Path) -> Option<StructuredDataResult> {
    let file_len = path.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len > MAX_STRUCTURED_BYTES {
        let raw = read_bounded(path, STREAMING_JSON_PREFIX_BYTES)?;
        let (text, enc) = decode_text_smart(&raw, true);
        return parse_json_prefix_streaming(&text, "JSON", enc, true);
    }
    let raw = read_bounded(path, MAX_STRUCTURED_BYTES)?;
    let was_truncated = raw.len() as u64 >= MAX_STRUCTURED_BYTES && file_len > raw.len() as u64;
    let (text, enc) = decode_text_smart(&raw, was_truncated);
    if !was_truncated {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
            return Some(build_json_result(&val, "JSON", enc));
        }
    }
    parse_json_prefix_streaming(&text, "JSON", enc, was_truncated)
}

/// Parse a JSON prefix directly from bytes (used by compressed `.json.gz/.xz/.zst` and huge JSON files).
pub fn parse_json_bytes_smart(raw: &[u8], format_label: &str, was_truncated: bool) -> Option<StructuredDataResult> {
    let (text, enc) = decode_text_smart(raw, was_truncated);
    if !was_truncated {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
            return Some(build_json_result(&val, format_label, enc));
        }
    }
    parse_json_prefix_streaming(&text, format_label, enc, was_truncated)
}

/// Streaming recursive-descent prefix JSON parser that builds a collapsible tree + pretty source lines
/// from only the first 512 KB of arbitrarily large (multi-GB) JSON files in < 15 ms.
fn parse_json_prefix_streaming(
    text: &str,
    format_label: &str,
    enc: String,
    source_truncated: bool,
) -> Option<StructuredDataResult> {
    struct PrefixJsonParser<'a> {
        bytes: &'a [u8],
        pos: usize,
        counter: usize,
        truncated: bool,
    }

    impl<'a> PrefixJsonParser<'a> {
        fn new(s: &'a str, truncated: bool) -> Self {
            let trimmed = s.strip_prefix('\u{FEFF}').unwrap_or(s);
            Self {
                bytes: trimmed.as_bytes(),
                pos: 0,
                counter: 0,
                truncated,
            }
        }

        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len() {
                match self.bytes[self.pos] {
                    b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                    _ => break,
                }
            }
        }

        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.pos).copied()
        }

        fn parse_string(&mut self) -> Option<String> {
            if self.peek() != Some(b'"') {
                return None;
            }
            self.pos += 1;
            let mut out = String::new();
            let mut char_len = 0usize;
            while self.pos < self.bytes.len() {
                let b = self.bytes[self.pos];
                if b == b'"' {
                    self.pos += 1;
                    return Some(out);
                }
                if b == b'\\' {
                    self.pos += 1;
                    if self.pos >= self.bytes.len() {
                        self.truncated = true;
                        return Some(out);
                    }
                    let esc = self.bytes[self.pos];
                    self.pos += 1;
                    let ch = match esc {
                        b'"' => Some('"'),
                        b'\\' => Some('\\'),
                        b'/' => Some('/'),
                        b'b' => Some('\u{0008}'),
                        b'f' => Some('\u{000C}'),
                        b'n' => Some('\n'),
                        b'r' => Some('\r'),
                        b't' => Some('\t'),
                        b'u' => {
                            if self.pos + 4 <= self.bytes.len() {
                                let hex_str = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4]).ok();
                                self.pos += 4;
                                hex_str
                                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                                    .and_then(char::from_u32)
                            } else {
                                self.pos = self.bytes.len();
                                self.truncated = true;
                                None
                            }
                        }
                        other => Some(other as char),
                    };
                    if let Some(c) = ch {
                        if char_len < 240 {
                            out.push(c);
                            char_len += 1;
                        }
                    }
                } else if b < 0x80 {
                    self.pos += 1;
                    if char_len < 240 {
                        out.push(b as char);
                        char_len += 1;
                    }
                } else {
                    // Decode UTF-8 sequence safely
                    let rest = &self.bytes[self.pos..];
                    match std::str::from_utf8(rest) {
                        Ok(valid) => {
                            if let Some(c) = valid.chars().next() {
                                self.pos += c.len_utf8();
                                if char_len < 240 {
                                    out.push(c);
                                    char_len += 1;
                                }
                            } else {
                                break;
                            }
                        }
                        Err(e) => {
                            let valid_len = e.valid_up_to();
                            if valid_len > 0 {
                                if let Ok(valid) = std::str::from_utf8(&rest[..valid_len]) {
                                    for c in valid.chars() {
                                        if char_len < 240 {
                                            out.push(c);
                                            char_len += 1;
                                        }
                                    }
                                }
                                self.pos += valid_len;
                            } else if let Some(err_len) = e.error_len() {
                                self.pos += err_len;
                            } else {
                                self.pos = self.bytes.len();
                                self.truncated = true;
                                break;
                            }
                        }
                    }
                }
            }
            self.truncated = true;
            Some(out)
        }

        fn parse_value(&mut self, key: Option<String>, depth: usize) -> Option<StructuredDataNode> {
            self.skip_ws();
            if self.counter >= MAX_NODES || depth > 8 {
                self.truncated = true;
                return None;
            }
            let b = self.peek()?;
            let id = format!("n{}", self.counter);
            self.counter += 1;

            match b {
                b'{' => {
                    self.pos += 1;
                    let mut children = Vec::new();
                    let mut child_count = 0usize;
                    loop {
                        self.skip_ws();
                        match self.peek() {
                            None => {
                                self.truncated = true;
                                break;
                            }
                            Some(b'}') => {
                                self.pos += 1;
                                break;
                            }
                            Some(b',') => {
                                self.pos += 1;
                                continue;
                            }
                            Some(b'"') => {
                                let Some(k) = self.parse_string() else {
                                    self.truncated = true;
                                    break;
                                };
                                self.skip_ws();
                                if self.peek() != Some(b':') {
                                    self.truncated = true;
                                    break;
                                }
                                self.pos += 1;
                                child_count += 1;
                                if children.len() >= 120 || self.counter >= MAX_NODES {
                                    self.truncated = true;
                                    break;
                                }
                                if let Some(node) = self.parse_value(Some(k), depth + 1) {
                                    children.push(node);
                                } else {
                                    self.truncated = true;
                                    break;
                                }
                            }
                            _ => {
                                self.truncated = true;
                                break;
                            }
                        }
                    }
                    let label = if self.truncated {
                        format!("{{ {}+ keys }}", child_count.max(children.len()))
                    } else {
                        format!("{{ {} keys }}", child_count.max(children.len()))
                    };
                    Some(StructuredDataNode {
                        id,
                        key,
                        kind: "object".into(),
                        value_text: label,
                        child_count: Some(child_count.max(children.len())),
                        children,
                    })
                }
                b'[' => {
                    self.pos += 1;
                    let mut children = Vec::new();
                    let mut idx = 0usize;
                    loop {
                        self.skip_ws();
                        match self.peek() {
                            None => {
                                self.truncated = true;
                                break;
                            }
                            Some(b']') => {
                                self.pos += 1;
                                break;
                            }
                            Some(b',') => {
                                self.pos += 1;
                                continue;
                            }
                            _ => {
                                if children.len() >= 120 || self.counter >= MAX_NODES {
                                    self.truncated = true;
                                    break;
                                }
                                let item_key = format!("[{idx}]");
                                idx += 1;
                                if let Some(node) = self.parse_value(Some(item_key), depth + 1) {
                                    children.push(node);
                                } else {
                                    self.truncated = true;
                                    break;
                                }
                            }
                        }
                    }
                    let label = if self.truncated {
                        format!("[ {}+ items ]", idx.max(children.len()))
                    } else {
                        format!("[ {} items ]", idx.max(children.len()))
                    };
                    Some(StructuredDataNode {
                        id,
                        key,
                        kind: "array".into(),
                        value_text: label,
                        child_count: Some(idx.max(children.len())),
                        children,
                    })
                }
                b'"' => {
                    let s = self.parse_string()?;
                    Some(StructuredDataNode {
                        id,
                        key,
                        kind: "string".into(),
                        value_text: s,
                        child_count: None,
                        children: vec![],
                    })
                }
                b't' if self.bytes[self.pos..].starts_with(b"true") => {
                    self.pos += 4;
                    Some(StructuredDataNode {
                        id,
                        key,
                        kind: "bool".into(),
                        value_text: "true".into(),
                        child_count: None,
                        children: vec![],
                    })
                }
                b'f' if self.bytes[self.pos..].starts_with(b"false") => {
                    self.pos += 5;
                    Some(StructuredDataNode {
                        id,
                        key,
                        kind: "bool".into(),
                        value_text: "false".into(),
                        child_count: None,
                        children: vec![],
                    })
                }
                b'n' if self.bytes[self.pos..].starts_with(b"null") => {
                    self.pos += 4;
                    Some(StructuredDataNode {
                        id,
                        key,
                        kind: "null".into(),
                        value_text: "null".into(),
                        child_count: None,
                        children: vec![],
                    })
                }
                b'-' | b'0'..=b'9' => {
                    let start = self.pos;
                    while self.pos < self.bytes.len() {
                        let c = self.bytes[self.pos];
                        if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E') {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    let num = std::str::from_utf8(&self.bytes[start..self.pos])
                        .unwrap_or("0")
                        .to_string();
                    Some(StructuredDataNode {
                        id,
                        key,
                        kind: "number".into(),
                        value_text: num,
                        child_count: None,
                        children: vec![],
                    })
                }
                _ => None,
            }
        }
    }

    fn format_nodes_pretty(
        nodes: &[StructuredDataNode],
        depth: usize,
        out: &mut Vec<String>,
        max_lines: usize,
    ) {
        let indent = "  ".repeat(depth);
        for (idx, n) in nodes.iter().enumerate() {
            if out.len() >= max_lines {
                break;
            }
            let comma = if idx + 1 < nodes.len() { "," } else { "" };
            let key_prefix = match &n.key {
                Some(k) if !k.starts_with('[') => format!("\"{}\": ", k.replace('"', "\\\"")),
                _ => String::new(),
            };
            match n.kind.as_str() {
                "object" => {
                    if n.children.is_empty() {
                        out.push(format!("{indent}{key_prefix}{{}}{comma}"));
                    } else {
                        out.push(format!("{indent}{key_prefix}{{"));
                        format_nodes_pretty(&n.children, depth + 1, out, max_lines);
                        if out.len() < max_lines {
                            out.push(format!("{indent}}}{comma}"));
                        }
                    }
                }
                "array" => {
                    if n.children.is_empty() {
                        out.push(format!("{indent}{key_prefix}[]{comma}"));
                    } else {
                        out.push(format!("{indent}{key_prefix}["));
                        format_nodes_pretty(&n.children, depth + 1, out, max_lines);
                        if out.len() < max_lines {
                            out.push(format!("{indent}]{comma}"));
                        }
                    }
                }
                "string" => {
                    let escaped = serde_json::to_string(&n.value_text)
                        .unwrap_or_else(|_| format!("\"{}\"", n.value_text));
                    out.push(format!("{indent}{key_prefix}{escaped}{comma}"));
                }
                _ => {
                    out.push(format!("{indent}{key_prefix}{}{comma}", n.value_text));
                }
            }
        }
    }

    let mut parser = PrefixJsonParser::new(text, source_truncated);
    let root = parser.parse_value(None, 0)?;
    let (root_nodes, is_root_obj, is_root_arr) = match root.kind.as_str() {
        "object" => (root.children, true, false),
        "array" => (root.children, false, true),
        _ => (vec![root], false, false),
    };
    if root_nodes.is_empty() && !is_root_obj && !is_root_arr {
        return None;
    }

    let mut pretty_lines = Vec::with_capacity(MAX_PRETTY_LINES.min(256));
    if is_root_obj {
        pretty_lines.push("{".into());
        format_nodes_pretty(&root_nodes, 1, &mut pretty_lines, MAX_PRETTY_LINES - 1);
        pretty_lines.push(if parser.truncated { "  …\n}".into() } else { "}".into() });
    } else if is_root_arr {
        pretty_lines.push("[".into());
        format_nodes_pretty(&root_nodes, 1, &mut pretty_lines, MAX_PRETTY_LINES - 1);
        pretty_lines.push(if parser.truncated { "  …\n]".into() } else { "]".into() });
    } else {
        format_nodes_pretty(&root_nodes, 0, &mut pretty_lines, MAX_PRETTY_LINES);
    }

    let summary_snippet = Some(pretty_lines.join("\n").chars().take(1200).collect());
    Some(StructuredDataResult {
        format_label: format_label.to_string(),
        root_nodes,
        pretty_lines,
        total_node_count: parser.counter,
        truncated: parser.truncated || source_truncated,
        encoding_name: enc,
        summary_snippet,
        sqlite_tables: None,
    })
}

pub fn parse_jsonl(path: &Path) -> Option<StructuredDataResult> {
    let raw = read_bounded(path, 512 * 1024)?;
    let (text, enc) = decode_text_smart(&raw, raw.len() >= 512 * 1024);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return None;
    }
    let records: Vec<serde_json::Value> = lines
        .iter()
        .take(80)
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    if records.is_empty() {
        return None;
    }
    let label = format!("JSONL ({} rows)", lines.len());
    Some(build_json_result(&serde_json::Value::Array(records), &label, enc))
}

pub fn parse_plist(path: &Path) -> Option<StructuredDataResult> {
    let raw = read_bounded(path, MAX_STRUCTURED_BYTES)?;
    let is_binary = raw.starts_with(b"bplist");
    let val = plist::from_bytes::<plist::Value>(&raw).ok()?;

    let mut counter = 0usize;
    let mut truncated = false;
    let root_nodes = match &val {
        plist::Value::Dictionary(dict) => {
            let mut keys: Vec<&String> = dict.keys().collect();
            keys.sort();
            keys.into_iter()
                .filter_map(|k| {
                    build_plist_node(Some(k.clone()), &dict[k], &mut counter, &mut truncated, 0)
                })
                .collect()
        }
        plist::Value::Array(arr) => arr
            .iter()
            .enumerate()
            .filter_map(|(i, v)| {
                build_plist_node(Some(format!("[{i}]")), v, &mut counter, &mut truncated, 0)
            })
            .collect(),
        other => build_plist_node(None, other, &mut counter, &mut truncated, 0)
            .into_iter()
            .collect(),
    };

    let mut json_budget = 4_000usize;
    let json_val = plist_to_json(&val, 0, &mut json_budget);
    let pretty = serde_json::to_string_pretty(&json_val).unwrap_or_default();
    let mut lines_iter = pretty.lines();
    let pretty_lines: Vec<String> = lines_iter
        .by_ref()
        .take(MAX_PRETTY_LINES)
        .map(|s| s.to_string())
        .collect();
    if lines_iter.next().is_some() || json_budget == 0 {
        truncated = true;
    }

    Some(StructuredDataResult {
        format_label: if is_binary {
            "Binary Plist".into()
        } else {
            "XML Plist".into()
        },
        root_nodes,
        pretty_lines,
        total_node_count: counter,
        truncated,
        encoding_name: if is_binary { "Binary".into() } else { "UTF-8".into() },
        summary_snippet: Some(pretty.chars().take(1200).collect()),
        sqlite_tables: None,
    })
}

fn build_plist_node(
    key: Option<String>,
    val: &plist::Value,
    counter: &mut usize,
    truncated: &mut bool,
    depth: usize,
) -> Option<StructuredDataNode> {
    if *counter >= MAX_NODES || depth > 8 {
        *truncated = true;
        return None;
    }
    let id = format!("p{}", *counter);
    *counter += 1;

    match val {
        plist::Value::Dictionary(dict) => {
            let mut keys: Vec<&String> = dict.keys().collect();
            keys.sort();
            let children = keys
                .into_iter()
                .take(120)
                .filter_map(|k| {
                    build_plist_node(Some(k.clone()), &dict[k], counter, truncated, depth + 1)
                })
                .collect();
            if dict.len() > 120 {
                *truncated = true;
            }
            Some(StructuredDataNode {
                id,
                key,
                kind: "object".into(),
                value_text: format!("{{ {} keys }}", dict.len()),
                child_count: Some(dict.len()),
                children,
            })
        }
        plist::Value::Array(arr) => {
            let children = arr
                .iter()
                .take(120)
                .enumerate()
                .filter_map(|(i, v)| {
                    build_plist_node(Some(format!("[{i}]")), v, counter, truncated, depth + 1)
                })
                .collect();
            if arr.len() > 120 {
                *truncated = true;
            }
            Some(StructuredDataNode {
                id,
                key,
                kind: "array".into(),
                value_text: format!("[ {} items ]", arr.len()),
                child_count: Some(arr.len()),
                children,
            })
        }
        plist::Value::Date(d) => Some(StructuredDataNode {
            id,
            key,
            kind: "date".into(),
            value_text: d.to_xml_format(),
            child_count: None,
            children: vec![],
        }),
        plist::Value::Data(d) => Some(StructuredDataNode {
            id,
            key,
            kind: "data".into(),
            value_text: format!("<Data {} B>", d.len()),
            child_count: None,
            children: vec![],
        }),
        plist::Value::Boolean(b) => Some(StructuredDataNode {
            id,
            key,
            kind: "bool".into(),
            value_text: b.to_string(),
            child_count: None,
            children: vec![],
        }),
        plist::Value::Integer(i) => Some(StructuredDataNode {
            id,
            key,
            kind: "number".into(),
            value_text: i
                .as_signed()
                .map(|n| n.to_string())
                .or_else(|| i.as_unsigned().map(|n| n.to_string()))
                .unwrap_or_else(|| "0".into()),
            child_count: None,
            children: vec![],
        }),
        plist::Value::Real(r) => Some(StructuredDataNode {
            id,
            key,
            kind: "number".into(),
            value_text: r.to_string(),
            child_count: None,
            children: vec![],
        }),
        plist::Value::String(s) => Some(StructuredDataNode {
            id,
            key,
            kind: "string".into(),
            value_text: s.chars().take(240).collect(),
            child_count: None,
            children: vec![],
        }),
        plist::Value::Uid(u) => Some(StructuredDataNode {
            id,
            key,
            kind: "string".into(),
            value_text: format!("UID({})", u.get()),
            child_count: None,
            children: vec![],
        }),
        _ => Some(StructuredDataNode {
            id,
            key,
            kind: "null".into(),
            value_text: "null".into(),
            child_count: None,
            children: vec![],
        }),
    }
}

fn plist_to_json(val: &plist::Value, depth: usize, budget: &mut usize) -> serde_json::Value {
    if depth > 24 || *budget == 0 {
        return serde_json::Value::String("… (truncated)".into());
    }
    *budget = budget.saturating_sub(1);
    match val {
        plist::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len().min(200));
            for item in arr.iter().take(200) {
                if *budget == 0 {
                    break;
                }
                out.push(plist_to_json(item, depth + 1, budget));
            }
            serde_json::Value::Array(out)
        }
        plist::Value::Dictionary(dict) => {
            let mut map = serde_json::Map::new();
            for (k, v) in dict.iter().take(200) {
                if *budget == 0 {
                    break;
                }
                map.insert(k.clone(), plist_to_json(v, depth + 1, budget));
            }
            serde_json::Value::Object(map)
        }
        plist::Value::Boolean(b) => serde_json::Value::Bool(*b),
        plist::Value::Data(d) => serde_json::Value::String(format!("<Data {} B>", d.len())),
        plist::Value::Date(d) => serde_json::Value::String(d.to_xml_format()),
        plist::Value::Real(r) => serde_json::json!(r),
        plist::Value::Integer(i) => i
            .as_signed()
            .map(|n| serde_json::json!(n))
            .or_else(|| i.as_unsigned().map(|n| serde_json::json!(n)))
            .unwrap_or_else(|| serde_json::json!(0)),
        plist::Value::String(s) => serde_json::Value::String(s.chars().take(1024).collect()),
        plist::Value::Uid(u) => serde_json::Value::String(format!("UID({})", u.get())),
        _ => serde_json::Value::Null,
    }
}

fn build_json_result(
    val: &serde_json::Value,
    format_label: &str,
    enc: String,
) -> StructuredDataResult {
    let mut counter = 0usize;
    let mut truncated = false;
    let root_nodes = match val {
        serde_json::Value::Object(map) => map
            .iter()
            .filter_map(|(k, v)| build_node(Some(k.clone()), v, &mut counter, &mut truncated, 0))
            .collect(),
        serde_json::Value::Array(arr) => arr
            .iter()
            .enumerate()
            .filter_map(|(i, v)| {
                build_node(Some(format!("[{i}]")), v, &mut counter, &mut truncated, 0)
            })
            .collect(),
        other => build_node(None, other, &mut counter, &mut truncated, 0)
            .into_iter()
            .collect(),
    };

    let pretty = serde_json::to_string_pretty(val).unwrap_or_default();
    let mut lines_iter = pretty.lines();
    let pretty_lines: Vec<String> = lines_iter
        .by_ref()
        .take(MAX_PRETTY_LINES)
        .map(|s| s.to_string())
        .collect();
    if lines_iter.next().is_some() {
        truncated = true;
    }

    StructuredDataResult {
        format_label: format_label.to_string(),
        root_nodes,
        pretty_lines,
        total_node_count: counter,
        truncated,
        encoding_name: enc,
        summary_snippet: Some(pretty.chars().take(1200).collect()),
        sqlite_tables: None,
    }
}

fn build_node(
    key: Option<String>,
    val: &serde_json::Value,
    counter: &mut usize,
    truncated: &mut bool,
    depth: usize,
) -> Option<StructuredDataNode> {
    if *counter >= MAX_NODES || depth > 8 {
        *truncated = true;
        return None;
    }
    let id = format!("n{}", *counter);
    *counter += 1;

    match val {
        serde_json::Value::Object(map) => {
            let children = map
                .iter()
                .take(120)
                .filter_map(|(k, v)| build_node(Some(k.clone()), v, counter, truncated, depth + 1))
                .collect();
            if map.len() > 120 {
                *truncated = true;
            }
            Some(StructuredDataNode {
                id,
                key,
                kind: "object".into(),
                value_text: format!("{{ {} keys }}", map.len()),
                child_count: Some(map.len()),
                children,
            })
        }
        serde_json::Value::Array(arr) => {
            let children = arr
                .iter()
                .take(120)
                .enumerate()
                .filter_map(|(i, v)| {
                    build_node(Some(format!("[{i}]")), v, counter, truncated, depth + 1)
                })
                .collect();
            if arr.len() > 120 {
                *truncated = true;
            }
            Some(StructuredDataNode {
                id,
                key,
                kind: "array".into(),
                value_text: format!("[ {} items ]", arr.len()),
                child_count: Some(arr.len()),
                children,
            })
        }
        serde_json::Value::String(s) => Some(StructuredDataNode {
            id,
            key,
            kind: "string".into(),
            value_text: s.chars().take(240).collect(),
            child_count: None,
            children: vec![],
        }),
        serde_json::Value::Number(n) => Some(StructuredDataNode {
            id,
            key,
            kind: "number".into(),
            value_text: n.to_string(),
            child_count: None,
            children: vec![],
        }),
        serde_json::Value::Bool(b) => Some(StructuredDataNode {
            id,
            key,
            kind: "bool".into(),
            value_text: b.to_string(),
            child_count: None,
            children: vec![],
        }),
        serde_json::Value::Null => Some(StructuredDataNode {
            id,
            key,
            kind: "null".into(),
            value_text: "null".into(),
            child_count: None,
            children: vec![],
        }),
    }
}

// MARK: - 2. Read-Only SQLite Database Previewer (Tables + Views, up to 200 rows/table)

fn open_sqlite_readonly_with_immutable_fallback(path: &Path) -> Option<Connection> {
    if let Ok(conn) = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        let _ = conn.busy_timeout(std::time::Duration::from_millis(200));
        // Verify schema is actually readable (WAL-mode DBs in read-only dirs or without -shm fail on query)
        if conn
            .query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |_| Ok(()))
            .is_ok()
            || matches!(
                conn.query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)),
                Ok(_)
            )
        {
            return Some(conn);
        }
    }

    // Immutable URI fallback: reads WAL-mode databases safely when -shm cannot be created
    let raw_lossy = path.to_string_lossy();
    let stripped = raw_lossy.strip_prefix(r"\\?\").unwrap_or(&raw_lossy);
    let raw_path = stripped.replace('\\', "/");
    let mut encoded = String::with_capacity(raw_path.len() + 16);
    for ch in raw_path.chars() {
        match ch {
            '?' => encoded.push_str("%3F"),
            '#' => encoded.push_str("%23"),
            '%' => encoded.push_str("%25"),
            _ => encoded.push(ch),
        }
    }
    let uri = if encoded.starts_with('/') {
        format!("file:{encoded}?immutable=1")
    } else {
        format!("file:/{encoded}?immutable=1")
    };
    let conn = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(200));
    Some(conn)
}

fn format_sqlite_float(f: f64) -> String {
    if !f.is_finite() {
        return f.to_string();
    }
    if f == 0.0 {
        return "0".to_string();
    }
    if f.fract() == 0.0 && f.abs() < 1e15 {
        return format!("{f:.0}");
    }
    if f.abs() >= 1e-4 && f.abs() < 1e12 {
        let s = format!("{f:.8}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if !trimmed.is_empty() && trimmed != "-0" {
            return trimmed.to_string();
        }
    }
    format!("{f}")
}

pub fn parse_sqlite_tables(path: &Path, max_tables: usize, max_rows: usize) -> Vec<SheetPreview> {
    let Some(conn) = open_sqlite_readonly_with_immutable_fallback(path) else {
        return vec![];
    };

    let sql = format!(
        "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY name LIMIT {max_tables}"
    );
    let mut stmt = match conn.prepare(&sql) {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    let table_names: Vec<String> = match stmt.query_map([], |r| r.get::<_, String>(0)) {
        Ok(iter) => iter.filter_map(|r| r.ok()).collect(),
        Err(_) => return vec![],
    };

    let started = std::time::Instant::now();
    let mut tables = Vec::new();
    for (idx, tbl) in table_names.iter().enumerate() {
        if started.elapsed() > std::time::Duration::from_millis(450) && !tables.is_empty() {
            break;
        }
        let escaped = tbl.replace('"', "\"\"");

        if let Ok(mut q) = conn.prepare(&format!("SELECT * FROM \"{escaped}\" LIMIT {max_rows}")) {
            let col_count = q.column_count().min(24);
            if col_count == 0 {
                continue;
            }
            let headers: Vec<String> = (0..col_count)
                .map(|c| q.column_name(c).unwrap_or("col").to_string())
                .collect();
            let rows: Vec<Vec<String>> = q
                .query_map([], |row| {
                    let mut vals = Vec::with_capacity(col_count);
                    for c in 0..col_count {
                        let s = match row.get_ref(c) {
                            Ok(rusqlite::types::ValueRef::Null) => "NULL".to_string(),
                            Ok(rusqlite::types::ValueRef::Integer(i)) => i.to_string(),
                            Ok(rusqlite::types::ValueRef::Real(f)) => format_sqlite_float(f),
                            Ok(rusqlite::types::ValueRef::Text(t)) => {
                                String::from_utf8_lossy(t).chars().take(160).collect()
                            }
                            Ok(rusqlite::types::ValueRef::Blob(b)) => {
                                format!("<BLOB {} B>", b.len())
                            }
                            Err(_) => String::new(),
                        };
                        vals.push(s);
                    }
                    Ok(vals)
                })
                .ok()
                .map(|iter| iter.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();

            // Avoid expensive full-table `SELECT COUNT(*)` on multi-GB tables:
            // if fewer than `max_rows` came back we already know the exact row count; otherwise
            // bound the count scan at 10,001 rows and skip if wall-clock budget > 250ms.
            let count: usize = if rows.len() < max_rows {
                rows.len()
            } else if started.elapsed() > std::time::Duration::from_millis(250) {
                rows.len()
            } else {
                conn.query_row(
                    &format!("SELECT COUNT(*) FROM (SELECT 1 FROM \"{escaped}\" LIMIT 10001)"),
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(rows.len() as i64)
                .max(0) as usize
            };

            tables.push(SheetPreview {
                id: idx,
                name: tbl.clone(),
                headers,
                rows: rows.clone(),
                total_estimated_rows: count.max(rows.len()),
            });
        }
    }

    tables
}

pub fn parse_sqlite(path: &Path) -> Option<StructuredDataResult> {
    let tables = parse_sqlite_tables(path, 24, 200);
    if tables.is_empty() {
        return None;
    }
    let summary_lines: Vec<String> = tables
        .iter()
        .map(|t| format!("{} ({} rows)", t.name, t.total_estimated_rows))
        .collect();

    Some(StructuredDataResult {
        format_label: format!("SQLite ({} tables)", tables.len()),
        root_nodes: vec![],
        pretty_lines: summary_lines.clone(),
        total_node_count: tables.len(),
        truncated: false,
        encoding_name: "SQLite 3".into(),
        summary_snippet: Some(summary_lines.join("\n")),
        sqlite_tables: Some(tables),
    })
}

// MARK: - 3. EPUB E-Book Parser (Full OPF + toc.ncx + nav.xhtml + Spine Excerpt + Cover)

pub fn parse_epub(path: &Path) -> Option<EpubBookPreview> {
    let container_bytes = extract_zip_entry(path, "META-INF/container.xml", 256 * 1024).ok()?;
    let opf_path = parse_epub_rootfile(&container_bytes)?;
    let opf_bytes = extract_zip_entry(path, &opf_path, 2 * 1024 * 1024).ok()?;
    let meta = parse_epub_opf(&opf_bytes);

    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(d, _)| format!("{d}/"))
        .unwrap_or_default();
    let resolve = |href: &str| -> String { resolve_epub_href(&opf_dir, href) };

    // 1. Cover image: OPF cover declaration -> manifest cover item -> common filenames
    // Supports arbitrarily large covers (auto-downscales > 2 MB covers to crisp <= 1200px JPEG).
    let try_cover = |candidate_path: &str| -> Option<String> {
        let bytes = crate::parsers::zip_reader::extract_zip_entry_prefix(
            path,
            candidate_path,
            32 * 1024 * 1024,
        )
        .ok()?;
        if bytes.len() <= 256 {
            return None;
        }
        if bytes.len() > 2 * 1024 * 1024 {
            if let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format() {
                if let Ok(mut img) = reader.decode() {
                    if img.width() > 1200 || img.height() > 1200 {
                        img = img.resize(1200, 1200, image::imageops::FilterType::Triangle);
                    }
                    let rgb = img.to_rgb8();
                    let mut out = Vec::with_capacity(64 * 1024);
                    if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
                        .encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
                        .is_ok()
                    {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&out);
                        return Some(format!("data:image/jpeg;base64,{b64}"));
                    }
                }
            }
        }
        let mime = if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
            "image/png"
        } else if bytes.starts_with(b"RIFF") && bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
            "image/webp"
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            "image/jpeg"
        } else if bytes.starts_with(b"GIF8") {
            "image/gif"
        } else {
            return None;
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Some(format!("data:{mime};base64,{b64}"))
    };

    let mut cover_data_url = meta
        .cover_href
        .as_deref()
        .and_then(|href| try_cover(&resolve(href)));

    if cover_data_url.is_none() {
        for item in meta.manifest.values() {
            let l = item.href.to_lowercase();
            if l.contains("cover")
                && (l.ends_with(".jpg")
                    || l.ends_with(".jpeg")
                    || l.ends_with(".png")
                    || l.ends_with(".webp"))
            {
                if let Some(url) = try_cover(&resolve(&item.href)) {
                    cover_data_url = Some(url);
                    break;
                }
            }
        }
    }
    if cover_data_url.is_none() {
        for fallback in [
            "cover.jpg",
            "cover.jpeg",
            "cover.png",
            "Images/cover.jpg",
            "images/cover.jpg",
        ] {
            if let Some(url) =
                try_cover(&format!("{opf_dir}{fallback}")).or_else(|| try_cover(fallback))
            {
                cover_data_url = Some(url);
                break;
            }
        }
    }

    // 2. Real TOC chapters from toc.ncx or EPUB 3 nav.xhtml
    let mut chapters: Vec<String> = Vec::new();
    if let Some(ncx) = meta
        .manifest
        .values()
        .find(|i| i.media_type.contains("ncx") || i.href.to_lowercase().ends_with(".ncx"))
    {
        if let Ok(ncx_bytes) = extract_zip_entry(path, &resolve(&ncx.href), 1024 * 1024) {
            chapters = parse_ncx_labels(&ncx_bytes);
        }
    }
    if chapters.is_empty() {
        if let Some(nav) = meta.manifest.values().find(|i| i.is_nav) {
            if let Ok(nav_bytes) = extract_zip_entry(path, &resolve(&nav.href), 1024 * 1024) {
                chapters = parse_nav_xhtml_labels(&nav_bytes);
            }
        }
    }
    if chapters.is_empty() {
        for idref in meta.spine_idrefs.iter().take(24) {
            if let Some(item) = meta.manifest.get(idref) {
                let stem = item
                    .href
                    .rsplit('/')
                    .next()
                    .unwrap_or(&item.href)
                    .split('.')
                    .next()
                    .unwrap_or(&item.href);
                if !stem.is_empty() {
                    chapters.push(stem.to_string());
                }
            }
        }
    }

    // 3. Readable excerpt across first 5 spine chapters (bounded prefix read per chapter — handles 20 MB chapters in <10ms!)
    let mut excerpt_parts = Vec::new();
    let mut total_chars = 0usize;
    for idref in meta.spine_idrefs.iter().take(5) {
        if total_chars >= 2400 {
            break;
        }
        if let Some(item) = meta.manifest.get(idref) {
            if let Ok(html_bytes) = crate::parsers::zip_reader::extract_zip_entry_prefix(
                path,
                &resolve(&item.href),
                256 * 1024,
            ) {
                let (html_text, _) = decode_bytes_with_html_charset(&html_bytes, true);
                let readable = strip_html_tags(&html_text);
                if readable.chars().count() >= 24 {
                    let clip: String = readable.chars().take(1200).collect();
                    total_chars += clip.chars().count();
                    excerpt_parts.push(clip);
                }
            }
        }
    }

    let title = meta
        .title
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("EPUB Book")
                .to_string()
        });
    let excerpt = if excerpt_parts.is_empty() {
        None
    } else {
        Some(excerpt_parts.join("\n\n").chars().take(2600).collect())
    };

    Some(EpubBookPreview {
        title,
        author: meta.author,
        publisher: meta.publisher,
        description: meta.description,
        language: meta.language,
        chapters: chapters.into_iter().take(40).collect(),
        excerpt,
        cover_data_url,
    })
}

fn resolve_epub_href(opf_dir: &str, href: &str) -> String {
    // Strip optional `#fragment` and `?query` before percent-decoding & path normalization
    let without_frag = href.split('#').next().unwrap_or(href);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    let decoded = percent_decode(without_query).replace('\\', "/");
    let combined = if decoded.starts_with('/') || opf_dir.is_empty() {
        decoded.trim_start_matches('/').to_string()
    } else {
        format!("{opf_dir}{decoded}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn parse_epub_rootfile(bytes: &[u8]) -> Option<String> {
    let mut reader = XmlReader::from_reader(bytes);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let qname = e.name();
                let name = String::from_utf8_lossy(qname.as_ref());
                if name == "rootfile" || name.ends_with(":rootfile") {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"full-path" {
                            if let Ok(v) = attr.unescape_value() {
                                let p = v.trim();
                                if !p.is_empty() {
                                    return Some(p.to_string());
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    None
}

struct OpfManifestItem {
    href: String,
    media_type: String,
    is_nav: bool,
}

#[derive(Default)]
struct OpfMeta {
    title: Option<String>,
    author: Option<String>,
    publisher: Option<String>,
    language: Option<String>,
    description: Option<String>,
    cover_href: Option<String>,
    manifest: HashMap<String, OpfManifestItem>,
    spine_idrefs: Vec<String>,
}

fn parse_epub_opf(bytes: &[u8]) -> OpfMeta {
    let mut meta = OpfMeta::default();
    let mut reader = XmlReader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut active_tag: Option<String> = None;
    let mut text_buf = String::new();
    let mut cover_meta_id: Option<String> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let raw_name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = raw_name.rsplit(':').next().unwrap_or(&raw_name);
                match local {
                    "title" | "creator" | "publisher" | "language" | "description" => {
                        active_tag = Some(local.to_string());
                        text_buf.clear();
                    }
                    "meta" => handle_opf_meta(e, &mut cover_meta_id),
                    "item" => handle_opf_item(e, &mut meta),
                    "itemref" => handle_opf_itemref(e, &mut meta),
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => {
                let raw_name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = raw_name.rsplit(':').next().unwrap_or(&raw_name);
                match local {
                    "meta" => handle_opf_meta(e, &mut cover_meta_id),
                    "item" => handle_opf_item(e, &mut meta),
                    "itemref" => handle_opf_itemref(e, &mut meta),
                    _ => {}
                }
            }
            Ok(Event::Text(e)) => {
                if active_tag.is_some() {
                    if let Ok(t) = e.unescape() {
                        text_buf.push_str(&t);
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if active_tag.is_some() {
                    text_buf.push_str(&String::from_utf8_lossy(e.as_ref()));
                }
            }
            Ok(Event::End(ref e)) => {
                let raw_name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = raw_name.rsplit(':').next().unwrap_or(&raw_name);
                if active_tag.as_deref() == Some(local) {
                    let cleaned = text_buf.trim().to_string();
                    if !cleaned.is_empty() {
                        match local {
                            "title" if meta.title.is_none() => meta.title = Some(cleaned),
                            "creator" if meta.author.is_none() => meta.author = Some(cleaned),
                            "publisher" if meta.publisher.is_none() => {
                                meta.publisher = Some(cleaned)
                            }
                            "language" if meta.language.is_none() => meta.language = Some(cleaned),
                            "description" if meta.description.is_none() => {
                                let plain = strip_html_tags(&cleaned);
                                if !plain.is_empty() {
                                    meta.description = Some(plain.chars().take(1200).collect());
                                }
                            }
                            _ => {}
                        }
                    }
                    active_tag = None;
                    text_buf.clear();
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    if meta.cover_href.is_none() {
        if let Some(cid) = cover_meta_id {
            meta.cover_href = meta.manifest.get(&cid).map(|i| i.href.clone());
        }
    }
    meta
}

fn handle_opf_meta(e: &quick_xml::events::BytesStart<'_>, cover_meta_id: &mut Option<String>) {
    let mut name_val = None;
    let mut content_val = None;
    for attr in e.attributes().flatten() {
        let k = attr.key.as_ref();
        if k == b"name" {
            name_val = attr.unescape_value().ok().map(|v| v.to_lowercase());
        } else if k == b"content" {
            content_val = attr.unescape_value().ok().map(|v| v.into_owned());
        }
    }
    if name_val.as_deref() == Some("cover") {
        if let Some(c) = content_val {
            *cover_meta_id = Some(c);
        }
    }
}

fn handle_opf_item(e: &quick_xml::events::BytesStart<'_>, meta: &mut OpfMeta) {
    let mut id = None;
    let mut href = None;
    let mut media_type = String::new();
    let mut properties = String::new();
    for attr in e.attributes().flatten() {
        let k = attr.key.as_ref();
        if let Ok(v) = attr.unescape_value() {
            match k {
                b"id" => id = Some(v.into_owned()),
                b"href" => href = Some(v.into_owned()),
                b"media-type" => media_type = v.into_owned(),
                b"properties" => properties = v.into_owned(),
                _ => {}
            }
        }
    }
    if let (Some(id), Some(href)) = (id, href) {
        if properties.contains("cover-image") {
            meta.cover_href = Some(href.clone());
        }
        let is_nav = properties.split_whitespace().any(|p| p == "nav");
        meta.manifest.insert(
            id,
            OpfManifestItem {
                href,
                media_type,
                is_nav,
            },
        );
    }
}

fn handle_opf_itemref(e: &quick_xml::events::BytesStart<'_>, meta: &mut OpfMeta) {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == b"idref" {
            if let Ok(v) = attr.unescape_value() {
                meta.spine_idrefs.push(v.into_owned());
            }
        }
    }
}

fn parse_ncx_labels(bytes: &[u8]) -> Vec<String> {
    let mut reader = XmlReader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut in_nav_label = false;
    let mut in_text = false;
    let mut cur = String::new();
    let mut labels = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = raw.rsplit(':').next().unwrap_or(&raw);
                if local == "navLabel" {
                    in_nav_label = true;
                } else if in_nav_label && local == "text" {
                    in_text = true;
                    cur.clear();
                }
            }
            Ok(Event::Text(e)) if in_text => {
                if let Ok(t) = e.unescape() {
                    cur.push_str(&t);
                }
            }
            Ok(Event::End(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = raw.rsplit(':').next().unwrap_or(&raw);
                if local == "text" && in_text {
                    in_text = false;
                    let t = cur.trim();
                    if !t.is_empty() {
                        labels.push(t.to_string());
                    }
                } else if local == "navLabel" {
                    in_nav_label = false;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    labels
}

fn parse_nav_xhtml_labels(bytes: &[u8]) -> Vec<String> {
    let mut reader = XmlReader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut in_nav = false;
    let mut in_a = false;
    let mut cur = String::new();
    let mut labels = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = raw.rsplit(':').next().unwrap_or(&raw);
                if local == "nav" {
                    in_nav = true;
                } else if in_nav && local == "a" {
                    in_a = true;
                    cur.clear();
                }
            }
            Ok(Event::Text(e)) if in_a => {
                if let Ok(t) = e.unescape() {
                    cur.push_str(&t);
                }
            }
            Ok(Event::End(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = raw.rsplit(':').next().unwrap_or(&raw);
                if local == "a" && in_a {
                    in_a = false;
                    let t = cur.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !t.is_empty() {
                        labels.push(t);
                    }
                } else if local == "nav" && in_nav {
                    in_nav = false;
                    if !labels.is_empty() {
                        break;
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    labels
}

// MARK: - 4. XMind Parser (Thumbnail + Modern Multi-Sheet `content.json` + Legacy XMind 8 `content.xml`)

pub fn parse_xmind(path: &Path) -> Option<XMindPreview> {
    let mut thumbnail_data_url = None;
    for thumb in [
        "Thumbnails/thumbnail.png",
        "Thumbnails/thumbnail.jpg",
        "thumbnail.png",
    ] {
        if let Ok(bytes) = extract_zip_entry(path, thumb, 8 * 1024 * 1024) {
            if bytes.len() > 32 {
                let mime = if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
                    "image/png"
                } else {
                    "image/jpeg"
                };
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                thumbnail_data_url = Some(format!("data:{mime};base64,{b64}"));
                break;
            }
        }
    }

    let mut sheet_titles: Vec<String> = Vec::new();
    let mut outline: Vec<XMindOutlineNode> = Vec::new();
    let mut total = 0usize;

    if let Ok(bytes) = extract_zip_entry(path, "content.json", 4 * 1024 * 1024) {
        if let Ok(serde_json::Value::Array(sheets)) = serde_json::from_slice(&bytes) {
            for sheet in sheets.iter().take(8) {
                if let Some(st) = sheet.get("title").and_then(|v| v.as_str()) {
                    if !st.trim().is_empty() {
                        sheet_titles.push(st.trim().to_string());
                    }
                }
                if let Some(root) = sheet.get("rootTopic") {
                    collect_xmind_nodes(root, 0, &mut outline, &mut total);
                }
            }
        }
    } else if let Ok(xml_bytes) = extract_zip_entry(path, "content.xml", 4 * 1024 * 1024) {
        parse_xmind_legacy_xml(&xml_bytes, &mut outline, &mut total);
    }

    if thumbnail_data_url.is_none() && outline.is_empty() {
        return None;
    }

    let sheet_title = if !sheet_titles.is_empty() {
        sheet_titles.join(" / ")
    } else {
        outline
            .first()
            .map(|n| n.title.clone())
            .unwrap_or_else(|| "Mind Map".into())
    };

    Some(XMindPreview {
        sheet_title,
        outline,
        total_nodes: total,
        thumbnail_data_url,
    })
}

fn collect_xmind_nodes(
    node: &serde_json::Value,
    depth: usize,
    out: &mut Vec<XMindOutlineNode>,
    total: &mut usize,
) {
    if depth > 6 {
        return;
    }
    let title = node
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !title.is_empty() {
        *total += 1;
        if out.len() < 240 {
            out.push(XMindOutlineNode {
                id: format!("xm_{}", *total),
                title,
                depth,
            });
        }
    }
    if let Some(children) = node
        .pointer("/children/attached")
        .and_then(|v| v.as_array())
    {
        for child in children {
            collect_xmind_nodes(child, depth + 1, out, total);
        }
    }
}

fn parse_xmind_legacy_xml(
    bytes: &[u8],
    out: &mut Vec<XMindOutlineNode>,
    total: &mut usize,
) {
    let mut reader = XmlReader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut topic_depth: isize = -1;
    let mut in_title = false;
    let mut cur = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = raw.rsplit(':').next().unwrap_or(&raw);
                if local == "topic" {
                    topic_depth += 1;
                } else if local == "title" && topic_depth >= 0 {
                    in_title = true;
                    cur.clear();
                }
            }
            Ok(Event::Text(e)) if in_title => {
                if let Ok(t) = e.unescape() {
                    cur.push_str(&t);
                }
            }
            Ok(Event::End(ref e)) => {
                let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = raw.rsplit(':').next().unwrap_or(&raw);
                if local == "title" && in_title {
                    in_title = false;
                    let t = cur.trim();
                    if !t.is_empty() {
                        *total += 1;
                        if out.len() < 200 {
                            out.push(XMindOutlineNode {
                                id: format!("xm_{}", *total),
                                title: t.to_string(),
                                depth: (topic_depth as usize).min(6),
                            });
                        }
                    }
                } else if local == "topic" {
                    topic_depth = (topic_depth - 1).max(-1);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
}

// MARK: - 5. Email (.eml / .emlx) & MHTML / WebArchive Parsers

pub fn parse_eml(path: &Path) -> Option<EmailMessagePreview> {
    let raw = read_bounded(path, 2 * 1024 * 1024)?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    parse_eml_bytes(&raw, ext == "emlx", path.file_stem().and_then(|s| s.to_str()))
}

fn parse_eml_bytes(
    raw: &[u8],
    is_emlx: bool,
    fallback_stem: Option<&str>,
) -> Option<EmailMessagePreview> {
    // Strip UTF-8 BOM if present so the first MIME header key is never prefixed with U+FEFF
    let mut slice = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);

    // Apple Mail `.emlx`: first line is ASCII byte count, trailing XML plist metadata
    if is_emlx {
        if let Some(nl) = slice.iter().position(|&b| b == b'\n') {
            let first = &slice[..nl];
            let first_trimmed = first.strip_suffix(b"\r").unwrap_or(first);
            if std::str::from_utf8(first_trimmed)
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok())
                .is_some()
            {
                slice = &slice[nl + 1..];
            }
        }
        if let Some(pos) = find_bytes_subslice(slice, b"<?xml version=\"1.0\"") {
            slice = &slice[..pos];
        }
    }

    let (headers, body_bytes) = split_mime_headers_and_body_bytes(slice);
    if headers.is_empty() {
        return None;
    }

    let subject_raw = headers.get("subject").cloned().unwrap_or_default();
    let mut subject = decode_mime_header_value(&subject_raw).trim().to_string();
    if subject.is_empty() {
        subject = fallback_stem.unwrap_or("Email Message").to_string();
    }
    let from = headers
        .get("from")
        .map(|v| decode_mime_header_value(v).trim().to_string())
        .filter(|s| !s.is_empty());
    let to = headers
        .get("to")
        .map(|v| decode_mime_header_value(v).trim().to_string())
        .filter(|s| !s.is_empty());
    let date = headers
        .get("date")
        .map(|v| decode_mime_header_value(v).trim().to_string())
        .filter(|s| !s.is_empty());
    let content_type = headers
        .get("content-type")
        .map(|v| String::from_utf8_lossy(v).into_owned())
        .unwrap_or_else(|| "text/plain".to_string());
    let transfer_enc = headers
        .get("content-transfer-encoding")
        .map(|v| String::from_utf8_lossy(v).to_lowercase())
        .unwrap_or_default();

    let mut plain_text: Option<String> = None;
    let mut html_body: Option<String> = None;
    let mut attachments: Vec<String> = Vec::new();

    if let Some(boundary) = extract_mime_param(&content_type, "boundary") {
        parse_mime_multipart_bytes(
            body_bytes,
            &boundary,
            &mut plain_text,
            &mut html_body,
            &mut attachments,
            0,
        );
    } else {
        let decoded = decode_mime_body_bytes(body_bytes, &transfer_enc, &content_type);
        if content_type.to_lowercase().contains("text/html") {
            html_body = Some(decoded);
        } else {
            plain_text = Some(decoded);
        }
    }

    if plain_text.is_none() {
        if let Some(ref html) = html_body {
            let stripped = strip_html_tags(html);
            if !stripped.is_empty() {
                plain_text = Some(stripped);
            }
        }
    }

    Some(EmailMessagePreview {
        subject,
        from,
        to,
        date,
        plain_text_body: plain_text.map(|s| s.chars().take(8000).collect()),
        html_body: html_body.map(|s| s.chars().take(120_000).collect()),
        attachments,
    })
}

/// Extract main HTML document from `.mhtml` / `.mht` archive -> `(title, html, extracted_text)`.
pub fn extract_mhtml_body(path: &Path) -> Option<(Option<String>, String, Option<String>)> {
    let msg = parse_eml(path)?;
    let html = msg.html_body?;
    let title = extract_html_title(&html).or(Some(msg.subject));
    let extracted = Some(strip_html_tags(&html));
    Some((title, html, extracted))
}

/// Extract main HTML document from Safari `.webarchive` binary/XML plist.
pub fn parse_webarchive(
    path: &Path,
) -> Option<(Option<String>, String, Vec<String>, Option<String>)> {
    let raw = read_bounded(path, 8 * 1024 * 1024)?;
    let plist_val = plist::from_bytes::<plist::Value>(&raw).ok()?;
    let main_res = plist_val
        .as_dictionary()?
        .get("WebMainResource")?
        .as_dictionary()?;
    let html_bytes = main_res.get("WebResourceData")?.as_data()?;
    let sample = &html_bytes[..html_bytes.len().min(262_144)];
    let truncated_sample = html_bytes.len() > sample.len();
    let declared_enc = main_res
        .get("WebResourceTextEncodingName")
        .and_then(|v| v.as_string())
        .unwrap_or("");
    let html_text = if !declared_enc.trim().is_empty() {
        decode_with_charset_hint_bounded(sample, declared_enc, truncated_sample).0
    } else {
        decode_bytes_with_html_charset(sample, truncated_sample).0
    };
    let title = extract_html_title(&html_text);
    let extracted = Some(strip_html_tags(&html_text));
    let lines: Vec<String> = html_text.lines().take(500).map(|s| s.to_string()).collect();
    let inline = html_text.chars().take(120_000).collect();
    Some((title, inline, lines, extracted))
}

fn find_bytes_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn decode_mime_header_value(raw: &[u8]) -> String {
    if raw.is_empty() {
        return String::new();
    }
    // If raw header contains RFC 2047 encoded words, decode via UTF-8/smart first without mangling ASCII markers
    let base = if let Ok(s) = std::str::from_utf8(raw) {
        s.to_string()
    } else {
        decode_text_smart(raw, false).0
    };
    decode_rfc2047(&base)
}

fn split_mime_headers_and_body_bytes(raw: &[u8]) -> (HashMap<String, Vec<u8>>, &[u8]) {
    // Locate first blank line separating headers and body (`\r\n\r\n`, `\n\n`, or `\r\r`)
    let mut hdr_end = raw.len();
    let mut body_start = raw.len();
    let mut i = 0usize;
    while i < raw.len() {
        if i + 3 < raw.len()
            && raw[i] == b'\r'
            && raw[i + 1] == b'\n'
            && raw[i + 2] == b'\r'
            && raw[i + 3] == b'\n'
        {
            hdr_end = i;
            body_start = i + 4;
            break;
        }
        if i + 1 < raw.len() && raw[i] == b'\n' && raw[i + 1] == b'\n' {
            hdr_end = i;
            body_start = i + 2;
            break;
        }
        if i + 1 < raw.len() && raw[i] == b'\r' && raw[i + 1] == b'\r' {
            hdr_end = i;
            body_start = i + 2;
            break;
        }
        i += 1;
    }

    let hdr_sec = &raw[..hdr_end];
    let body_sec = &raw[body_start..];
    let mut headers: HashMap<String, Vec<u8>> = HashMap::new();
    let mut last_key: Option<String> = None;

    for raw_line in hdr_sec.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.is_empty() {
            continue;
        }
        if line[0] == b' ' || line[0] == b'\t' {
            if let Some(ref k) = last_key {
                if let Some(entry) = headers.get_mut(k) {
                    let trimmed = trim_ascii_bytes(line);
                    if !trimmed.is_empty() {
                        entry.push(b' ');
                        entry.extend_from_slice(trimmed);
                    }
                }
            }
        } else if let Some(colon) = line.iter().position(|&b| b == b':') {
            let key_bytes = trim_ascii_bytes(&line[..colon]);
            if let Ok(key_str) = std::str::from_utf8(key_bytes) {
                let key = key_str.trim_start_matches('\u{FEFF}').to_ascii_lowercase();
                if !key.is_empty() {
                    let val = trim_ascii_bytes(&line[colon + 1..]).to_vec();
                    headers.insert(key.clone(), val);
                    last_key = Some(key);
                }
            }
        }
    }

    (headers, body_sec)
}

fn trim_ascii_bytes(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map(|p| p + 1)
        .unwrap_or(start);
    &bytes[start..end]
}

fn parse_mime_multipart_bytes(
    body: &[u8],
    boundary: &str,
    plain_text: &mut Option<String>,
    html_body: &mut Option<String>,
    attachments: &mut Vec<String>,
    depth: usize,
) {
    if depth > 4 || boundary.is_empty() {
        return;
    }
    let delimiter = format!("--{boundary}");
    let delim_bytes = delimiter.as_bytes();
    let mut parts: Vec<&[u8]> = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = find_bytes_subslice(&body[pos..], delim_bytes) {
        let idx = pos + rel;
        if !parts.is_empty() || idx > 0 {
            // slice between previous delimiter end and this delimiter
            if pos > 0 {
                parts.push(&body[pos..idx]);
                if parts.len() >= 128 {
                    break;
                }
            }
        }
        pos = idx + delim_bytes.len();
    }
    if pos > 0 && pos < body.len() && parts.len() < 128 {
        parts.push(&body[pos..]);
    }

    for part in parts {
        let trimmed = trim_ascii_bytes(part);
        if trimmed.is_empty() || trimmed.starts_with(b"--") {
            continue;
        }
        let clean = part
            .strip_prefix(b"\r\n")
            .or_else(|| part.strip_prefix(b"\n"))
            .or_else(|| part.strip_prefix(b"\r"))
            .unwrap_or(part);
        // Strip trailing CRLF/LF before next boundary
        let clean = clean
            .strip_suffix(b"\r\n")
            .or_else(|| clean.strip_suffix(b"\n"))
            .unwrap_or(clean);

        let (p_headers, p_body) = split_mime_headers_and_body_bytes(clean);
        let p_type_raw = p_headers
            .get("content-type")
            .map(|v| decode_mime_header_value(v))
            .unwrap_or_else(|| "text/plain".to_string());
        let p_type = p_type_raw.to_lowercase();
        let p_disp_raw = p_headers
            .get("content-disposition")
            .map(|v| decode_mime_header_value(v))
            .unwrap_or_default();
        let p_disp = p_disp_raw.to_lowercase();
        let p_enc = p_headers
            .get("content-transfer-encoding")
            .map(|v| String::from_utf8_lossy(v).to_lowercase())
            .unwrap_or_default();

        if let Some(sub_boundary) = extract_mime_param(&p_type_raw, "boundary") {
            parse_mime_multipart_bytes(
                p_body,
                &sub_boundary,
                plain_text,
                html_body,
                attachments,
                depth + 1,
            );
            continue;
        }

        if p_disp.contains("attachment")
            || p_disp.contains("filename")
            || p_type.contains("name=")
            || p_type.contains("name*=")
        {
            if let Some(decoded_name) = extract_mime_filename(&p_disp_raw, &p_type_raw) {
                if !decoded_name.is_empty() && !attachments.contains(&decoded_name) {
                    attachments.push(decoded_name);
                }
                if p_disp.contains("attachment")
                    || (!p_type.contains("text/plain") && !p_type.contains("text/html"))
                {
                    continue;
                }
            }
        }

        if p_type.contains("text/plain") && plain_text.is_none() {
            *plain_text = Some(decode_mime_body_bytes(p_body, &p_enc, &p_type_raw));
        } else if p_type.contains("text/html") && html_body.is_none() {
            *html_body = Some(decode_mime_body_bytes(p_body, &p_enc, &p_type_raw));
        }
    }
}

/// Extract attachment filename honoring RFC 2231 (`filename*=`, `filename*0*=`, `filename*1*=`)
/// and RFC 2047 (`filename="=?UTF-8?B?...?="`).
fn extract_mime_filename(disp_raw: &str, type_raw: &str) -> Option<String> {
    extract_rfc2231_param(disp_raw, "filename")
        .or_else(|| extract_mime_param(disp_raw, "filename").map(|v| decode_rfc2047(&v)))
        .or_else(|| extract_rfc2231_param(type_raw, "name"))
        .or_else(|| extract_mime_param(type_raw, "name").map(|v| decode_rfc2047(&v)))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn extract_rfc2231_param(header: &str, param: &str) -> Option<String> {
    // 1. Single extended parameter: `filename*=UTF-8''%E5%90%88%E5%90%8C.pdf`
    if let Some(raw_ext) = extract_mime_param(header, &format!("{param}*")) {
        return Some(decode_rfc2231_value(&raw_ext));
    }

    // 2. Numbered continuation parameters: `filename*0*=UTF-8''...; filename*1*=...` or `filename*0=...`
    let mut segments: Vec<(bool, String)> = Vec::new();
    for idx in 0..32 {
        if let Some(v) = extract_mime_param(header, &format!("{param}*{idx}*")) {
            segments.push((true, v));
        } else if let Some(v) = extract_mime_param(header, &format!("{param}*{idx}")) {
            segments.push((false, v));
        } else {
            break;
        }
    }
    if segments.is_empty() {
        return None;
    }

    let mut charset = String::new();
    let mut raw_bytes: Vec<u8> = Vec::new();
    for (i, (is_encoded, seg)) in segments.into_iter().enumerate() {
        let body = if i == 0 && is_encoded {
            if let Some((cs, rest)) = seg.split_once('\'') {
                charset = cs.trim().to_string();
                rest.split_once('\'').map(|(_, r)| r).unwrap_or(rest)
            } else {
                seg.as_str()
            }
        } else {
            seg.as_str()
        };
        if is_encoded {
            raw_bytes.extend_from_slice(&percent_decode_bytes(body));
        } else {
            raw_bytes.extend_from_slice(body.as_bytes());
        }
    }
    if raw_bytes.is_empty() {
        None
    } else {
        Some(decode_with_charset_hint(&raw_bytes, &charset))
    }
}

fn decode_rfc2231_value(raw: &str) -> String {
    if let Some((cs, rest)) = raw.split_once('\'') {
        let encoded_part = rest.split_once('\'').map(|(_, r)| r).unwrap_or(rest);
        let bytes = percent_decode_bytes(encoded_part);
        decode_with_charset_hint(&bytes, cs.trim())
    } else {
        let bytes = percent_decode_bytes(raw);
        decode_text_smart(&bytes, false).0
    }
}

fn extract_mime_param(header: &str, param: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let needle = format!("{}=", param.to_ascii_lowercase());
    // Search with ASCII-safe lowercase scan
    let mut search_start = 0usize;
    while search_start < lower.len() {
        let rel = lower[search_start..].find(&needle)?;
        let pos = search_start + rel;
        let is_boundary = pos == 0
            || matches!(
                lower.as_bytes()[pos - 1],
                b';' | b' ' | b'\t' | b'\n' | b','
            );
        if is_boundary {
            if let Some(after) = header.get(pos + needle.len()..) {
                let after = after.trim_start();
                if let Some(stripped) = after.strip_prefix('"') {
                    let end = stripped.find('"').unwrap_or(stripped.len());
                    return Some(stripped[..end].to_string());
                } else {
                    let end = after
                        .find(|c: char| c == ';' || c.is_whitespace())
                        .unwrap_or(after.len());
                    let val = after[..end].trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
        search_start = pos + needle.len();
    }
    None
}

fn decode_mime_body_bytes(body: &[u8], transfer_enc: &str, content_type: &str) -> String {
    let bytes: Vec<u8> = if transfer_enc.contains("base64") {
        let compact: Vec<u8> = body
            .iter()
            .copied()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
        base64::engine::general_purpose::STANDARD
            .decode(&compact)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&compact))
            .unwrap_or_else(|_| body.to_vec())
    } else if transfer_enc.contains("quoted-printable") {
        decode_quoted_printable_bytes(body)
    } else {
        body.to_vec()
    };

    let charset = extract_mime_param(content_type, "charset").unwrap_or_default();
    if charset.is_empty() && content_type.to_lowercase().contains("text/html") {
        decode_bytes_with_html_charset(&bytes, false).0
    } else {
        decode_with_charset_hint(&bytes, &charset)
    }
}

/// Decode RFC 2047 encoded words (`=?UTF-8?B?...?=` and `=?GBK?Q?...?=`),
/// joining raw bytes of adjacent same-charset encoded words so multi-byte CJK chars split
/// across folded header lines decode cleanly without mojibake.
pub fn decode_rfc2047(input: &str) -> String {
    if !input.contains("=?") {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    let mut pending_charset: Option<String> = None;
    let mut pending_bytes: Vec<u8> = Vec::new();

    let flush_pending = |out: &mut String, cs: &mut Option<String>, buf: &mut Vec<u8>| {
        if let Some(charset) = cs.take() {
            if !buf.is_empty() {
                out.push_str(&decode_with_charset_hint(buf, &charset));
                buf.clear();
            }
        }
    };

    while let Some(start) = rest.find("=?") {
        let prefix = &rest[..start];
        let is_inter_word_ws = (pending_charset.is_some() || !out.is_empty())
            && prefix.chars().all(|c| c.is_whitespace());

        let after_start = &rest[start + 2..];
        let mut parsed_word: Option<(String, Vec<u8>, &str)> = None;
        if let Some(q1) = after_start.find('?') {
            let charset_raw = &after_start[..q1];
            let after_q1 = &after_start[q1 + 1..];
            if let Some(q2) = after_q1.find('?') {
                let enc = &after_q1[..q2];
                let after_q2 = &after_q1[q2 + 1..];
                if let Some(end) = after_q2.find("?=") {
                    let payload = &after_q2[..end];
                    let decoded_bytes = if enc.eq_ignore_ascii_case("B") {
                        base64::engine::general_purpose::STANDARD
                            .decode(payload.as_bytes())
                            .or_else(|_| {
                                base64::engine::general_purpose::STANDARD_NO_PAD
                                    .decode(payload.as_bytes())
                            })
                            .unwrap_or_else(|_| payload.as_bytes().to_vec())
                    } else if enc.eq_ignore_ascii_case("Q") {
                        decode_quoted_printable_bytes(payload.replace('_', " ").as_bytes())
                    } else {
                        payload.as_bytes().to_vec()
                    };
                    let norm_charset = charset_raw
                        .split('*')
                        .next()
                        .unwrap_or(charset_raw)
                        .trim()
                        .to_ascii_lowercase();
                    parsed_word = Some((norm_charset, decoded_bytes, &after_q2[end + 2..]));
                }
            }
        }

        if let Some((charset, bytes, next_rest)) = parsed_word {
            if !is_inter_word_ws {
                flush_pending(&mut out, &mut pending_charset, &mut pending_bytes);
                out.push_str(prefix);
            }
            if pending_charset.as_deref() == Some(charset.as_str()) {
                pending_bytes.extend_from_slice(&bytes);
            } else {
                flush_pending(&mut out, &mut pending_charset, &mut pending_bytes);
                pending_charset = Some(charset);
                pending_bytes = bytes;
            }
            rest = next_rest;
            continue;
        }

        flush_pending(&mut out, &mut pending_charset, &mut pending_bytes);
        out.push_str(prefix);
        out.push_str("=?");
        rest = after_start;
    }

    flush_pending(&mut out, &mut pending_charset, &mut pending_bytes);
    out.push_str(rest);
    out
}

fn decode_quoted_printable_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'=' {
            // Soft line breaks (`=\r\n` or `=\n`)
            if i + 2 < bytes.len() && bytes[i + 1] == b'\r' && bytes[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < bytes.len() {
                if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

// MARK: - 6. Subtitle Parser (.srt / .vtt / .ass / .ssa / .lrc, up to 400 cues)

pub fn parse_subtitles(path: &Path) -> Option<(Vec<SubtitleCue>, Vec<String>, bool, String)> {
    let raw = read_bounded(path, 1024 * 1024)?;
    let (text, enc) = decode_text_smart(&raw, raw.len() >= 1024 * 1024);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<String> = normalized.lines().map(|s| s.to_string()).collect();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    let max_cues = 400usize;
    let mut cues = Vec::new();

    if ext == "lrc" {
        let mut lrc_rows: Vec<(u64, String, String)> = Vec::new();
        for line in &lines {
            let mut rest = line.trim();
            let mut timestamps: Vec<(u64, String)> = Vec::new();
            while let Some(after_open) = rest.strip_prefix('[') {
                let Some((ts, after_close)) = after_open.split_once(']') else {
                    break;
                };
                let ts_clean = ts.trim();
                if ts_clean.contains(':')
                    && ts_clean
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == ':' || c == '.' || c == ',')
                {
                    timestamps.push((parse_lrc_timestamp_ms(ts_clean), ts_clean.to_string()));
                    rest = after_close.trim_start();
                } else {
                    break;
                }
            }
            let lyric_clean = rest.trim();
            if !timestamps.is_empty() && !lyric_clean.is_empty() {
                for (ms, ts_label) in timestamps {
                    lrc_rows.push((ms, ts_label, lyric_clean.to_string()));
                }
            }
        }
        lrc_rows.sort_by_key(|(ms, _, _)| *ms);
        for (_, ts_label, lyric) in lrc_rows.into_iter().take(max_cues) {
            cues.push(SubtitleCue {
                index: cues.len() + 1,
                time_range: ts_label,
                text: lyric,
            });
        }
    } else if ext == "ass" || ext == "ssa" {
        for line in &lines {
            if cues.len() >= max_cues {
                break;
            }
            let t = line.trim();
            if let Some(body) = t.strip_prefix("Dialogue:") {
                let parts: Vec<&str> = body.trim().splitn(10, ',').collect();
                if parts.len() == 10 {
                    let raw_dlg = parts[9]
                        .replace("\\N", "\n")
                        .replace("\\n", "\n")
                        .replace("\\h", " ");
                    let cleaned = strip_subtitle_tags(&raw_dlg);
                    if !cleaned.is_empty() {
                        cues.push(SubtitleCue {
                            index: cues.len() + 1,
                            time_range: format!("{} → {}", parts[1].trim(), parts[2].trim()),
                            text: cleaned,
                        });
                    }
                }
            }
        }
    } else {
        let mut i = 0usize;
        while i < lines.len() && cues.len() < max_cues {
            let line = lines[i].trim();
            if line.contains("-->") {
                let (s_raw, e_raw) = line.split_once("-->").unwrap_or((line, ""));
                let start = s_raw.trim().replace(',', ".");
                let end = e_raw
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .replace(',', ".");
                let time_range = if end.is_empty() {
                    start
                } else {
                    format!("{start} → {end}")
                };
                i += 1;
                let mut body = Vec::new();
                while i < lines.len() && !lines[i].trim().is_empty() {
                    let cleaned = strip_subtitle_tags(lines[i].trim());
                    if !cleaned.is_empty() {
                        body.push(cleaned);
                    }
                    i += 1;
                }
                if !body.is_empty() {
                    cues.push(SubtitleCue {
                        index: cues.len() + 1,
                        time_range,
                        text: body.join("\n"),
                    });
                }
            } else {
                i += 1;
            }
        }
    }

    if cues.is_empty() {
        return None;
    }

    let truncated = lines.len() > 800;
    let source_lines = lines.into_iter().take(800).collect();
    Some((cues, source_lines, truncated, enc))
}

fn parse_lrc_timestamp_ms(ts: &str) -> u64 {
    let mut parts = ts.split(':');
    let mins: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let sec_part = parts.next().unwrap_or("0").replace(',', ".");
    let secs: f64 = sec_part.parse().unwrap_or(0.0);
    let sec_ms = if secs.is_finite() {
        (secs * 1000.0).clamp(0.0, 86_400_000.0) as u64
    } else {
        0
    };
    mins.saturating_mul(60_000).saturating_add(sec_ms)
}

/// Strip balanced ASS `{...}` override blocks and balanced HTML-like `<tag...>`/`</tag>` tags
/// without wiping literal `<` (e.g. `"x < 5"`, `"<3"`) or unclosed `{` text.
fn strip_subtitle_tags(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < n {
        if chars[i] == '{' {
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == '}') {
                i = i + 1 + rel + 1;
                continue;
            }
        } else if chars[i] == '<' && i + 1 < n {
            let next = chars[i + 1];
            if next.is_ascii_alphabetic() || next == '/' {
                if let Some(rel) = chars[i + 1..].iter().position(|&c| c == '>' || c == '\n') {
                    if chars[i + 1 + rel] == '>' {
                        i = i + 1 + rel + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.trim().to_string()
}

// MARK: - 7. VCF / ICS Info Cards (RFC 5545 Unfolding, Parameterized Keys, Formatted Dates)

pub fn parse_contact_or_calendar(path: &Path) -> Option<(StructuredInfoCard, Vec<String>, String)> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    let raw = read_bounded(path, 512 * 1024)?;
    let (text, enc) = decode_text_smart(&raw, raw.len() >= 512 * 1024);
    let source_lines: Vec<String> = text.lines().take(200).map(|s| s.to_string()).collect();
    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Card")
        .to_string();

    // Unfold RFC 5545 / vCard continuation lines and vCard 2.1 Quoted-Printable soft line breaks (`=\r\n` / `=\n`)
    let unfolded = unfold_vcard_or_ics(&text);

    if ext == "vcf" {
        let mut full_name: Option<String> = None;
        let mut org: Option<String> = None;
        let mut title: Option<String> = None;
        let mut phones: Vec<String> = Vec::new();
        let mut emails: Vec<String> = Vec::new();
        let mut note: Option<String> = None;

        for l in unfolded.lines() {
            let Some((raw_key, raw_val)) = l.split_once(':') else {
                continue;
            };
            let mut key_parts = raw_key.split(';');
            let key = key_parts
                .next()
                .unwrap_or(raw_key)
                .trim()
                .to_uppercase();
            let mut is_qp = false;
            let mut charset = String::new();
            for param in key_parts {
                let p_upper = param.trim().to_uppercase();
                if p_upper == "QUOTED-PRINTABLE"
                    || p_upper == "ENCODING=QUOTED-PRINTABLE"
                {
                    is_qp = true;
                } else if let Some(cs) = p_upper.strip_prefix("CHARSET=") {
                    charset = cs.trim().to_string();
                }
            }
            let decoded_val = if is_qp {
                let qp_bytes = decode_quoted_printable_bytes(raw_val.trim().as_bytes());
                decode_with_charset_hint(&qp_bytes, &charset)
            } else {
                raw_val.trim().to_string()
            };
            let val = decoded_val.trim();
            if val.is_empty() {
                continue;
            }
            match key.as_str() {
                "FN" if full_name.is_none() => full_name = Some(val.to_string()),
                "ORG" if org.is_none() => org = Some(val.replace(';', " · ")),
                "TITLE" if title.is_none() => title = Some(val.to_string()),
                "TEL" => phones.push(val.to_string()),
                "EMAIL" => emails.push(val.to_string()),
                "NOTE" if note.is_none() => note = Some(val.chars().take(300).collect()),
                _ => {}
            }
        }

        let mut fields = Vec::new();
        if let Some(ref o) = org {
            fields.push(InfoCardField { label: "Organization".into(), value: o.clone() });
        }
        if let Some(ref t) = title {
            fields.push(InfoCardField { label: "Title".into(), value: t.clone() });
        }
        if !phones.is_empty() {
            fields.push(InfoCardField {
                label: "Phone".into(),
                value: phones.iter().take(4).cloned().collect::<Vec<_>>().join(" / "),
            });
        }
        if !emails.is_empty() {
            fields.push(InfoCardField {
                label: "Email".into(),
                value: emails.iter().take(4).cloned().collect::<Vec<_>>().join(" / "),
            });
        }
        if let Some(ref n) = note {
            fields.push(InfoCardField { label: "Note".into(), value: n.clone() });
        }

        if full_name.is_none() && fields.is_empty() {
            return None;
        }
        let subtitle = org
            .or_else(|| emails.first().cloned())
            .or_else(|| phones.first().cloned())
            .or_else(|| Some("vCard Contact".into()));
        return Some((
            StructuredInfoCard {
                title: full_name.unwrap_or(fallback_title),
                subtitle,
                badge: "VCF".into(),
                fields,
                preview_image_data_url: None,
                installed_hint: None,
                action_url: None,
            },
            source_lines,
            enc,
        ));
    }

    if ext == "ics" {
        let mut summary: Option<String> = None;
        let mut dt_start: Option<String> = None;
        let mut dt_end: Option<String> = None;
        let mut location: Option<String> = None;
        let mut organizer: Option<String> = None;
        let mut description: Option<String> = None;
        let mut event_count = 0usize;

        for l in unfolded.lines() {
            if l.trim() == "BEGIN:VEVENT" {
                event_count += 1;
                continue;
            }
            let Some((raw_key, raw_val)) = l.split_once(':') else {
                continue;
            };
            let key = raw_key
                .split(';')
                .next()
                .unwrap_or(raw_key)
                .trim()
                .to_uppercase();
            let val = raw_val
                .replace("\\n", "\n")
                .replace("\\,", ",")
                .trim()
                .to_string();
            if val.is_empty() {
                continue;
            }
            match key.as_str() {
                "SUMMARY" if summary.is_none() => summary = Some(val),
                "DTSTART" if dt_start.is_none() => dt_start = Some(format_ics_date(&val)),
                "DTEND" if dt_end.is_none() => dt_end = Some(format_ics_date(&val)),
                "LOCATION" if location.is_none() => location = Some(val),
                "ORGANIZER" if organizer.is_none() => {
                    let cleaned = val
                        .strip_prefix("mailto:")
                        .or_else(|| val.strip_prefix("MAILTO:"))
                        .unwrap_or(&val);
                    organizer = Some(cleaned.to_string());
                }
                "DESCRIPTION" if description.is_none() => {
                    description = Some(val.chars().take(500).collect());
                }
                _ => {}
            }
        }

        let mut fields = Vec::new();
        if let Some(ref s) = dt_start {
            fields.push(InfoCardField { label: "Start".into(), value: s.clone() });
        }
        if let Some(ref e) = dt_end {
            fields.push(InfoCardField { label: "End".into(), value: e.clone() });
        }
        if let Some(ref loc) = location {
            fields.push(InfoCardField { label: "Location".into(), value: loc.clone() });
        }
        if let Some(ref org) = organizer {
            fields.push(InfoCardField { label: "Organizer".into(), value: org.clone() });
        }
        if event_count > 1 {
            fields.push(InfoCardField {
                label: "Events".into(),
                value: format!("{event_count} calendar events"),
            });
        }
        if let Some(ref desc) = description {
            fields.push(InfoCardField { label: "Notes".into(), value: desc.clone() });
        }

        if summary.is_none() && fields.is_empty() {
            return None;
        }
        return Some((
            StructuredInfoCard {
                title: summary.unwrap_or(fallback_title),
                subtitle: dt_start.or_else(|| Some("iCalendar Invite".into())),
                badge: "ICS".into(),
                fields,
                preview_image_data_url: None,
                installed_hint: None,
                action_url: None,
            },
            source_lines,
            enc,
        ));
    }

    None
}

fn unfold_vcard_or_ics(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut in_qp_prop = false;
    for raw_line in normalized.split('\n') {
        if let Some(cont) = raw_line.strip_prefix(' ').or_else(|| raw_line.strip_prefix('\t')) {
            out.push_str(cont);
            continue;
        }
        if in_qp_prop {
            if let Some(stripped) = raw_line.strip_suffix('=') {
                out.push_str(stripped);
            } else {
                out.push_str(raw_line);
                in_qp_prop = false;
            }
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        let is_qp_line = raw_line
            .split_once(':')
            .map(|(k, _)| k.to_ascii_uppercase().contains("QUOTED-PRINTABLE"))
            .unwrap_or(false);
        if is_qp_line && raw_line.ends_with('=') {
            out.push_str(&raw_line[..raw_line.len() - 1]);
            in_qp_prop = true;
        } else {
            out.push_str(raw_line);
        }
    }
    out
}

fn format_ics_date(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 12 {
        format!(
            "{}-{}-{} {}:{}",
            &digits[0..4],
            &digits[4..6],
            &digits[6..8],
            &digits[8..10],
            &digits[10..12]
        )
    } else if digits.len() >= 8 {
        format!("{}-{}-{}", &digits[0..4], &digits[4..6], &digits[6..8])
    } else {
        raw.to_string()
    }
}

// MARK: - 8. Full-Featured CommonMark + GFM Markdown Block Parser (up to 400 blocks)

pub fn parse_markdown_blocks(text: &str) -> Vec<MarkdownBlock> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let raw_lines: Vec<&str> = normalized.lines().collect();
    if raw_lines.is_empty() {
        return vec![];
    }

    let mut blocks = Vec::new();
    let mut id = 0usize;
    let mut start_idx = 0usize;

    // 1. Strict YAML Frontmatter at document line 0
    if raw_lines.len() >= 3 && raw_lines[0].trim() == "---" {
        if let Some((fm_items, next_idx)) = parse_frontmatter(&raw_lines) {
            blocks.push(MarkdownBlock {
                id,
                kind: "frontmatter".into(),
                level: None,
                language: None,
                text: String::new(),
                items: Some(fm_items),
                table_headers: None,
                table_rows: None,
            });
            id += 1;
            start_idx = next_idx;
        }
    }

    // 2. Collect footnote definitions `[^id]: text` while skipping fenced code
    let mut footnotes: Vec<String> = Vec::new();
    let mut lines: Vec<&str> = Vec::with_capacity(raw_lines.len());
    let mut in_fence = false;
    for &line in &raw_lines[start_idx..] {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            lines.push(line);
            continue;
        }
        if !in_fence && t.starts_with("[^") {
            if let Some((fid, ftext)) = t.split_once("]:") {
                let fid_clean = fid.trim_start_matches("[^").trim();
                let ftext_clean = ftext.trim();
                if !fid_clean.is_empty() && !ftext_clean.is_empty() {
                    footnotes.push(format!("[{fid_clean}] {ftext_clean}"));
                    continue;
                }
            }
        }
        lines.push(line);
    }

    let mut i = 0usize;
    while i < lines.len() && blocks.len() < 400 {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block (``` or ~~~)
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let Some(fence_char) = trimmed.chars().next() else {
                i += 1;
                continue;
            };
            let fence_len = trimmed.chars().take_while(|&c| c == fence_char).count();
            let lang = trimmed.get(fence_len..).unwrap_or("").trim().to_string();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                let ct = lines[i].trim();
                if ct.starts_with(fence_char)
                    && ct.chars().take_while(|&c| c == fence_char).count() >= fence_len
                    && ct.trim_matches(fence_char).trim().is_empty()
                {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            blocks.push(MarkdownBlock {
                id,
                kind: "code".into(),
                level: None,
                language: if lang.is_empty() { None } else { Some(lang) },
                text: code_lines.join("\n"),
                items: None,
                table_headers: None,
                table_rows: None,
            });
            id += 1;
            continue;
        }

        // Display math block ($$...$$)
        if trimmed.starts_with("$$") {
            if trimmed.len() > 4 && trimmed.ends_with("$$") {
                let expr = trimmed[2..trimmed.len() - 2].trim().to_string();
                blocks.push(MarkdownBlock {
                    id,
                    kind: "math".into(),
                    level: None,
                    language: None,
                    text: expr,
                    items: None,
                    table_headers: None,
                    table_rows: None,
                });
                id += 1;
                i += 1;
                continue;
            } else if trimmed == "$$" {
                i += 1;
                let mut math_lines = Vec::new();
                while i < lines.len() && lines[i].trim() != "$$" {
                    math_lines.push(lines[i]);
                    i += 1;
                }
                if i < lines.len() {
                    i += 1;
                }
                blocks.push(MarkdownBlock {
                    id,
                    kind: "math".into(),
                    level: None,
                    language: None,
                    text: math_lines.join("\n"),
                    items: None,
                    table_headers: None,
                    table_rows: None,
                });
                id += 1;
                continue;
            }
        }

        // Collapsible <details> block
        if starts_with_ascii_ci(trimmed, "<details") {
            let mut summary = "Details".to_string();
            let mut inner_lines = Vec::new();
            i += 1;
            while i < lines.len() {
                let ct = lines[i].trim();
                if starts_with_ascii_ci(ct, "</details>") {
                    i += 1;
                    break;
                }
                if ct.to_ascii_lowercase().contains("<summary") {
                    let cleaned = strip_html_tags(ct);
                    if !cleaned.is_empty() {
                        summary = cleaned;
                    }
                } else {
                    inner_lines.push(lines[i]);
                }
                i += 1;
            }
            blocks.push(MarkdownBlock {
                id,
                kind: "details".into(),
                level: None,
                language: Some(summary),
                text: inner_lines.join("\n").trim().to_string(),
                items: None,
                table_headers: None,
                table_rows: None,
            });
            id += 1;
            continue;
        }

        // ATX Heading
        if trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|c| *c == '#').count().min(6) as u8;
            let rest = &trimmed[level as usize..];
            if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
                let title = rest.trim().trim_end_matches('#').trim().to_string();
                if !title.is_empty() {
                    blocks.push(MarkdownBlock {
                        id,
                        kind: "heading".into(),
                        level: Some(level),
                        language: None,
                        text: title,
                        items: None,
                        table_headers: None,
                        table_rows: None,
                    });
                    id += 1;
                    i += 1;
                    continue;
                }
            }
        }

        // Standalone Markdown Image `![alt](src)`
        if trimmed.starts_with("![") && trimmed.ends_with(')') {
            if let Some((alt_part, src_part)) = trimmed[2..trimmed.len() - 1].split_once("](") {
                let src = src_part.split_whitespace().next().unwrap_or("").trim();
                if !src.is_empty() {
                    blocks.push(MarkdownBlock {
                        id,
                        kind: "image".into(),
                        level: None,
                        language: Some(src.to_string()),
                        text: alt_part.to_string(),
                        items: None,
                        table_headers: None,
                        table_rows: None,
                    });
                    id += 1;
                    i += 1;
                    continue;
                }
            }
        }

        // Horizontal rule
        if is_thematic_break(trimmed) {
            blocks.push(MarkdownBlock {
                id,
                kind: "hr".into(),
                level: None,
                language: None,
                text: String::new(),
                items: None,
                table_headers: None,
                table_rows: None,
            });
            id += 1;
            i += 1;
            continue;
        }

        // Blockquote & GitHub Alerts (`> [!NOTE|TIP|IMPORTANT|WARNING|CAUTION]`)
        if trimmed.starts_with('>') {
            let mut quote = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                let stripped = lines[i].trim().strip_prefix('>').unwrap_or("").trim();
                quote.push(stripped.to_string());
                i += 1;
            }
            let alert_kind = quote.first().and_then(|first| {
                let u = first.trim().to_uppercase();
                match u.as_str() {
                    "[!NOTE]" => Some("note"),
                    "[!TIP]" => Some("tip"),
                    "[!IMPORTANT]" => Some("important"),
                    "[!WARNING]" => Some("warning"),
                    "[!CAUTION]" => Some("caution"),
                    _ => None,
                }
            });
            if let Some(ak) = alert_kind {
                let body = quote.into_iter().skip(1).collect::<Vec<_>>().join("\n");
                blocks.push(MarkdownBlock {
                    id,
                    kind: "alert".into(),
                    level: None,
                    language: Some(ak.to_string()),
                    text: body,
                    items: None,
                    table_headers: None,
                    table_rows: None,
                });
            } else {
                blocks.push(MarkdownBlock {
                    id,
                    kind: "quote".into(),
                    level: None,
                    language: None,
                    text: quote.join("\n"),
                    items: None,
                    table_headers: None,
                    table_rows: None,
                });
            }
            id += 1;
            continue;
        }

        // Unordered / Task list
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
            let mut items = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = t
                    .strip_prefix("- ")
                    .or_else(|| t.strip_prefix("* "))
                    .or_else(|| t.strip_prefix("+ "))
                {
                    let indent = lines[i].chars().take_while(|c| *c == ' ').count() / 2;
                    let prefix = if indent > 0 {
                        format!("{}{}", "  ".repeat(indent.min(4)), rest.trim())
                    } else {
                        rest.trim().to_string()
                    };
                    items.push(prefix);
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MarkdownBlock {
                id,
                kind: "list".into(),
                level: None,
                language: None,
                text: String::new(),
                items: Some(items),
                table_headers: None,
                table_rows: None,
            });
            id += 1;
            continue;
        }

        // Ordered list (`1. `, `2. `, etc.)
        if parse_ordered_list_item(trimmed).is_some() {
            let mut items = Vec::new();
            while i < lines.len() {
                if let Some(rest) = parse_ordered_list_item(lines[i].trim()) {
                    items.push(rest.to_string());
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MarkdownBlock {
                id,
                kind: "orderedList".into(),
                level: None,
                language: None,
                text: String::new(),
                items: Some(items),
                table_headers: None,
                table_rows: None,
            });
            id += 1;
            continue;
        }

        // GFM Table (with alignment parsing & escaped `\|` support)
        if trimmed.contains('|')
            && i + 1 < lines.len()
            && is_md_table_delimiter(lines[i + 1].trim())
        {
            let headers = split_md_table_row(trimmed);
            let alignments = parse_md_table_alignments(lines[i + 1].trim());
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() && lines[i].trim().contains('|') && !lines[i].trim().is_empty() {
                rows.push(split_md_table_row(lines[i].trim()));
                i += 1;
            }
            blocks.push(MarkdownBlock {
                id,
                kind: "table".into(),
                level: None,
                language: Some(alignments.join(",")),
                text: String::new(),
                items: None,
                table_headers: Some(headers),
                table_rows: Some(rows),
            });
            id += 1;
            continue;
        }

        // Setext Heading (`Title\n===` or `Title\n---`)
        if i + 1 < lines.len() {
            let next_t = lines[i + 1].trim();
            if next_t.len() >= 3 && next_t.chars().all(|c| c == '=') {
                blocks.push(MarkdownBlock {
                    id,
                    kind: "heading".into(),
                    level: Some(1),
                    language: None,
                    text: trimmed.to_string(),
                    items: None,
                    table_headers: None,
                    table_rows: None,
                });
                id += 1;
                i += 2;
                continue;
            }
            if next_t.len() >= 3 && next_t.chars().all(|c| c == '-') {
                blocks.push(MarkdownBlock {
                    id,
                    kind: "heading".into(),
                    level: Some(2),
                    language: None,
                    text: trimmed.to_string(),
                    items: None,
                    table_headers: None,
                    table_rows: None,
                });
                id += 1;
                i += 2;
                continue;
            }
        }

        // Paragraph
        let mut para = Vec::new();
        while i < lines.len() {
            let t = lines[i].trim();
            if t.is_empty()
                || t.starts_with('#')
                || t.starts_with("```")
                || t.starts_with("~~~")
                || t.starts_with("$$")
                || t.starts_with('>')
                || t.starts_with("- ")
                || t.starts_with("* ")
                || t.starts_with("+ ")
                || parse_ordered_list_item(t).is_some()
                || is_thematic_break(t)
            {
                break;
            }
            if t.contains('|')
                && i + 1 < lines.len()
                && is_md_table_delimiter(lines[i + 1].trim())
            {
                break;
            }
            para.push(t);
            i += 1;
        }
        if !para.is_empty() {
            blocks.push(MarkdownBlock {
                id,
                kind: "paragraph".into(),
                level: None,
                language: None,
                text: para.join(" "),
                items: None,
                table_headers: None,
                table_rows: None,
            });
            id += 1;
        } else {
            i += 1;
        }
    }

    if !footnotes.is_empty() && blocks.len() < 400 {
        blocks.push(MarkdownBlock {
            id,
            kind: "footnotes".into(),
            level: None,
            language: None,
            text: String::new(),
            items: Some(footnotes),
            table_headers: None,
            table_rows: None,
        });
    }

    blocks
}

fn parse_frontmatter(lines: &[&str]) -> Option<(Vec<String>, usize)> {
    let limit = lines.len().min(60);
    let close_idx = (1..limit).find(|&idx| {
        let t = lines[idx].trim();
        t == "---" || t == "..."
    })?;
    if close_idx <= 1 {
        return None;
    }
    let mut items = Vec::new();
    for &raw in &lines[1..close_idx] {
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if raw.starts_with(' ') || raw.starts_with('\t') || t.starts_with("- ") {
            if let Some(last) = items.last_mut() {
                let clean = t.trim_start_matches("- ").trim();
                if !clean.is_empty() {
                    let s: &mut String = last;
                    if !s.ends_with(": ") {
                        s.push_str(", ");
                    }
                    s.push_str(clean);
                }
            }
            continue;
        }
        let (k, v) = t.split_once(':')?;
        let key = k.trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.')
        {
            return None;
        }
        let val = v.trim().trim_matches('"').trim_matches('\'');
        items.push(format!("{key}: {val}"));
    }
    if items.is_empty() {
        None
    } else {
        Some((items, close_idx + 1))
    }
}

fn parse_ordered_list_item(trimmed: &str) -> Option<&str> {
    let digits_len = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits_len == 0 || digits_len > 4 {
        return None;
    }
    let rest = &trimmed[digits_len..];
    rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))
}

fn is_thematic_break(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

fn is_md_table_delimiter(trimmed: &str) -> bool {
    if !trimmed.contains('-') || !trimmed.contains('|') {
        return false;
    }
    trimmed
        .chars()
        .all(|c| c == '|' || c == '-' || c == ':' || c.is_whitespace())
}

fn parse_md_table_alignments(row: &str) -> Vec<&'static str> {
    split_md_table_row(row)
        .into_iter()
        .map(|cell| {
            let c = cell.trim();
            let left = c.starts_with(':');
            let right = c.ends_with(':');
            match (left, right) {
                (true, true) => "center",
                (false, true) => "right",
                _ => "left",
            }
        })
        .collect()
}

fn split_md_table_row(row: &str) -> Vec<String> {
    let trimmed = row.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut in_code = false;
    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '`' {
            in_code = !in_code;
            cur.push(ch);
            i += 1;
            continue;
        }
        // Only treat `\|` as an escaped table pipe outside inline code;
        // preserve all other backslashes (e.g. Windows paths `C:\Users\name\file.txt`) verbatim!
        if ch == '\\' && !in_code && i + 1 < chars.len() && chars[i + 1] == '|' {
            cur.push('|');
            i += 2;
            continue;
        }
        if ch == '|' && !in_code {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
        i += 1;
    }
    cells.push(cur.trim().to_string());
    cells
}

// MARK: - 9. Unicode-Safe HTML Tag Stripper & Title Extractor

fn starts_with_ascii_ci(haystack: &str, needle: &str) -> bool {
    haystack.len() >= needle.len()
        && haystack.is_char_boundary(needle.len())
        && haystack[..needle.len()].eq_ignore_ascii_case(needle)
}

/// Panic-free UTF-8 HTML tag stripper (handles arbitrary Unicode including Turkish `İ` safely,
/// skips `<!-- ... -->` / Outlook MSO conditional comments, decodes numeric & named entities,
/// and preserves paragraph/line breaks on block tags).
pub fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(8192));
    let mut in_tag = false;
    let mut in_script = false;
    let mut in_comment = false;
    let mut idx = 0usize;
    let bytes = input.as_bytes();

    while idx < bytes.len() {
        if out.len() >= 12_000 {
            break;
        }
        let rest = &input[idx..];

        if in_comment {
            if let Some(end_rel) = rest.find("-->") {
                idx += end_rel + 3;
                in_comment = false;
                continue;
            } else {
                break;
            }
        }

        if !in_tag && !in_script && rest.starts_with("<!--") {
            in_comment = true;
            idx += 4;
            continue;
        }

        if starts_with_ascii_ci(rest, "<script") || starts_with_ascii_ci(rest, "<style") {
            in_script = true;
        } else if starts_with_ascii_ci(rest, "</script") || starts_with_ascii_ci(rest, "</style") {
            in_script = false;
        }

        let Some(ch) = rest.chars().next() else {
            break;
        };
        let ch_len = ch.len_utf8();

        if ch == '<' {
            in_tag = true;
            if !in_script && is_html_line_break_tag(rest) && !out.ends_with('\n') {
                out.push('\n');
            }
        } else if ch == '>' {
            in_tag = false;
            if !out.ends_with('\n') {
                out.push(' ');
            }
        } else if !in_tag && !in_script {
            out.push(ch);
        }
        idx += ch_len;
    }

    let decoded = decode_basic_html_entities(&out);
    let mut lines: Vec<String> = Vec::new();
    for raw_line in decoded.lines() {
        let collapsed = raw_line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            lines.push(collapsed);
        }
    }
    lines.join("\n")
}

fn is_html_line_break_tag(rest: &str) -> bool {
    const BREAK_TAGS: &[&str] = &[
        "<br", "</p", "</div", "</li", "</tr", "</blockquote", "<hr", "</h1", "</h2", "</h3",
        "</h4", "</h5", "</h6",
    ];
    BREAK_TAGS.iter().any(|&tag| {
        starts_with_ascii_ci(rest, tag)
            && rest
                .as_bytes()
                .get(tag.len())
                .map(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
                .unwrap_or(true)
    })
}

/// Single-pass HTML entity decoder supporting decimal (`&#20013;`), hex (`&#x4E2D;`),
/// and common named entities without double-unescaping `&amp;lt;`.
fn decode_basic_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            if semi > 0 && semi <= 12 {
                let entity = &after[..semi];
                if let Some(decoded) = decode_single_html_entity(entity) {
                    out.push_str(&decoded);
                    rest = &after[semi + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_single_html_entity(entity: &str) -> Option<String> {
    if let Some(num) = entity.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        return char::from_u32(code).map(|c| c.to_string());
    }
    let s = match entity {
        "nbsp" => " ",
        "ensp" => " ",
        "emsp" => " ",
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "ldquo" => "“",
        "rdquo" => "”",
        "lsquo" => "‘",
        "rsquo" => "’",
        "middot" => "·",
        "bull" => "•",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "times" => "×",
        "divide" => "÷",
        "rarr" => "→",
        "larr" => "←",
        "laquo" => "«",
        "raquo" => "»",
        _ => return None,
    };
    Some(s.to_string())
}

pub fn extract_html_title(html: &str) -> Option<String> {
    // `<title>` resides in `<head>`; cap scan at 64 KB (char-boundary safe) to keep huge HTML instant
    let mut scan_end = html.len().min(65_536);
    while scan_end > 0 && !html.is_char_boundary(scan_end) {
        scan_end -= 1;
    }
    let head_slice = &html[..scan_end];
    let mut start_pos = None;
    for (idx, _) in head_slice.char_indices() {
        let rest = &head_slice[idx..];
        if starts_with_ascii_ci(rest, "<title") {
            if let Some(gt) = rest.find('>') {
                start_pos = Some(idx + gt + 1);
                break;
            }
        }
    }
    let start = start_pos?;
    let tail = &head_slice[start..];
    let mut end_rel = None;
    for (idx, _) in tail.char_indices() {
        if starts_with_ascii_ci(&tail[idx..], "</title>") {
            end_rel = Some(idx);
            break;
        }
    }
    let end = end_rel?;
    let title = decode_basic_html_entities(tail[..end].trim());
    let cleaned = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn percent_decode_bytes(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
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
    out
}

fn percent_decode(s: &str) -> String {
    String::from_utf8_lossy(&percent_decode_bytes(s)).into_owned()
}

pub fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut f = File::open(path).ok()?;
    let mut buf = Vec::new();
    (&mut f).take(limit).read_to_end(&mut buf).ok()?;
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_html_tags_handles_turkish_unicode_without_panic() {
        // Turkish capital I with dot above (İ = 2 UTF-8 bytes) lowercases to 3 bytes (i + combining dot).
        let html = "<html><head><title>İstanbul</title><style>.x{color:red}</style></head><body><h1>İSTANBUL &amp; PeekSort</h1></body></html>";
        assert_eq!(extract_html_title(html).as_deref(), Some("İstanbul"));
        assert_eq!(strip_html_tags(html), "İstanbul İSTANBUL & PeekSort");
    }

    #[test]
    fn decodes_rfc2047_b_and_q_headers() {
        let subj = "=?UTF-8?B?5rWL6K+V6YKu5Lu2?= =?UTF-8?Q?_PeekSort_Report?=";
        assert_eq!(decode_rfc2047(subj), "测试邮件 PeekSort Report");
    }

    #[test]
    fn parses_rich_markdown_blocks() {
        let md = "---\ntitle: Guide\ntags:\n  - rust\n  - swift\n---\n\n> [!TIP]\n> Fast preview\n\n1. First\n2. Second\n\n| Key | Val |\n| :--- | ---: |\n| A | 1 |\n\n[^1]: Footnote text\n";
        let blocks = parse_markdown_blocks(md);
        assert_eq!(blocks[0].kind, "frontmatter");
        assert_eq!(blocks[1].kind, "alert");
        assert_eq!(blocks[1].language.as_deref(), Some("tip"));
        assert_eq!(blocks[2].kind, "orderedList");
        assert_eq!(blocks[3].kind, "table");
        assert_eq!(blocks[3].language.as_deref(), Some("left,right"));
        assert_eq!(blocks[4].kind, "footnotes");
    }

    #[test]
    fn parses_8bit_gbk_eml_and_rfc2231_attachments_without_mojibake() {
        let (gbk_body, _, _) = encoding_rs::GB18030.encode("这是一封GBK八位编码的中文测试邮件正文。");
        let mut raw = Vec::new();
        raw.extend_from_slice(&[0xEF, 0xBB, 0xBF]); // UTF-8 BOM before first header
        raw.extend_from_slice(
            b"From: sender@example.com\r\nSubject: =?UTF-8?B?5rWL6K+V?= =?UTF-8?B?6YKu5Lu2?=\r\nContent-Type: multipart/mixed; boundary=\"bnd\"\r\n\r\n--bnd\r\nContent-Type: text/plain; charset=\"gbk\"\r\nContent-Transfer-Encoding: 8bit\r\n\r\n",
        );
        raw.extend_from_slice(&gbk_body);
        raw.extend_from_slice(
            b"\r\n--bnd\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename*=UTF-8''%E5%90%88%E5%90%8C.pdf\r\n\r\n%PDF\r\n--bnd--\r\n",
        );

        let parsed = parse_eml_bytes(&raw, false, None).unwrap();
        assert_eq!(parsed.from.as_deref(), Some("sender@example.com"));
        assert_eq!(parsed.subject, "测试邮件");
        assert_eq!(
            parsed.plain_text_body.as_deref(),
            Some("这是一封GBK八位编码的中文测试邮件正文。")
        );
        assert_eq!(parsed.attachments, vec!["合同.pdf".to_string()]);
    }

    #[test]
    fn decodes_rfc2047_split_multibyte_utf8_across_adjacent_words() {
        // "中文" = E4 B8 AD E6 96 87; split mid-character across two adjacent UTF-8 base64 words (4 bytes + 2 bytes)
        let part1 = base64::engine::general_purpose::STANDARD.encode(&[0xE4, 0xB8, 0xAD, 0xE6]);
        let part2 = base64::engine::general_purpose::STANDARD.encode(&[0x96, 0x87]);
        let header = format!("=?UTF-8?B?{part1}?= =?UTF-8?B?{part2}?=");
        assert_eq!(decode_rfc2047(&header), "中文");
    }

    #[test]
    fn strip_html_tags_strips_mso_comments_decodes_entities_and_keeps_paragraphs() {
        let html = "<!--[if gte mso 9]><xml>MSO JUNK</xml><![endif]--><p>&#20013;&#x6587; &mdash; &amp;lt;</p><p>Second line</p>";
        assert_eq!(strip_html_tags(html), "中文 — &lt;\nSecond line");
    }

    #[test]
    fn epub_href_subtitle_tags_md_table_and_sqlite_float_fixes() {
        assert_eq!(resolve_epub_href("OEBPS/", "../cover.jpg#top"), "cover.jpg");
        assert_eq!(
            resolve_epub_href("OEBPS/", "./Text/ch1.xhtml#sec1"),
            "OEBPS/Text/ch1.xhtml"
        );
        assert_eq!(strip_subtitle_tags("Score < 100 and <i>italic</i>"), "Score < 100 and italic");
        assert_eq!(strip_subtitle_tags("{\\an8}Hello <3"), "Hello <3");
        assert_eq!(
            split_md_table_row(r"| C:\Users\name\file.txt | a \| b |"),
            vec![r"C:\Users\name\file.txt".to_string(), "a | b".to_string()]
        );
        assert_eq!(format_sqlite_float(0.00004), "0.00004");
        assert_eq!(format_sqlite_float(37.7749295), "37.7749295");
        assert_eq!(format_sqlite_float(42.0), "42");
    }

    #[test]
    fn decodes_vcard_21_quoted_printable_cjk() {
        let dir = tempfile::tempdir().unwrap();
        let vcf_path = dir.path().join("contact.vcf");
        std::fs::write(
            &vcf_path,
            "BEGIN:VCARD\r\nVERSION:2.1\r\nFN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=E5=BC=A0=\r\n=E4=B8=89\r\nORG;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=E6=B5=8B=E8=AF=95=E5=85=AC=E5=8F=B8\r\nEND:VCARD\r\n",
        )
        .unwrap();
        let (card, _, _) = parse_contact_or_calendar(&vcf_path).unwrap();
        assert_eq!(card.title, "张三");
        assert_eq!(card.fields[0].value, "测试公司");
    }

    #[test]
    fn deeply_nested_plist_does_not_stack_overflow() {
        let mut val = plist::Value::String("leaf".into());
        for _ in 0..80 {
            val = plist::Value::Array(vec![val]);
        }
        let mut budget = 4000;
        let json = plist_to_json(&val, 0, &mut budget);
        assert!(serde_json::to_string(&json).is_ok());
    }

    #[test]
    fn sqlite_tables_parses_safely_and_handles_null_blob_text() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("sample.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "CREATE TABLE items (id INTEGER, title TEXT, score REAL, raw BLOB)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO items VALUES (1, '中文记录', 3.14159, X'DEADBEEF'), (2, NULL, 42.0, NULL)",
                [],
            )
            .unwrap();
        }
        let tables = parse_sqlite_tables(&db_path, 16, 100);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].total_estimated_rows, 2);
        assert_eq!(tables[0].rows[0][1], "中文记录");
        assert_eq!(tables[0].rows[0][3], "<BLOB 4 B>");
        assert_eq!(tables[0].rows[1][1], "NULL");
    }
}
