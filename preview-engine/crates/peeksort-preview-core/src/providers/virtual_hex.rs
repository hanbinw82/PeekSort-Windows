use crate::byte_source::{ByteSource, ByteSourceError};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Default virtual hex viewport size (4 KiB).
pub const DEFAULT_HEX_WINDOW_BYTES: usize = 4096;
/// Hard safety cap on a single virtual hex viewport read (64 KiB).
pub const MAX_HEX_WINDOW_BYTES: usize = 64 * 1024;
/// Default bytes rendered per hex row.
pub const DEFAULT_HEX_BYTES_PER_ROW: u32 = 16;
/// Minimum/maximum allowed bytes per row.
pub const MIN_HEX_BYTES_PER_ROW: u32 = 8;
pub const MAX_HEX_BYTES_PER_ROW: u32 = 32;
/// Maximum extracted printable ASCII strings returned per window.
const MAX_EXTRACTED_STRINGS: usize = 64;
/// Minimum printable ASCII run length to qualify as an extracted string.
const MIN_STRING_RUN_LEN: usize = 4;
/// Maximum length per extracted string entry.
const MAX_SINGLE_STRING_LEN: usize = 128;

/// A single formatted hex + ASCII row in a virtual hex viewport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HexRow {
    pub offset: u64,
    pub hex: String,
    pub ascii: String,
}

/// O(1) bounded hex + Shannon entropy + readable strings viewport (ARCHITECTURE.md Phase 4).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualHexWindow {
    pub file_size_bytes: u64,
    pub requested_offset: u64,
    pub actual_start_offset: u64,
    pub bytes_read: usize,
    pub bytes_per_row: u32,
    pub prev_offset: u64,
    pub next_offset: u64,
    pub has_more_before: bool,
    pub has_more_after: bool,
    pub progress_ratio: f64,
    pub shannon_entropy: f64,
    pub rows: Vec<HexRow>,
    pub extracted_strings: Vec<String>,
}

/// Stateless O(1) 10GB-safe virtual hex & printable strings inspector.
pub struct VirtualHexInspector;

impl VirtualHexInspector {
    /// Reads a bounded hex window from `source` at `byte_offset`, aligning down to
    /// `bytes_per_row` for crisp columnar display, computing Shannon entropy (`0.0..=8.0`),
    /// and extracting printable ASCII runs (`>= 4` chars, capped at 64).
    pub fn read_window(
        source: &dyn ByteSource,
        byte_offset: u64,
        max_bytes: usize,
        bytes_per_row: u32,
    ) -> Result<VirtualHexWindow, ByteSourceError> {
        let file_size_bytes = source.len();
        let row_width = if bytes_per_row == 0 {
            DEFAULT_HEX_BYTES_PER_ROW
        } else {
            bytes_per_row.clamp(MIN_HEX_BYTES_PER_ROW, MAX_HEX_BYTES_PER_ROW)
        };
        let window_bytes = if max_bytes == 0 {
            DEFAULT_HEX_WINDOW_BYTES
        } else {
            max_bytes.clamp(row_width as usize, MAX_HEX_WINDOW_BYTES)
        };

        if file_size_bytes == 0 {
            return Ok(VirtualHexWindow {
                file_size_bytes: 0,
                requested_offset: byte_offset,
                actual_start_offset: 0,
                bytes_read: 0,
                bytes_per_row: row_width,
                prev_offset: 0,
                next_offset: 0,
                has_more_before: false,
                has_more_after: false,
                progress_ratio: 0.0,
                shannon_entropy: 0.0,
                rows: Vec::new(),
                extracted_strings: Vec::new(),
            });
        }

        let row_u64 = row_width as u64;
        // Clamp requested offset inside file (if at/beyond EOF, show the last row-aligned page).
        let clamped_offset = if byte_offset >= file_size_bytes {
            file_size_bytes.saturating_sub(window_bytes as u64)
        } else {
            byte_offset
        };
        let actual_start_offset = (clamped_offset / row_u64) * row_u64;

        let data = source.read_vec_at(actual_start_offset, window_bytes)?;
        let bytes_read = data.len();
        let next_offset = actual_start_offset.saturating_add(bytes_read as u64);
        let has_more_before = actual_start_offset > 0;
        let has_more_after = next_offset < file_size_bytes;
        let prev_offset = if has_more_before {
            actual_start_offset.saturating_sub(window_bytes as u64)
        } else {
            0
        };
        let progress_ratio = if !has_more_after && has_more_before {
            1.0
        } else if !has_more_before {
            0.0
        } else {
            ((actual_start_offset as f64) / (file_size_bytes as f64)).clamp(0.0, 1.0)
        };

        let shannon_entropy = compute_shannon_entropy(&data);
        let rows = format_hex_rows(actual_start_offset, &data, row_width as usize);
        let extracted_strings = extract_printable_strings(&data);

        Ok(VirtualHexWindow {
            file_size_bytes,
            requested_offset: byte_offset,
            actual_start_offset,
            bytes_read,
            bytes_per_row: row_width,
            prev_offset,
            next_offset,
            has_more_before,
            has_more_after,
            progress_ratio,
            shannon_entropy,
            rows,
            extracted_strings,
        })
    }
}

fn compute_shannon_entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0u32; 256];
    for &b in data {
        counts[b as usize] += 1;
    }
    let total = data.len() as f64;
    let mut entropy = 0.0f64;
    for &c in &counts {
        if c > 0 {
            let p = (c as f64) / total;
            entropy -= p * p.log2();
        }
    }
    // Round to 3 decimal places for clean tabular display while staying in 0.0..=8.0.
    (entropy.clamp(0.0, 8.0) * 1000.0).round() / 1000.0
}

fn format_hex_rows(start_offset: u64, data: &[u8], row_width: usize) -> Vec<HexRow> {
    let mut rows = Vec::with_capacity(data.len().div_ceil(row_width));
    let half = row_width / 2;

    for (chunk_idx, chunk) in data.chunks(row_width).enumerate() {
        let row_offset = start_offset + (chunk_idx * row_width) as u64;
        let mut hex = String::with_capacity(row_width * 3 + 1);
        let mut ascii = String::with_capacity(row_width);

        for (i, &b) in chunk.iter().enumerate() {
            if i > 0 {
                hex.push(' ');
                if i == half {
                    hex.push(' ');
                }
            }
            const HEX_DIGITS: &[u8; 16] = b"0123456789ABCDEF";
            hex.push(HEX_DIGITS[(b >> 4) as usize] as char);
            hex.push(HEX_DIGITS[(b & 0x0F) as usize] as char);

            if (0x20..=0x7E).contains(&b) {
                ascii.push(b as char);
            } else {
                ascii.push('.');
            }
        }

        rows.push(HexRow {
            offset: row_offset,
            hex,
            ascii,
        });
    }
    rows
}

fn extract_printable_strings(data: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut run_start: Option<usize> = None;

    for (i, &b) in data.iter().enumerate() {
        let printable = (0x20..=0x7E).contains(&b);
        if printable {
            if run_start.is_none() {
                run_start = Some(i);
            }
        } else if let Some(start) = run_start.take() {
            push_string_run(&data[start..i], &mut out, &mut seen);
            if out.len() >= MAX_EXTRACTED_STRINGS {
                return out;
            }
        }
    }

    if let Some(start) = run_start {
        push_string_run(&data[start..], &mut out, &mut seen);
    }

    out
}

fn push_string_run(slice: &[u8], out: &mut Vec<String>, seen: &mut HashSet<String>) {
    if slice.len() < MIN_STRING_RUN_LEN || out.len() >= MAX_EXTRACTED_STRINGS {
        return;
    }
    let trimmed = std::str::from_utf8(slice).unwrap_or_default().trim();
    if trimmed.len() < MIN_STRING_RUN_LEN {
        return;
    }
    let entry = if trimmed.len() > MAX_SINGLE_STRING_LEN {
        format!("{}…", &trimmed[..MAX_SINGLE_STRING_LEN])
    } else {
        trimmed.to_owned()
    };
    if seen.insert(entry.clone()) {
        out.push(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byte_source::MemoryByteSource;

    #[test]
    fn computes_entropy_rows_and_strings_accurately() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
        raw.extend_from_slice(b"\x00\x00PeekSortBinaryMarker\x00\x01\x02");
        raw.extend_from_slice(b"SecondReadableString\x00");
        let src = MemoryByteSource::from_vec(raw);

        let win = VirtualHexInspector::read_window(&src, 0, 4096, 16).unwrap();
        assert_eq!(win.actual_start_offset, 0);
        assert_eq!(win.bytes_per_row, 16);
        assert!(!win.has_more_before);
        assert!(!win.has_more_after);
        assert!(win.shannon_entropy > 3.0 && win.shannon_entropy <= 8.0);
        assert!(!win.rows.is_empty());
        assert!(win.rows[0].hex.starts_with("89 50 4E 47"));
        assert!(win
            .extracted_strings
            .iter()
            .any(|s| s == "PeekSortBinaryMarker"));
        assert!(win
            .extracted_strings
            .iter()
            .any(|s| s == "SecondReadableString"));

        // Zero-entropy uniform buffer yields exactly 0.0
        let zeros = MemoryByteSource::from_vec(vec![0u8; 256]);
        let zwin = VirtualHexInspector::read_window(&zeros, 0, 256, 16).unwrap();
        assert_eq!(zwin.shannon_entropy, 0.0);

        // Uniform 0..=255 buffer yields maximal entropy 8.0
        let all_bytes: Vec<u8> = (0u8..=255).collect();
        let full = MemoryByteSource::from_vec(all_bytes);
        let fwin = VirtualHexInspector::read_window(&full, 0, 256, 16).unwrap();
        assert_eq!(fwin.shannon_entropy, 8.0);
    }
}
