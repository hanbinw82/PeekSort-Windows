use crate::byte_source::{ByteSource, ByteSourceError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Hard cap on Safetensors JSON header parsing (4 MiB).
pub const SAFETENSORS_MAX_HEADER_BYTES: usize = 4 * 1024 * 1024;
const MAX_SAMPLE_TENSORS: usize = 16;

/// Summary of an individual tensor entry in a Safetensors file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TensorSummary {
    pub name: String,
    pub dtype: String,
    pub shape: Vec<u64>,
    pub byte_size: u64,
}

/// O(1) header-only inspection result for a `.safetensors` checkpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafetensorsInspection {
    pub header_length: u64,
    pub file_size_bytes: u64,
    pub tensor_count: usize,
    pub total_parameters: u64,
    pub total_tensor_bytes: u64,
    pub dtype_histogram: BTreeMap<String, usize>,
    pub metadata: BTreeMap<String, String>,
    pub sample_tensors: Vec<TensorSummary>,
    pub header_truncated: bool,
}

/// Parses a Safetensors 8-byte LE header length + bounded JSON tensor map.
pub fn inspect_safetensors(
    source: &dyn ByteSource,
) -> Result<Option<SafetensorsInspection>, ByteSourceError> {
    let total_len = source.len();
    if total_len < 10 {
        return Ok(None);
    }

    let mut len_buf = [0u8; 8];
    source.read_exact_at(0, &mut len_buf)?;
    let header_length = u64::from_le_bytes(len_buf);

    // Basic structural validation: header_length must be non-zero and fit inside file.
    if header_length < 2 || header_length.saturating_add(8) > total_len {
        return Ok(None);
    }

    // If header exceeds 4 MiB safety cap, confirm it begins with '{' and report bounded info.
    if header_length > SAFETENSORS_MAX_HEADER_BYTES as u64 {
        let mut first = [0u8; 1];
        source.read_exact_at(8, &mut first)?;
        if first[0] != b'{' {
            return Ok(None);
        }
        return Ok(Some(SafetensorsInspection {
            header_length,
            file_size_bytes: total_len,
            tensor_count: 0,
            total_parameters: 0,
            total_tensor_bytes: total_len.saturating_sub(8 + header_length),
            dtype_histogram: BTreeMap::new(),
            metadata: BTreeMap::new(),
            sample_tensors: Vec::new(),
            header_truncated: true,
        }));
    }

    let header_bytes = source.read_vec_at(8, header_length as usize)?;
    if header_bytes.first() != Some(&b'{') {
        return Ok(None);
    }

    let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(&header_bytes) else {
        return Ok(None);
    };

    let mut metadata = BTreeMap::new();
    let mut dtype_histogram: BTreeMap<String, usize> = BTreeMap::new();
    let mut sample_tensors = Vec::new();
    let mut tensor_count = 0usize;
    let mut total_parameters = 0u64;
    let mut total_tensor_bytes = 0u64;

    for (key, value) in root {
        if key == "__metadata__" {
            if let Value::Object(meta_obj) = value {
                for (mk, mv) in meta_obj {
                    let s = match mv {
                        Value::String(s) => s,
                        other => other.to_string(),
                    };
                    metadata.insert(mk, s);
                }
            }
            continue;
        }

        let Some(obj) = value.as_object() else {
            continue;
        };
        let Some(dtype) = obj.get("dtype").and_then(Value::as_str) else {
            continue;
        };
        let shape: Vec<u64> = obj
            .get("shape")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_u64).collect())
            .unwrap_or_default();
        let byte_size = obj
            .get("data_offsets")
            .and_then(Value::as_array)
            .and_then(|arr| {
                if arr.len() == 2 {
                    let start = arr[0].as_u64()?;
                    let end = arr[1].as_u64()?;
                    Some(end.saturating_sub(start))
                } else {
                    None
                }
            })
            .unwrap_or(0);

        let params: u64 = if shape.is_empty() {
            1
        } else {
            shape.iter().copied().fold(1u64, |acc, d| acc.saturating_mul(d))
        };

        tensor_count += 1;
        total_parameters = total_parameters.saturating_add(params);
        total_tensor_bytes = total_tensor_bytes.saturating_add(byte_size);
        *dtype_histogram.entry(dtype.to_owned()).or_insert(0) += 1;

        if sample_tensors.len() < MAX_SAMPLE_TENSORS {
            sample_tensors.push(TensorSummary {
                name: key,
                dtype: dtype.to_owned(),
                shape,
                byte_size,
            });
        }
    }

    Ok(Some(SafetensorsInspection {
        header_length,
        file_size_bytes: total_len,
        tensor_count,
        total_parameters,
        total_tensor_bytes,
        dtype_histogram,
        metadata,
        sample_tensors,
        header_truncated: false,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byte_source::MemoryByteSource;

    #[test]
    fn parses_synthetic_safetensors_header() {
        let header = serde_json::json!({
            "__metadata__": {
                "format": "pt",
                "framework": "pytorch"
            },
            "model.embed_tokens.weight": {
                "dtype": "BF16",
                "shape": [32000, 4096],
                "data_offsets": [0, 262144000]
            },
            "model.norm.weight": {
                "dtype": "F32",
                "shape": [4096],
                "data_offsets": [262144000, 262160384]
            }
        })
        .to_string();

        let header_bytes = header.as_bytes();
        let mut raw = Vec::new();
        raw.extend_from_slice(&(header_bytes.len() as u64).to_le_bytes());
        raw.extend_from_slice(header_bytes);
        raw.extend_from_slice(&[0u8; 64]); // dummy payload tail

        let src = MemoryByteSource::from_vec(raw);
        let parsed = inspect_safetensors(&src).unwrap().expect("valid safetensors");
        assert_eq!(parsed.tensor_count, 2);
        assert_eq!(parsed.dtype_histogram.get("BF16"), Some(&1));
        assert_eq!(parsed.dtype_histogram.get("F32"), Some(&1));
        assert_eq!(parsed.total_parameters, 32000 * 4096 + 4096);
        assert_eq!(parsed.metadata.get("format").map(String::as_str), Some("pt"));
        assert!(!parsed.header_truncated);
    }
}
