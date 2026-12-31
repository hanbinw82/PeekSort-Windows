use crate::byte_source::{ByteSource, ByteSourceError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Hard read cap for `.torrent` Bencode inspection (2 MiB).
pub const TORRENT_MAX_READ_BYTES: usize = 2 * 1024 * 1024;
const MAX_BENCODE_DEPTH: usize = 64;
const MAX_TOP_FILES: usize = 100;
const MAX_TRACKERS: usize = 16;

/// Single file entry inside a BitTorrent metainfo file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentFileEntry {
    pub path: String,
    pub size_bytes: u64,
}

/// Parsed BitTorrent metainfo summary.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentInspection {
    pub name: String,
    pub total_bytes: u64,
    pub file_count: usize,
    pub is_multi_file: bool,
    pub announce: Option<String>,
    pub announce_list: Vec<String>,
    pub comment: Option<String>,
    pub created_by: Option<String>,
    pub creation_date: Option<i64>,
    pub piece_length: Option<u64>,
    pub piece_count: Option<usize>,
    pub is_private: bool,
    pub top_files: Vec<TorrentFileEntry>,
}

/// Parses a BitTorrent `.torrent` Bencode file in pure Rust with bounded memory.
pub fn inspect_torrent(
    source: &dyn ByteSource,
) -> Result<Option<TorrentInspection>, ByteSourceError> {
    if source.is_empty() || source.len() > TORRENT_MAX_READ_BYTES as u64 {
        // Still allow inspecting prefix if it's slightly over? No, valid torrents > 2MB
        // are extremely rare, and reading partial bencode would truncate trailing keys.
        if source.is_empty() {
            return Ok(None);
        }
        return Ok(None);
    }

    let raw = source.read_head(TORRENT_MAX_READ_BYTES)?;
    if raw.first() != Some(&b'd') {
        return Ok(None);
    }

    let mut parser = BencodeParser::new(&raw);
    let Some(BValue::Dict(root)) = parser.parse_value(0) else {
        return Ok(None);
    };

    let Some(BValue::Dict(info)) = root.get(b"info".as_slice()) else {
        return Ok(None);
    };

    let name = dict_str(info, b"name.utf-8")
        .or_else(|| dict_str(info, b"name"))
        .unwrap_or_else(|| "Untitled Torrent".to_owned());

    let announce = dict_str(&root, b"announce");
    let mut announce_list = Vec::new();
    if let Some(BValue::List(tiers)) = root.get(b"announce-list".as_slice()) {
        for tier in tiers {
            if let BValue::List(urls) = tier {
                for u in urls {
                    if announce_list.len() >= MAX_TRACKERS {
                        break;
                    }
                    if let Some(s) = u.as_string() {
                        if !announce_list.contains(&s) {
                            announce_list.push(s);
                        }
                    }
                }
            }
        }
    }

    let comment = dict_str(&root, b"comment.utf-8").or_else(|| dict_str(&root, b"comment"));
    let created_by = dict_str(&root, b"created by");
    let creation_date = dict_int(&root, b"creation date");
    let piece_length = dict_int(info, b"piece length").and_then(|v| u64::try_from(v).ok());
    let piece_count = info.get(b"pieces".as_slice()).and_then(|v| match v {
        BValue::Bytes(b) => Some(b.len() / 20),
        BValue::SkippedBytes(len) => Some(*len / 20),
        _ => None,
    });
    let is_private = dict_int(info, b"private") == Some(1);

    let mut top_files = Vec::new();
    let (total_bytes, file_count, is_multi_file) =
        if let Some(BValue::List(files)) = info.get(b"files".as_slice()) {
            let mut total = 0u64;
            let mut count = 0usize;
            for entry in files {
                if let BValue::Dict(fdict) = entry {
                    let size = dict_int(fdict, b"length")
                        .and_then(|v| u64::try_from(v).ok())
                        .unwrap_or(0);
                    total = total.saturating_add(size);
                    count += 1;
                    if top_files.len() < MAX_TOP_FILES {
                        let path_list = fdict
                            .get(b"path.utf-8".as_slice())
                            .or_else(|| fdict.get(b"path".as_slice()));
                        let path = match path_list {
                            Some(BValue::List(parts)) => parts
                                .iter()
                                .filter_map(BValue::as_string)
                                .collect::<Vec<_>>()
                                .join("/"),
                            _ => format!("file_{count}"),
                        };
                        top_files.push(TorrentFileEntry {
                            path,
                            size_bytes: size,
                        });
                    }
                }
            }
            (total, count, true)
        } else {
            let single_len = dict_int(info, b"length")
                .and_then(|v| u64::try_from(v).ok())
                .unwrap_or(0);
            top_files.push(TorrentFileEntry {
                path: name.clone(),
                size_bytes: single_len,
            });
            (single_len, 1, false)
        };

    Ok(Some(TorrentInspection {
        name,
        total_bytes,
        file_count,
        is_multi_file,
        announce,
        announce_list,
        comment,
        created_by,
        creation_date,
        piece_length,
        piece_count,
        is_private,
        top_files,
    }))
}

#[derive(Debug)]
enum BValue {
    Int(i64),
    Bytes(Vec<u8>),
    /// For huge binary blobs like `pieces`, store only byte length instead of copying.
    SkippedBytes(usize),
    List(Vec<BValue>),
    Dict(BTreeMap<Vec<u8>, BValue>),
}

impl BValue {
    fn as_string(&self) -> Option<String> {
        match self {
            Self::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }
}

fn dict_str(dict: &BTreeMap<Vec<u8>, BValue>, key: &[u8]) -> Option<String> {
    dict.get(key).and_then(BValue::as_string)
}

fn dict_int(dict: &BTreeMap<Vec<u8>, BValue>, key: &[u8]) -> Option<i64> {
    match dict.get(key) {
        Some(BValue::Int(v)) => Some(*v),
        _ => None,
    }
}

struct BencodeParser<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BencodeParser<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Option<BValue> {
        if depth > MAX_BENCODE_DEPTH {
            return None;
        }
        match self.peek()? {
            b'i' => self.parse_int().map(BValue::Int),
            b'l' => self.parse_list(depth + 1).map(BValue::List),
            b'd' => self.parse_dict(depth + 1).map(BValue::Dict),
            b'0'..=b'9' => self.parse_bytes(false),
            _ => None,
        }
    }

    fn parse_int(&mut self) -> Option<i64> {
        if self.peek() != Some(b'i') {
            return None;
        }
        self.pos += 1;
        let end = memchr::memchr(b'e', &self.data[self.pos..])?;
        let s = std::str::from_utf8(&self.data[self.pos..self.pos + end]).ok()?;
        let val = s.parse::<i64>().ok()?;
        self.pos += end + 1;
        Some(val)
    }

    fn parse_bytes(&mut self, skip_large_blob: bool) -> Option<BValue> {
        let colon = memchr::memchr(b':', &self.data[self.pos..])?;
        let len_str = std::str::from_utf8(&self.data[self.pos..self.pos + colon]).ok()?;
        let len = len_str.parse::<usize>().ok()?;
        self.pos += colon + 1;
        if self.pos.checked_add(len)? > self.data.len() {
            return None;
        }
        let slice = &self.data[self.pos..self.pos + len];
        self.pos += len;
        if skip_large_blob {
            Some(BValue::SkippedBytes(len))
        } else {
            Some(BValue::Bytes(slice.to_vec()))
        }
    }

    fn parse_list(&mut self, depth: usize) -> Option<Vec<BValue>> {
        self.pos += 1; // skip 'l'
        let mut items = Vec::new();
        while self.peek()? != b'e' {
            items.push(self.parse_value(depth)?);
        }
        self.pos += 1; // skip 'e'
        Some(items)
    }

    fn parse_dict(&mut self, depth: usize) -> Option<BTreeMap<Vec<u8>, BValue>> {
        self.pos += 1; // skip 'd'
        let mut map = BTreeMap::new();
        while self.peek()? != b'e' {
            let BValue::Bytes(key) = self.parse_bytes(false)? else {
                return None;
            };
            let is_pieces = key.as_slice() == b"pieces";
            let val = if is_pieces && matches!(self.peek(), Some(b'0'..=b'9')) {
                self.parse_bytes(true)?
            } else {
                self.parse_value(depth)?
            };
            map.insert(key, val);
        }
        self.pos += 1; // skip 'e'
        Some(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byte_source::MemoryByteSource;

    fn bstr(s: &[u8]) -> Vec<u8> {
        let mut out = format!("{}:", s.len()).into_bytes();
        out.extend_from_slice(s);
        out
    }

    #[test]
    fn parses_multi_file_torrent() {
        let mut raw = Vec::new();
        raw.push(b'd');
        raw.extend(bstr(b"announce"));
        raw.extend(bstr(b"https://tracker.example.org/announce"));
        raw.extend(bstr(b"comment"));
        raw.extend(bstr(b"Ubuntu ISO bundle"));
        raw.extend(bstr(b"created by"));
        raw.extend(bstr(b"PeekSortTest/1.0"));
        raw.extend(bstr(b"creation date"));
        raw.extend(b"i1735689600e");
        raw.extend(bstr(b"info"));
        raw.push(b'd');
        raw.extend(bstr(b"files"));
        raw.push(b'l');
        // file 1
        raw.push(b'd');
        raw.extend(bstr(b"length"));
        raw.extend(b"i1048576e");
        raw.extend(bstr(b"path"));
        raw.push(b'l');
        raw.extend(bstr(b"docs"));
        raw.extend(bstr(b"README.md"));
        raw.push(b'e');
        raw.push(b'e');
        // file 2
        raw.push(b'd');
        raw.extend(bstr(b"length"));
        raw.extend(b"i2097152e");
        raw.extend(bstr(b"path"));
        raw.push(b'l');
        raw.extend(bstr(b"ubuntu.iso"));
        raw.push(b'e');
        raw.push(b'e');
        raw.push(b'e'); // end files
        raw.extend(bstr(b"name"));
        raw.extend(bstr(b"ubuntu-24.04"));
        raw.extend(bstr(b"piece length"));
        raw.extend(b"i262144e");
        raw.extend(bstr(b"pieces"));
        raw.extend(bstr(&[0xAA; 60])); // 3 pieces
        raw.push(b'e'); // end info
        raw.push(b'e'); // end root

        let src = MemoryByteSource::from_vec(raw);
        let parsed = inspect_torrent(&src).unwrap().expect("valid torrent");
        assert_eq!(parsed.name, "ubuntu-24.04");
        assert_eq!(parsed.total_bytes, 1048576 + 2097152);
        assert_eq!(parsed.file_count, 2);
        assert!(parsed.is_multi_file);
        assert_eq!(
            parsed.announce.as_deref(),
            Some("https://tracker.example.org/announce")
        );
        assert_eq!(parsed.comment.as_deref(), Some("Ubuntu ISO bundle"));
        assert_eq!(parsed.creation_date, Some(1735689600));
        assert_eq!(parsed.piece_count, Some(3));
        assert_eq!(parsed.top_files[0].path, "docs/README.md");
        assert_eq!(parsed.top_files[1].path, "ubuntu.iso");
    }
}
