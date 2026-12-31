use crate::byte_source::{ByteSource, ByteSourceError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Hard O(1) read cap for GGUF header inspection (64 KiB).
pub const GGUF_HEADER_READ_LIMIT: usize = 64 * 1024;
const MAX_KV_PREVIEW_ENTRIES: usize = 24;

/// Parsed O(1) summary of a GGUF model file header.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GgufInspection {
    pub version: u32,
    pub tensor_count: u64,
    pub kv_count: u64,
    pub parsed_kv_count: usize,
    pub architecture: Option<String>,
    pub name: Option<String>,
    pub author: Option<String>,
    pub organization: Option<String>,
    pub size_label: Option<String>,
    pub file_type_id: Option<u32>,
    pub quantization: Option<String>,
    pub quantization_version: Option<u32>,
    pub context_length: Option<u64>,
    pub embedding_length: Option<u64>,
    pub block_count: Option<u64>,
    pub attention_head_count: Option<u64>,
    pub parameter_hint: Option<String>,
    pub file_size_bytes: u64,
    pub metadata_truncated: bool,
    pub metadata: BTreeMap<String, String>,
}

/// Inspects a GGUF binary header strictly within the first 64 KiB.
pub fn inspect_gguf(source: &dyn ByteSource) -> Result<Option<GgufInspection>, ByteSourceError> {
    if source.len() < 24 {
        return Ok(None);
    }
    let buf = source.read_head(GGUF_HEADER_READ_LIMIT)?;
    if buf.len() < 16 || &buf[0..4] != b"GGUF" {
        return Ok(None);
    }

    let mut cur = Cursor::new(&buf);
    cur.skip(4);
    let Some(version) = cur.read_u32() else {
        return Ok(None);
    };
    if version == 0 || version > 10 {
        return Ok(None);
    }

    let (tensor_count, kv_count) = if version == 1 {
        let Some(tc) = cur.read_u32() else {
            return Ok(None);
        };
        let Some(kc) = cur.read_u32() else {
            return Ok(None);
        };
        (tc as u64, kc as u64)
    } else {
        let Some(tc) = cur.read_u64() else {
            return Ok(None);
        };
        let Some(kc) = cur.read_u64() else {
            return Ok(None);
        };
        (tc, kc)
    };

    let mut architecture: Option<String> = None;
    let mut name: Option<String> = None;
    let mut author: Option<String> = None;
    let mut organization: Option<String> = None;
    let mut size_label: Option<String> = None;
    let mut file_type_id: Option<u32> = None;
    let mut quantization_version: Option<u32> = None;
    let mut context_length: Option<u64> = None;
    let mut embedding_length: Option<u64> = None;
    let mut block_count: Option<u64> = None;
    let mut attention_head_count: Option<u64> = None;
    let mut metadata = BTreeMap::new();
    let mut parsed_kv_count = 0usize;
    let mut metadata_truncated = false;

    let max_to_parse = kv_count.min(2048);
    for _ in 0..max_to_parse {
        let Some(key) = cur.read_gguf_string(version) else {
            metadata_truncated = true;
            break;
        };
        let Some(value_type) = cur.read_u32() else {
            metadata_truncated = true;
            break;
        };
        let Some(val) = cur.read_gguf_value(version, value_type) else {
            metadata_truncated = true;
            break;
        };

        parsed_kv_count += 1;

        match key.as_str() {
            "general.architecture" => architecture = val.as_string(),
            "general.name" => name = val.as_string(),
            "general.author" => author = val.as_string(),
            "general.organization" => organization = val.as_string(),
            "general.size_label" => size_label = val.as_string(),
            "general.file_type" => file_type_id = val.as_u64().map(|v| v as u32),
            "general.quantization_version" => quantization_version = val.as_u64().map(|v| v as u32),
            _ => {
                if key.ends_with(".context_length") {
                    context_length = val.as_u64();
                } else if key.ends_with(".embedding_length") {
                    embedding_length = val.as_u64();
                } else if key.ends_with(".block_count") {
                    block_count = val.as_u64();
                } else if key.ends_with(".attention.head_count") {
                    attention_head_count = val.as_u64();
                }
            }
        }

        if metadata.len() < MAX_KV_PREVIEW_ENTRIES && !key.starts_with("tokenizer.ggml.tokens") {
            if let Some(display) = val.to_display() {
                metadata.insert(key, display);
            }
        }
    }

    if (parsed_kv_count as u64) < kv_count {
        metadata_truncated = true;
    }

    let quantization = file_type_id.map(gguf_file_type_name);
    let parameter_hint = size_label
        .clone()
        .or_else(|| estimate_parameter_hint(source.len(), file_type_id));

    Ok(Some(GgufInspection {
        version,
        tensor_count,
        kv_count,
        parsed_kv_count,
        architecture,
        name,
        author,
        organization,
        size_label,
        file_type_id,
        quantization,
        quantization_version,
        context_length,
        embedding_length,
        block_count,
        attention_head_count,
        parameter_hint,
        file_size_bytes: source.len(),
        metadata_truncated,
        metadata,
    }))
}

enum GgufValue {
    UInt(u64),
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Array { elem_type: u32, count: u64 },
}

impl GgufValue {
    fn as_string(&self) -> Option<String> {
        match self {
            Self::Str(s) => Some(s.clone()),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::UInt(v) => Some(*v),
            Self::Int(v) if *v >= 0 => Some(*v as u64),
            _ => None,
        }
    }

    fn to_display(&self) -> Option<String> {
        match self {
            Self::UInt(v) => Some(v.to_string()),
            Self::Int(v) => Some(v.to_string()),
            Self::Float(v) => Some(format!("{v:.4}")),
            Self::Bool(b) => Some(b.to_string()),
            Self::Str(s) => {
                if s.len() > 160 {
                    let mut truncated = s.chars().take(160).collect::<String>();
                    truncated.push('…');
                    Some(truncated)
                } else {
                    Some(s.clone())
                }
            }
            Self::Array { elem_type, count } => Some(format!("[array(type={elem_type}, len={count})]")),
        }
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn skip(&mut self, n: usize) -> bool {
        if n > self.remaining() {
            return false;
        }
        self.pos += n;
        true
    }

    fn read_bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        if n > self.remaining() {
            return None;
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Some(slice)
    }

    fn read_u8(&mut self) -> Option<u8> {
        self.read_bytes(1).map(|b| b[0])
    }

    fn read_u16(&mut self) -> Option<u16> {
        self.read_bytes(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Option<u32> {
        self.read_bytes(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Option<u64> {
        self.read_bytes(8).map(|b| {
            u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
        })
    }

    fn read_len(&mut self, version: u32) -> Option<u64> {
        if version == 1 {
            self.read_u32().map(|v| v as u64)
        } else {
            self.read_u64()
        }
    }

    fn read_gguf_string(&mut self, version: u32) -> Option<String> {
        let len = self.read_len(version)?;
        if len > self.remaining() as u64 || len > 16 * 1024 {
            return None;
        }
        let bytes = self.read_bytes(len as usize)?;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_gguf_value(&mut self, version: u32, value_type: u32) -> Option<GgufValue> {
        match value_type {
            0 => Some(GgufValue::UInt(self.read_u8()? as u64)),
            1 => Some(GgufValue::Int(self.read_u8()? as i8 as i64)),
            2 => Some(GgufValue::UInt(self.read_u16()? as u64)),
            3 => Some(GgufValue::Int(self.read_u16()? as i16 as i64)),
            4 => Some(GgufValue::UInt(self.read_u32()? as u64)),
            5 => Some(GgufValue::Int(self.read_u32()? as i32 as i64)),
            6 => Some(GgufValue::Float(f32::from_bits(self.read_u32()?) as f64)),
            7 => Some(GgufValue::Bool(self.read_u8()? != 0)),
            8 => Some(GgufValue::Str(self.read_gguf_string(version)?)),
            9 => {
                let elem_type = self.read_u32()?;
                let count = self.read_len(version)?;
                if let Some(fixed_size) = gguf_scalar_size(elem_type) {
                    let skip_bytes = count.checked_mul(fixed_size as u64)?;
                    if skip_bytes > self.remaining() as u64 {
                        return None;
                    }
                    self.skip(skip_bytes as usize);
                } else {
                    // Variable-length array (e.g. strings / nested arrays): cap traversal inside 64KB buffer.
                    if count > 4096 {
                        return None;
                    }
                    for _ in 0..count {
                        self.read_gguf_value(version, elem_type)?;
                    }
                }
                Some(GgufValue::Array { elem_type, count })
            }
            10 => Some(GgufValue::UInt(self.read_u64()?)),
            11 => Some(GgufValue::Int(self.read_u64()? as i64)),
            12 => Some(GgufValue::Float(f64::from_bits(self.read_u64()?))),
            _ => None,
        }
    }
}

fn gguf_scalar_size(value_type: u32) -> Option<usize> {
    match value_type {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4 | 5 | 6 => Some(4),
        10 | 11 | 12 => Some(8),
        _ => None,
    }
}

/// Maps GGUF `general.file_type` enum IDs to standard llama.cpp quantization labels.
pub fn gguf_file_type_name(id: u32) -> String {
    match id {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        36 => "TQ1_0",
        37 => "TQ2_0",
        _ => return format!("TYPE_{id}"),
    }
    .to_owned()
}

fn estimate_parameter_hint(file_size_bytes: u64, file_type_id: Option<u32>) -> Option<String> {
    if file_size_bytes < 10 * 1024 * 1024 {
        return None;
    }
    let bpw: f64 = match file_type_id {
        Some(0) => 32.0,
        Some(1) | Some(32) => 16.0,
        Some(7) => 8.5,
        Some(18) => 6.6,
        Some(8) | Some(9) | Some(16) | Some(17) => 5.6,
        Some(2) | Some(3) | Some(14) | Some(15) | Some(25) | Some(30) => 4.6,
        Some(11..=13) | Some(22) | Some(23) | Some(26) | Some(27) => 3.5,
        Some(10) | Some(19..=21) | Some(28) | Some(29) => 2.6,
        Some(24) | Some(31) | Some(36) => 1.8,
        _ => 4.8,
    };
    let params = (file_size_bytes as f64 * 8.0) / bpw;
    if params >= 1e9 {
        Some(format!("~{:.1}B", params / 1e9))
    } else if params >= 1e6 {
        Some(format!("~{:.0}M", params / 1e6))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byte_source::MemoryByteSource;

    fn push_gguf_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    #[test]
    fn parses_synthetic_gguf_v3_header() {
        let mut data = Vec::new();
        data.extend_from_slice(b"GGUF");
        data.extend_from_slice(&3u32.to_le_bytes()); // version 3
        data.extend_from_slice(&291u64.to_le_bytes()); // tensor_count
        data.extend_from_slice(&5u64.to_le_bytes()); // kv_count

        // 1: general.architecture = "llama"
        push_gguf_str(&mut data, "general.architecture");
        data.extend_from_slice(&8u32.to_le_bytes());
        push_gguf_str(&mut data, "llama");

        // 2: general.name = "Llama-3.1-8B-Instruct"
        push_gguf_str(&mut data, "general.name");
        data.extend_from_slice(&8u32.to_le_bytes());
        push_gguf_str(&mut data, "Llama-3.1-8B-Instruct");

        // 3: general.file_type = 15 (Q4_K_M)
        push_gguf_str(&mut data, "general.file_type");
        data.extend_from_slice(&4u32.to_le_bytes());
        data.extend_from_slice(&15u32.to_le_bytes());

        // 4: general.size_label = "8B"
        push_gguf_str(&mut data, "general.size_label");
        data.extend_from_slice(&8u32.to_le_bytes());
        push_gguf_str(&mut data, "8B");

        // 5: llama.context_length = 131072
        push_gguf_str(&mut data, "llama.context_length");
        data.extend_from_slice(&4u32.to_le_bytes());
        data.extend_from_slice(&131072u32.to_le_bytes());

        let src = MemoryByteSource::from_vec(data);
        let parsed = inspect_gguf(&src).unwrap().expect("valid GGUF");
        assert_eq!(parsed.version, 3);
        assert_eq!(parsed.tensor_count, 291);
        assert_eq!(parsed.kv_count, 5);
        assert_eq!(parsed.architecture.as_deref(), Some("llama"));
        assert_eq!(parsed.name.as_deref(), Some("Llama-3.1-8B-Instruct"));
        assert_eq!(parsed.quantization.as_deref(), Some("Q4_K_M"));
        assert_eq!(parsed.parameter_hint.as_deref(), Some("8B"));
        assert_eq!(parsed.context_length, Some(131072));
        assert!(!parsed.metadata_truncated);
    }
}
