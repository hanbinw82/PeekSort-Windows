use crate::byte_source::{ByteSource, ByteSourceError};
use flate2::read::GzDecoder;
use ruzstd::decoding::StreamingDecoder;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

/// Hard O(1) read cap for Parquet Thrift footer parsing (4 MiB).
pub const PARQUET_MAX_FOOTER_BYTES: usize = 4 * 1024 * 1024;
/// Hard per-page decompressed safety cap (512 KiB) to neutralize compression bombs.
pub const MAX_DECOMPRESSED_PAGE_BYTES: usize = 512 * 1024;
/// Maximum leaf columns detailed in schema metadata (per ARCHITECTURE.md Section 7.2).
const MAX_SCHEMA_COLUMNS: usize = 128;
/// Maximum columns decoded for RowGroup 0 sample rows.
const MAX_SAMPLE_COLUMNS: usize = 24;
/// Maximum sample rows decoded from RowGroup 0.
const MAX_SAMPLE_ROWS: usize = 50;
/// Maximum compressed bytes read per column Data Page during O(1) sample decoding (256 KiB).
const MAX_COLUMN_PAGE_READ_BYTES: usize = 256 * 1024;
/// Maximum key-value metadata entries retained from footer.
const MAX_KV_METADATA_ENTRIES: usize = 32;
/// Maximum byte length of each metadata value string.
const MAX_KV_VALUE_CHARS: usize = 256;
/// Maximum cell text length for sample row display.
const MAX_CELL_CHARS: usize = 160;

/// Detailed schema & RowGroup statistics for a single Parquet leaf column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParquetColumnInfo {
    pub name: String,
    pub physical_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub converted_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repetition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compressed_bytes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uncompressed_bytes: Option<i64>,
}

/// O(1) header/footer & RowGroup 0 inspection result for an Apache Parquet columnar dataset.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParquetInspection {
    pub valid_magic: bool,
    pub encrypted_footer: bool,
    pub file_size_bytes: u64,
    pub footer_length: u32,
    pub format_version: Option<i32>,
    pub num_rows: Option<i64>,
    pub row_group_count: Option<usize>,
    pub schema_column_count: Option<usize>,
    pub sample_columns: Vec<String>,
    pub created_by: Option<String>,
    pub compressions: Vec<String>,
    pub total_compressed_bytes: Option<i64>,
    pub total_uncompressed_bytes: Option<i64>,
    pub columns: Vec<ParquetColumnInfo>,
    pub key_value_metadata: BTreeMap<String, String>,
    pub headers: Vec<String>,
    pub sample_rows: Vec<Vec<String>>,
    pub footer_parsed: bool,
    pub row_group_ready: bool,
}

/// Validates leading & trailing `PAR1`/`PARE` magic, decodes Thrift Compact `FileMetaData`,
/// and (when RowGroup 0 contains UNCOMPRESSED PLAIN Data Page v1 columns) extracts up to 50 sample rows in O(1).
pub fn inspect_parquet(
    source: &dyn ByteSource,
) -> Result<Option<ParquetInspection>, ByteSourceError> {
    let total_len = source.len();
    if total_len < 12 {
        return Ok(None);
    }

    let mut head = [0u8; 4];
    source.read_exact_at(0, &mut head)?;
    let encrypted_head = &head == b"PARE";
    if &head != b"PAR1" && !encrypted_head {
        return Ok(None);
    }

    let mut tail = [0u8; 8];
    source.read_exact_at(total_len - 8, &mut tail)?;
    let footer_length = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
    let tail_magic = &tail[4..8];
    let encrypted_tail = tail_magic == b"PARE";
    if tail_magic != b"PAR1" && !encrypted_tail {
        return Ok(None);
    }

    let encrypted_footer = encrypted_head || encrypted_tail;
    let footer_u64 = footer_length as u64;
    if footer_u64 == 0 || footer_u64.saturating_add(12) > total_len {
        return Ok(None);
    }

    let mut result = ParquetInspection {
        valid_magic: true,
        encrypted_footer,
        file_size_bytes: total_len,
        footer_length,
        format_version: None,
        num_rows: None,
        row_group_count: None,
        schema_column_count: None,
        sample_columns: Vec::new(),
        created_by: None,
        compressions: Vec::new(),
        total_compressed_bytes: None,
        total_uncompressed_bytes: None,
        columns: Vec::new(),
        key_value_metadata: BTreeMap::new(),
        headers: Vec::new(),
        sample_rows: Vec::new(),
        footer_parsed: false,
        row_group_ready: !encrypted_footer,
    };

    if !encrypted_footer && (footer_length as usize) <= PARQUET_MAX_FOOTER_BYTES {
        let footer_offset = total_len - 8 - footer_u64;
        let footer_bytes = source.read_vec_at(footer_offset, footer_length as usize)?;
        if let Some(meta) = parse_thrift_file_metadata(&footer_bytes) {
            result.format_version = meta.version;
            result.num_rows = meta.num_rows;
            result.row_group_count = meta.row_group_count;
            result.schema_column_count = Some(meta.leaf_columns.len());
            result.sample_columns = meta
                .leaf_columns
                .iter()
                .take(32)
                .map(|c| c.name.clone())
                .collect();
            result.created_by = meta.created_by;
            result.compressions = meta.compressions;
            result.total_compressed_bytes = meta.total_compressed_bytes;
            result.total_uncompressed_bytes = meta.total_uncompressed_bytes;
            result.key_value_metadata = meta.key_value_metadata;
            result.footer_parsed = true;

            // Merge per-column RowGroup stats onto schema leaf descriptors.
            let mut columns = Vec::with_capacity(meta.leaf_columns.len().min(MAX_SCHEMA_COLUMNS));
            for (idx, leaf) in meta.leaf_columns.iter().take(MAX_SCHEMA_COLUMNS).enumerate() {
                let stats = meta.column_stats.get(idx);
                columns.push(ParquetColumnInfo {
                    name: leaf.name.clone(),
                    physical_type: leaf
                        .physical_type
                        .map(parquet_physical_type_name)
                        .unwrap_or_else(|| "UNKNOWN".to_owned()),
                    converted_type: leaf.converted_type.map(parquet_converted_type_name),
                    repetition: leaf.repetition_type.map(parquet_repetition_name),
                    codec: stats.and_then(|s| s.codec.map(parquet_codec_name)),
                    compressed_bytes: stats.map(|s| s.compressed_bytes),
                    uncompressed_bytes: stats.map(|s| s.uncompressed_bytes),
                });
            }
            result.columns = columns;

            // Attempt O(1) RowGroup 0 UNCOMPRESSED PLAIN Data Page v1 sample row decoding.
            if !meta.rg0_chunks.is_empty() && !meta.leaf_columns.is_empty() {
                let (headers, sample_rows) = decode_row_group_0_samples(
                    source,
                    footer_offset,
                    &meta.leaf_columns,
                    &meta.rg0_chunks,
                )?;
                result.headers = headers;
                result.sample_rows = sample_rows;
            }
        }
    }

    Ok(Some(result))
}

#[derive(Debug, Clone)]
struct LeafSchema {
    name: String,
    physical_type: Option<i32>,
    type_length: Option<i32>,
    repetition_type: Option<i32>,
    converted_type: Option<i32>,
}

#[derive(Debug, Clone, Default)]
struct ColumnAggStats {
    codec: Option<i32>,
    compressed_bytes: i64,
    uncompressed_bytes: i64,
}

#[derive(Debug, Clone, Default)]
struct RawColumnChunkMeta {
    physical_type: Option<i32>,
    path_in_schema: Vec<String>,
    codec: Option<i32>,
    total_uncompressed_size: i64,
    total_compressed_size: i64,
    data_page_offset: Option<i64>,
    dictionary_page_offset: Option<i64>,
}

struct ParsedFooterMeta {
    version: Option<i32>,
    num_rows: Option<i64>,
    row_group_count: Option<usize>,
    leaf_columns: Vec<LeafSchema>,
    column_stats: Vec<ColumnAggStats>,
    rg0_chunks: Vec<RawColumnChunkMeta>,
    total_compressed_bytes: Option<i64>,
    total_uncompressed_bytes: Option<i64>,
    key_value_metadata: BTreeMap<String, String>,
    created_by: Option<String>,
    compressions: Vec<String>,
}

/// Zero-dependency Apache Thrift Compact Protocol (`TCompactProtocol`) reader for Parquet `FileMetaData`.
///
/// Parquet `FileMetaData` Thrift field IDs:
/// - 1: `i32 version`
/// - 2: `list<SchemaElement> schema`
/// - 3: `i64 num_rows`
/// - 4: `list<RowGroup> row_groups`
/// - 5: `list<KeyValue> key_value_metadata`
/// - 6: `string created_by`
fn parse_thrift_file_metadata(data: &[u8]) -> Option<ParsedFooterMeta> {
    let mut r = CompactReader::new(data);
    let mut last_field_id: i16 = 0;

    let mut version = None;
    let mut num_rows = None;
    let mut row_group_count = None;
    let mut leaf_columns = Vec::new();
    let mut column_stats: Vec<ColumnAggStats> = Vec::new();
    let mut rg0_chunks: Vec<RawColumnChunkMeta> = Vec::new();
    let mut total_compressed_sum: i64 = 0;
    let mut total_uncompressed_sum: i64 = 0;
    let mut saw_size_stats = false;
    let mut key_value_metadata = BTreeMap::new();
    let mut created_by = None;
    let mut codec_set = BTreeSet::new();

    while let Some((field_id, field_type)) = r.read_field_header(&mut last_field_id) {
        match (field_id, field_type) {
            (1, 5) => version = Some(r.read_zigzag_i32()?),
            (2, 9) => {
                let (elem_type, count) = r.read_list_header()?;
                if elem_type != 12 {
                    r.skip_list_body(elem_type, count)?;
                } else {
                    for idx in 0..count {
                        let elem = parse_schema_element(&mut r)?;
                        // Element 0 is the root schema group; any node with num_children > 0 is a group.
                        if idx > 0 && elem.num_children.unwrap_or(0) == 0 {
                            leaf_columns.push(LeafSchema {
                                name: elem.name.unwrap_or_else(|| format!("col_{idx}")),
                                physical_type: elem.physical_type,
                                type_length: elem.type_length,
                                repetition_type: elem.repetition_type,
                                converted_type: elem.converted_type,
                            });
                        }
                    }
                }
            }
            (3, 6) => num_rows = Some(r.read_zigzag_i64()?),
            (4, 9) => {
                let (elem_type, count) = r.read_list_header()?;
                row_group_count = Some(count);
                if elem_type == 12 {
                    for rg_idx in 0..count {
                        let rg = parse_row_group(&mut r)?;
                        if rg_idx == 0 {
                            rg0_chunks = rg.chunks.clone();
                        }
                        if column_stats.len() < rg.chunks.len() {
                            column_stats.resize(rg.chunks.len(), ColumnAggStats::default());
                        }
                        for (ci, chunk) in rg.chunks.iter().enumerate() {
                            if let Some(codec) = chunk.codec {
                                codec_set.insert(codec);
                                if column_stats[ci].codec.is_none() {
                                    column_stats[ci].codec = Some(codec);
                                }
                            }
                            if chunk.total_compressed_size > 0 || chunk.total_uncompressed_size > 0
                            {
                                saw_size_stats = true;
                                column_stats[ci].compressed_bytes = column_stats[ci]
                                    .compressed_bytes
                                    .saturating_add(chunk.total_compressed_size);
                                column_stats[ci].uncompressed_bytes = column_stats[ci]
                                    .uncompressed_bytes
                                    .saturating_add(chunk.total_uncompressed_size);
                                total_compressed_sum = total_compressed_sum
                                    .saturating_add(chunk.total_compressed_size);
                                total_uncompressed_sum = total_uncompressed_sum
                                    .saturating_add(chunk.total_uncompressed_size);
                            }
                        }
                        // Fallback to row-group totals when chunks didn't carry byte sizes.
                        if rg.chunks.is_empty() {
                            if let Some(uc) = rg.total_byte_size {
                                saw_size_stats = true;
                                total_uncompressed_sum = total_uncompressed_sum.saturating_add(uc);
                            }
                            if let Some(c) = rg.total_compressed_size {
                                saw_size_stats = true;
                                total_compressed_sum = total_compressed_sum.saturating_add(c);
                            }
                        }
                    }
                } else {
                    r.skip_list_body(elem_type, count)?;
                }
            }
            (5, 9) => {
                let (elem_type, count) = r.read_list_header()?;
                if elem_type == 12 {
                    for _ in 0..count {
                        let (k, v) = parse_key_value(&mut r)?;
                        if key_value_metadata.len() < MAX_KV_METADATA_ENTRIES {
                            if let Some(key) = k {
                                let val = truncate_str(
                                    &v.unwrap_or_default(),
                                    MAX_KV_VALUE_CHARS,
                                );
                                key_value_metadata.insert(key, val);
                            }
                        }
                    }
                } else {
                    r.skip_list_body(elem_type, count)?;
                }
            }
            (6, 8) => created_by = Some(r.read_string()?),
            _ => r.skip_value(field_type)?,
        }
    }

    let compressions = codec_set.into_iter().map(parquet_codec_name).collect();

    Some(ParsedFooterMeta {
        version,
        num_rows,
        row_group_count,
        leaf_columns,
        column_stats,
        rg0_chunks,
        total_compressed_bytes: if saw_size_stats {
            Some(total_compressed_sum)
        } else {
            None
        },
        total_uncompressed_bytes: if saw_size_stats {
            Some(total_uncompressed_sum)
        } else {
            None
        },
        key_value_metadata,
        created_by,
        compressions,
    })
}

#[derive(Default)]
struct RawSchemaElement {
    physical_type: Option<i32>,
    type_length: Option<i32>,
    repetition_type: Option<i32>,
    name: Option<String>,
    num_children: Option<i32>,
    converted_type: Option<i32>,
}

fn parse_schema_element(r: &mut CompactReader<'_>) -> Option<RawSchemaElement> {
    let mut last_id = 0i16;
    let mut elem = RawSchemaElement::default();
    while let Some((fid, ftype)) = r.read_field_header(&mut last_id) {
        match (fid, ftype) {
            (1, 5) => elem.physical_type = Some(r.read_zigzag_i32()?),
            (2, 5) => elem.type_length = Some(r.read_zigzag_i32()?),
            (3, 5) => elem.repetition_type = Some(r.read_zigzag_i32()?),
            (4, 8) => elem.name = Some(r.read_string()?),
            (5, 5) => elem.num_children = Some(r.read_zigzag_i32()?),
            (6, 5) => elem.converted_type = Some(r.read_zigzag_i32()?),
            _ => r.skip_value(ftype)?,
        }
    }
    Some(elem)
}

#[derive(Default)]
struct RawRowGroup {
    chunks: Vec<RawColumnChunkMeta>,
    total_byte_size: Option<i64>,
    total_compressed_size: Option<i64>,
}

fn parse_row_group(r: &mut CompactReader<'_>) -> Option<RawRowGroup> {
    let mut last_id = 0i16;
    let mut rg = RawRowGroup::default();
    while let Some((fid, ftype)) = r.read_field_header(&mut last_id) {
        match (fid, ftype) {
            (1, 9) => {
                let (elem_type, count) = r.read_list_header()?;
                if elem_type == 12 {
                    rg.chunks.reserve(count.min(MAX_SCHEMA_COLUMNS));
                    for _ in 0..count {
                        rg.chunks.push(parse_column_chunk(r)?);
                    }
                } else {
                    r.skip_list_body(elem_type, count)?;
                }
            }
            (2, 6) => rg.total_byte_size = Some(r.read_zigzag_i64()?),
            (7, 6) => rg.total_compressed_size = Some(r.read_zigzag_i64()?),
            _ => r.skip_value(ftype)?,
        }
    }
    Some(rg)
}

fn parse_column_chunk(r: &mut CompactReader<'_>) -> Option<RawColumnChunkMeta> {
    let mut last_id = 0i16;
    let mut meta = RawColumnChunkMeta::default();
    while let Some((fid, ftype)) = r.read_field_header(&mut last_id) {
        if fid == 3 && ftype == 12 {
            // ColumnMetaData
            let mut m_last = 0i16;
            while let Some((mfid, mftype)) = r.read_field_header(&mut m_last) {
                match (mfid, mftype) {
                    (1, 5) => meta.physical_type = Some(r.read_zigzag_i32()?),
                    (3, 9) => {
                        let (et, count) = r.read_list_header()?;
                        if et == 8 {
                            for _ in 0..count {
                                meta.path_in_schema.push(r.read_string()?);
                            }
                        } else {
                            r.skip_list_body(et, count)?;
                        }
                    }
                    (4, 5) => meta.codec = Some(r.read_zigzag_i32()?),
                    (6, 6) => meta.total_uncompressed_size = r.read_zigzag_i64()?,
                    (7, 6) => meta.total_compressed_size = r.read_zigzag_i64()?,
                    (9, 6) => meta.data_page_offset = Some(r.read_zigzag_i64()?),
                    (11, 6) => meta.dictionary_page_offset = Some(r.read_zigzag_i64()?),
                    _ => r.skip_value(mftype)?,
                }
            }
        } else {
            r.skip_value(ftype)?;
        }
    }
    Some(meta)
}

fn parse_key_value(r: &mut CompactReader<'_>) -> Option<(Option<String>, Option<String>)> {
    let mut last_id = 0i16;
    let mut key = None;
    let mut val = None;
    while let Some((fid, ftype)) = r.read_field_header(&mut last_id) {
        match (fid, ftype) {
            (1, 8) => key = Some(r.read_string()?),
            (2, 8) => val = Some(r.read_string()?),
            _ => r.skip_value(ftype)?,
        }
    }
    Some((key, val))
}

// ============================================================================
// O(1) RowGroup 0 Data Page v1 & v2 Sample Row Decoder (UNCOMPRESSED / SNAPPY / GZIP / ZSTD)
// ============================================================================

#[derive(Default)]
struct RawPageHeader {
    page_type: Option<i32>,
    uncompressed_page_size: Option<i32>,
    compressed_page_size: Option<i32>,
    // DATA_PAGE (v1, type = 0)
    data_page_v1_num_values: Option<i32>,
    data_page_v1_encoding: Option<i32>,
    // DATA_PAGE_V2 (v2, type = 3)
    data_page_v2_num_values: Option<i32>,
    data_page_v2_encoding: Option<i32>,
    data_page_v2_def_levels_len: Option<i32>,
    data_page_v2_rep_levels_len: Option<i32>,
    data_page_v2_is_compressed: Option<bool>,
}

fn parse_page_header(data: &[u8]) -> Option<(RawPageHeader, usize)> {
    let mut r = CompactReader::new(data);
    let mut last_id = 0i16;
    let mut hdr = RawPageHeader::default();
    while let Some((fid, ftype)) = r.read_field_header(&mut last_id) {
        match (fid, ftype) {
            (1, 5) => hdr.page_type = Some(r.read_zigzag_i32()?),
            (2, 5) => hdr.uncompressed_page_size = Some(r.read_zigzag_i32()?),
            (3, 5) => hdr.compressed_page_size = Some(r.read_zigzag_i32()?),
            (5, 12) => {
                // DataPageHeader (v1): 1=num_values, 2=encoding, 3=def_level_enc, 4=rep_level_enc
                let mut d_last = 0i16;
                while let Some((dfid, dftype)) = r.read_field_header(&mut d_last) {
                    match (dfid, dftype) {
                        (1, 5) => hdr.data_page_v1_num_values = Some(r.read_zigzag_i32()?),
                        (2, 5) => hdr.data_page_v1_encoding = Some(r.read_zigzag_i32()?),
                        _ => r.skip_value(dftype)?,
                    }
                }
            }
            (8, 12) => {
                // DataPageHeaderV2: 1=num_values, 2=num_nulls, 3=num_rows, 4=encoding,
                // 5=definition_levels_byte_length, 6=repetition_levels_byte_length, 7=is_compressed (default true)
                let mut d_last = 0i16;
                while let Some((dfid, dftype)) = r.read_field_header(&mut d_last) {
                    match (dfid, dftype) {
                        (1, 5) => hdr.data_page_v2_num_values = Some(r.read_zigzag_i32()?),
                        (4, 5) => hdr.data_page_v2_encoding = Some(r.read_zigzag_i32()?),
                        (5, 5) => hdr.data_page_v2_def_levels_len = Some(r.read_zigzag_i32()?),
                        (6, 5) => hdr.data_page_v2_rep_levels_len = Some(r.read_zigzag_i32()?),
                        (7, 1) => hdr.data_page_v2_is_compressed = Some(true),
                        (7, 2) => hdr.data_page_v2_is_compressed = Some(false),
                        _ => r.skip_value(dftype)?,
                    }
                }
            }
            _ => r.skip_value(ftype)?,
        }
    }
    Some((hdr, r.pos))
}

/// Bounded codec decompression (<= 512 KiB output cap) supporting UNCOMPRESSED (0), SNAPPY (1), GZIP (2), and ZSTD (6).
fn decompress_page_payload(codec: i32, input: &[u8]) -> Option<Vec<u8>> {
    match codec {
        // UNCOMPRESSED
        0 => {
            if input.len() > MAX_DECOMPRESSED_PAGE_BYTES {
                return None;
            }
            Some(input.to_vec())
        }
        // SNAPPY (raw block format per Apache Parquet spec)
        1 => decompress_snappy_raw(input, MAX_DECOMPRESSED_PAGE_BYTES),
        // GZIP
        2 => {
            let mut decoder = GzDecoder::new(input).take((MAX_DECOMPRESSED_PAGE_BYTES + 1) as u64);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out).ok()?;
            if out.len() > MAX_DECOMPRESSED_PAGE_BYTES {
                return None;
            }
            Some(out)
        }
        // ZSTD
        6 => {
            let mut decoder =
                StreamingDecoder::new(input).ok()?.take((MAX_DECOMPRESSED_PAGE_BYTES + 1) as u64);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out).ok()?;
            if out.len() > MAX_DECOMPRESSED_PAGE_BYTES {
                return None;
            }
            Some(out)
        }
        _ => None,
    }
}

/// Clean, safe, zero-dependency raw Snappy block decompressor with hard output cap.
pub fn decompress_snappy_raw(input: &[u8], max_output_bytes: usize) -> Option<Vec<u8>> {
    let mut pos = 0usize;
    // Read varint uncompressed length
    let mut expected_len = 0u64;
    let mut shift = 0u32;
    loop {
        let b = *input.get(pos)?;
        pos += 1;
        expected_len |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            break;
        }
        shift += 7;
        if shift > 35 {
            return None;
        }
    }
    let expected = usize::try_from(expected_len).ok()?;
    if expected > max_output_bytes {
        return None;
    }

    let mut out = Vec::with_capacity(expected.min(65536));
    while pos < input.len() {
        let tag = input[pos];
        pos += 1;
        match tag & 0x03 {
            // Literal
            0 => {
                let tag_len = (tag >> 2) as usize;
                let lit_len = if tag_len < 60 {
                    tag_len + 1
                } else {
                    let extra_bytes = tag_len - 59; // 1..=4
                    if pos + extra_bytes > input.len() {
                        return None;
                    }
                    let mut n = 0usize;
                    for i in 0..extra_bytes {
                        n |= (input[pos + i] as usize) << (8 * i);
                    }
                    pos += extra_bytes;
                    n.checked_add(1)?
                };
                if pos.checked_add(lit_len)? > input.len()
                    || out.len().checked_add(lit_len)? > expected
                {
                    return None;
                }
                out.extend_from_slice(&input[pos..pos + lit_len]);
                pos += lit_len;
            }
            // Copy with 1-byte offset
            1 => {
                let copy_len = (((tag >> 2) & 0x07) as usize) + 4;
                let lo = *input.get(pos)? as usize;
                pos += 1;
                let offset = (((tag >> 5) as usize) << 8) | lo;
                copy_snappy_backref(&mut out, offset, copy_len, expected)?;
            }
            // Copy with 2-byte offset
            2 => {
                let copy_len = ((tag >> 2) as usize) + 1;
                if pos + 2 > input.len() {
                    return None;
                }
                let offset = u16::from_le_bytes([input[pos], input[pos + 1]]) as usize;
                pos += 2;
                copy_snappy_backref(&mut out, offset, copy_len, expected)?;
            }
            // Copy with 4-byte offset
            _ => {
                let copy_len = ((tag >> 2) as usize) + 1;
                if pos + 4 > input.len() {
                    return None;
                }
                let offset =
                    u32::from_le_bytes([input[pos], input[pos + 1], input[pos + 2], input[pos + 3]])
                        as usize;
                pos += 4;
                copy_snappy_backref(&mut out, offset, copy_len, expected)?;
            }
        }
    }

    if out.len() != expected {
        return None;
    }
    Some(out)
}

fn copy_snappy_backref(
    out: &mut Vec<u8>,
    offset: usize,
    copy_len: usize,
    expected: usize,
) -> Option<()> {
    if offset == 0 || offset > out.len() || out.len().checked_add(copy_len)? > expected {
        return None;
    }
    let start = out.len() - offset;
    for i in 0..copy_len {
        let byte = out[start + i];
        out.push(byte);
    }
    Some(())
}

fn decode_row_group_0_samples(
    source: &dyn ByteSource,
    footer_offset: u64,
    leaf_columns: &[LeafSchema],
    rg0_chunks: &[RawColumnChunkMeta],
) -> Result<(Vec<String>, Vec<Vec<String>>), ByteSourceError> {
    let col_count = leaf_columns.len().min(rg0_chunks.len()).min(MAX_SAMPLE_COLUMNS);
    let mut headers = Vec::new();
    let mut decoded_cols: Vec<Vec<String>> = Vec::new();

    for i in 0..col_count {
        let leaf = &leaf_columns[i];
        let chunk = &rg0_chunks[i];

        // Support UNCOMPRESSED (0), SNAPPY (1), GZIP (2), ZSTD (6).
        let Some(codec) = chunk.codec.filter(|&c| matches!(c, 0 | 1 | 2 | 6)) else {
            continue;
        };
        // Skip REPEATED columns (require repetition-level tree reconstruction).
        if leaf.repetition_type == Some(2) {
            continue;
        }
        let Some(page_offset_i64) = chunk.data_page_offset else {
            continue;
        };
        if page_offset_i64 < 4 || (page_offset_i64 as u64) >= footer_offset {
            continue;
        }
        let page_offset = page_offset_i64 as u64;
        let available =
            (footer_offset - page_offset).min(MAX_COLUMN_PAGE_READ_BYTES as u64) as usize;
        if available < 8 {
            continue;
        }
        let page_buf = source.read_vec_at(page_offset, available)?;
        let Some((page_hdr, body_start)) = parse_page_header(&page_buf) else {
            continue;
        };
        if body_start >= page_buf.len() {
            continue;
        }

        let compressed_len = page_hdr
            .compressed_page_size
            .and_then(|s| usize::try_from(s).ok())
            .unwrap_or(page_buf.len() - body_start);
        if body_start + compressed_len > page_buf.len() {
            // Compressed page truncated beyond our 256 KiB read cap: skip safely.
            continue;
        }
        let raw_page_body = &page_buf[body_start..body_start + compressed_len];

        let phys_type = leaf.physical_type.or(chunk.physical_type);
        let Some(phys) = phys_type else {
            continue;
        };
        let is_optional = leaf.repetition_type == Some(1);

        let decoded_values = match page_hdr.page_type {
            // DATA_PAGE (v1) + PLAIN encoding (0)
            Some(0) if page_hdr.data_page_v1_encoding == Some(0) => {
                let num_values = page_hdr.data_page_v1_num_values.unwrap_or(0).max(0) as usize;
                if num_values == 0 {
                    continue;
                }
                let Some(uncompressed) = decompress_page_payload(codec, raw_page_body) else {
                    continue;
                };
                let target_rows = num_values.min(MAX_SAMPLE_ROWS);
                decode_plain_column_values(
                    &uncompressed,
                    phys,
                    leaf.type_length,
                    leaf.converted_type,
                    is_optional,
                    true, // v1 prefixes definition levels with 4-byte LE length
                    None,
                    target_rows,
                )
            }
            // DATA_PAGE_V2 (type = 3) + PLAIN encoding (0): levels are UNCOMPRESSED, values are compressed
            Some(3) if page_hdr.data_page_v2_encoding == Some(0) => {
                let num_values = page_hdr.data_page_v2_num_values.unwrap_or(0).max(0) as usize;
                if num_values == 0 {
                    continue;
                }
                let rep_len = page_hdr.data_page_v2_rep_levels_len.unwrap_or(0).max(0) as usize;
                let def_len = page_hdr.data_page_v2_def_levels_len.unwrap_or(0).max(0) as usize;
                let levels_total = rep_len.saturating_add(def_len);
                if levels_total > raw_page_body.len() {
                    continue;
                }
                let def_slice = &raw_page_body[rep_len..levels_total];
                let values_compressed = &raw_page_body[levels_total..];
                let page_compressed = page_hdr.data_page_v2_is_compressed.unwrap_or(true);
                let effective_codec = if page_compressed { codec } else { 0 };
                let Some(uncompressed_values) =
                    decompress_page_payload(effective_codec, values_compressed)
                else {
                    continue;
                };
                let target_rows = num_values.min(MAX_SAMPLE_ROWS);
                decode_plain_column_values(
                    &uncompressed_values,
                    phys,
                    leaf.type_length,
                    leaf.converted_type,
                    is_optional,
                    false,
                    if is_optional && def_len > 0 {
                        Some(def_slice)
                    } else {
                        None
                    },
                    target_rows,
                )
            }
            _ => continue,
        };

        let Some(values) = decoded_values else {
            continue;
        };

        if !values.is_empty() {
            let col_name = if !chunk.path_in_schema.is_empty() {
                chunk.path_in_schema.join(".")
            } else {
                leaf.name.clone()
            };
            headers.push(col_name);
            decoded_cols.push(values);
        }
    }

    if decoded_cols.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }

    let row_count = decoded_cols
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .min(MAX_SAMPLE_ROWS);
    let mut rows = Vec::with_capacity(row_count);
    for r in 0..row_count {
        let mut row = Vec::with_capacity(decoded_cols.len());
        for col in &decoded_cols {
            row.push(col.get(r).cloned().unwrap_or_default());
        }
        rows.push(row);
    }

    Ok((headers, rows))
}

#[allow(clippy::too_many_arguments)]
fn decode_plain_column_values(
    body: &[u8],
    phys_type: i32,
    type_length: Option<i32>,
    converted_type: Option<i32>,
    is_optional: bool,
    v1_length_prefixed_def: bool,
    v2_def_slice: Option<&[u8]>,
    target_rows: usize,
) -> Option<Vec<String>> {
    let (def_levels, payload) = if is_optional {
        if let Some(raw_def) = v2_def_slice {
            let levels = decode_rle_bitwidth_1(raw_def, target_rows)?;
            (Some(levels), body)
        } else if v1_length_prefixed_def {
            // Data Page v1 optional definition levels: 4-byte LE length followed by RLE/bit-packed hybrid (bit_width = 1).
            if body.len() < 4 {
                return None;
            }
            let def_len = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
            if 4 + def_len > body.len() {
                return None;
            }
            let levels = decode_rle_bitwidth_1(&body[4..4 + def_len], target_rows)?;
            (Some(levels), &body[4 + def_len..])
        } else {
            (None, body)
        }
    } else {
        (None, body)
    };

    let mut out = Vec::with_capacity(target_rows);
    let mut pos = 0usize;
    let mut bool_bit_idx = 0usize;

    for row_idx in 0..target_rows {
        if let Some(ref defs) = def_levels {
            if defs.get(row_idx).copied().unwrap_or(0) == 0 {
                out.push(String::new());
                continue;
            }
        }

        let formatted = match phys_type {
            // BOOLEAN (bit-packed LSB-first)
            0 => {
                let byte_idx = bool_bit_idx / 8;
                let bit = bool_bit_idx % 8;
                if byte_idx >= payload.len() {
                    break;
                }
                bool_bit_idx += 1;
                if (payload[byte_idx] >> bit) & 1 != 0 {
                    "true".to_owned()
                } else {
                    "false".to_owned()
                }
            }
            // INT32
            1 => {
                if pos + 4 > payload.len() {
                    break;
                }
                let v = i32::from_le_bytes([
                    payload[pos],
                    payload[pos + 1],
                    payload[pos + 2],
                    payload[pos + 3],
                ]);
                pos += 4;
                v.to_string()
            }
            // INT64
            2 => {
                if pos + 8 > payload.len() {
                    break;
                }
                let v = i64::from_le_bytes([
                    payload[pos],
                    payload[pos + 1],
                    payload[pos + 2],
                    payload[pos + 3],
                    payload[pos + 4],
                    payload[pos + 5],
                    payload[pos + 6],
                    payload[pos + 7],
                ]);
                pos += 8;
                v.to_string()
            }
            // INT96
            3 => {
                if pos + 12 > payload.len() {
                    break;
                }
                let hex = bytes_to_hex_preview(&payload[pos..pos + 12]);
                pos += 12;
                hex
            }
            // FLOAT
            4 => {
                if pos + 4 > payload.len() {
                    break;
                }
                let v = f32::from_le_bytes([
                    payload[pos],
                    payload[pos + 1],
                    payload[pos + 2],
                    payload[pos + 3],
                ]);
                pos += 4;
                format_float(v as f64)
            }
            // DOUBLE
            5 => {
                if pos + 8 > payload.len() {
                    break;
                }
                let v = f64::from_le_bytes([
                    payload[pos],
                    payload[pos + 1],
                    payload[pos + 2],
                    payload[pos + 3],
                    payload[pos + 4],
                    payload[pos + 5],
                    payload[pos + 6],
                    payload[pos + 7],
                ]);
                pos += 8;
                format_float(v)
            }
            // BYTE_ARRAY
            6 => {
                if pos + 4 > payload.len() {
                    break;
                }
                let len = u32::from_le_bytes([
                    payload[pos],
                    payload[pos + 1],
                    payload[pos + 2],
                    payload[pos + 3],
                ]) as usize;
                pos += 4;
                if pos + len > payload.len() {
                    break;
                }
                let slice = &payload[pos..pos + len];
                pos += len;
                format_byte_slice(slice, converted_type)
            }
            // FIXED_LEN_BYTE_ARRAY
            7 => {
                let len = type_length.and_then(|v| usize::try_from(v).ok()).unwrap_or(0);
                if len == 0 || pos + len > payload.len() {
                    break;
                }
                let slice = &payload[pos..pos + len];
                pos += len;
                format_byte_slice(slice, converted_type)
            }
            _ => break,
        };
        out.push(formatted);
    }

    Some(out)
}

/// Decodes Parquet RLE / Bit-Packed Hybrid stream with `bit_width == 1` (for OPTIONAL leaf definition levels).
fn decode_rle_bitwidth_1(data: &[u8], needed: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(needed);
    let mut pos = 0usize;
    while out.len() < needed && pos < data.len() {
        // Read unsigned varint header
        let mut header: u64 = 0;
        let mut shift = 0u32;
        loop {
            let b = *data.get(pos)?;
            pos += 1;
            header |= ((b & 0x7F) as u64) << shift;
            if (b & 0x80) == 0 {
                break;
            }
            shift += 7;
            if shift > 35 {
                return None;
            }
        }
        if (header & 1) == 0 {
            // RLE run: count = header >> 1, followed by 1-byte value (bit_width=1 -> ceil(1/8)=1 byte)
            let count = (header >> 1) as usize;
            let val = *data.get(pos)? & 1;
            pos += 1;
            let take = count.min(needed - out.len());
            out.resize(out.len() + take, val);
        } else {
            // Bit-packed run: num_groups = header >> 1, each group has 8 1-bit values (= 1 byte)
            let groups = (header >> 1) as usize;
            for _ in 0..groups {
                if out.len() >= needed {
                    break;
                }
                let byte = *data.get(pos)?;
                pos += 1;
                for bit in 0..8 {
                    if out.len() >= needed {
                        break;
                    }
                    out.push((byte >> bit) & 1);
                }
            }
        }
    }
    Some(out)
}

fn format_float(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

fn format_byte_slice(slice: &[u8], converted_type: Option<i32>) -> String {
    // ConvertedType 0 = UTF8, 19 = JSON; also display valid printable UTF-8 cleanly.
    if converted_type == Some(0) || converted_type == Some(19) {
        return truncate_str(&String::from_utf8_lossy(slice), MAX_CELL_CHARS);
    }
    if let Ok(s) = std::str::from_utf8(slice) {
        if !s.bytes().any(|b| b < 0x09 || (b > 0x0D && b < 0x20)) {
            return truncate_str(s, MAX_CELL_CHARS);
        }
    }
    bytes_to_hex_preview(slice)
}

fn bytes_to_hex_preview(bytes: &[u8]) -> String {
    let take = bytes.len().min(16);
    let mut s = String::from("0x");
    for &b in &bytes[..take] {
        s.push_str(&format!("{b:02X}"));
    }
    if bytes.len() > take {
        s.push('…');
    }
    s
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn parquet_physical_type_name(t: i32) -> String {
    match t {
        0 => "BOOLEAN",
        1 => "INT32",
        2 => "INT64",
        3 => "INT96",
        4 => "FLOAT",
        5 => "DOUBLE",
        6 => "BYTE_ARRAY",
        7 => "FIXED_LEN_BYTE_ARRAY",
        _ => return format!("TYPE_{t}"),
    }
    .to_owned()
}

fn parquet_converted_type_name(t: i32) -> String {
    match t {
        0 => "UTF8",
        1 => "MAP",
        2 => "MAP_KEY_VALUE",
        3 => "LIST",
        4 => "ENUM",
        5 => "DECIMAL",
        6 => "DATE",
        7 => "TIME_MILLIS",
        8 => "TIME_MICROS",
        9 => "TIMESTAMP_MILLIS",
        10 => "TIMESTAMP_MICROS",
        11 => "UINT_8",
        12 => "UINT_16",
        13 => "UINT_32",
        14 => "UINT_64",
        15 => "INT_8",
        16 => "INT_16",
        17 => "INT_32",
        18 => "INT_64",
        19 => "JSON",
        20 => "BSON",
        21 => "INTERVAL",
        _ => return format!("CONVERTED_{t}"),
    }
    .to_owned()
}

fn parquet_repetition_name(t: i32) -> String {
    match t {
        0 => "REQUIRED",
        1 => "OPTIONAL",
        2 => "REPEATED",
        _ => return format!("REP_{t}"),
    }
    .to_owned()
}

fn parquet_codec_name(codec: i32) -> String {
    match codec {
        0 => "UNCOMPRESSED",
        1 => "SNAPPY",
        2 => "GZIP",
        3 => "LZO",
        4 => "BROTLI",
        5 => "LZ4",
        6 => "ZSTD",
        7 => "LZ4_RAW",
        _ => return format!("CODEC_{codec}"),
    }
    .to_owned()
}

struct CompactReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> CompactReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_u8(&mut self) -> Option<u8> {
        let b = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        let next = self.pos.checked_add(n)?;
        if next > self.data.len() {
            return None;
        }
        self.pos = next;
        Some(())
    }

    fn read_varint_u64(&mut self) -> Option<u64> {
        let mut result = 0u64;
        let mut shift = 0u32;
        for _ in 0..10 {
            let b = self.read_u8()?;
            result |= ((b & 0x7F) as u64) << shift;
            if (b & 0x80) == 0 {
                return Some(result);
            }
            shift += 7;
        }
        None
    }

    fn read_zigzag_i32(&mut self) -> Option<i32> {
        let n = self.read_varint_u64()? as u32;
        Some(((n >> 1) as i32) ^ -((n & 1) as i32))
    }

    fn read_zigzag_i64(&mut self) -> Option<i64> {
        let n = self.read_varint_u64()?;
        Some(((n >> 1) as i64) ^ -((n & 1) as i64))
    }

    fn read_field_header(&mut self, last_field_id: &mut i16) -> Option<(i16, u8)> {
        let b = self.read_u8()?;
        if b == 0 {
            return None;
        }
        let field_type = b & 0x0F;
        let delta = (b >> 4) as i16;
        let field_id = if delta == 0 {
            self.read_zigzag_i32()? as i16
        } else {
            *last_field_id + delta
        };
        *last_field_id = field_id;
        Some((field_id, field_type))
    }

    fn read_list_header(&mut self) -> Option<(u8, usize)> {
        let b = self.read_u8()?;
        let elem_type = b & 0x0F;
        let size_nibble = (b >> 4) as usize;
        let count = if size_nibble == 15 {
            self.read_varint_u64()? as usize
        } else {
            size_nibble
        };
        Some((elem_type, count))
    }

    fn read_string(&mut self) -> Option<String> {
        let len = self.read_varint_u64()? as usize;
        let end = self.pos.checked_add(len)?;
        if end > self.data.len() {
            return None;
        }
        let s = String::from_utf8_lossy(&self.data[self.pos..end]).into_owned();
        self.pos = end;
        Some(s)
    }

    fn skip_struct(&mut self) -> Option<()> {
        let mut last_id = 0i16;
        while let Some((_fid, ftype)) = self.read_field_header(&mut last_id) {
            self.skip_value(ftype)?;
        }
        Some(())
    }

    fn skip_list_body(&mut self, elem_type: u8, count: usize) -> Option<()> {
        for _ in 0..count {
            self.skip_value(elem_type)?;
        }
        Some(())
    }

    fn skip_value(&mut self, ftype: u8) -> Option<()> {
        match ftype {
            1 | 2 => Some(()),
            3 => self.skip(1),
            4 | 5 | 6 => {
                let _ = self.read_varint_u64()?;
                Some(())
            }
            7 => self.skip(8),
            8 => {
                let len = self.read_varint_u64()? as usize;
                self.skip(len)
            }
            9 | 10 => {
                let (et, count) = self.read_list_header()?;
                self.skip_list_body(et, count)
            }
            11 => {
                let count = self.read_varint_u64()? as usize;
                if count > 0 {
                    let kv = self.read_u8()?;
                    let kt = (kv >> 4) & 0x0F;
                    let vt = kv & 0x0F;
                    for _ in 0..count {
                        self.skip_value(kt)?;
                        self.skip_value(vt)?;
                    }
                }
                Some(())
            }
            12 => self.skip_struct(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byte_source::MemoryByteSource;

    fn write_varint(buf: &mut Vec<u8>, mut n: u64) {
        while n >= 0x80 {
            buf.push(((n as u8) & 0x7F) | 0x80);
            n >>= 7;
        }
        buf.push(n as u8);
    }

    fn write_zigzag_i64(buf: &mut Vec<u8>, v: i64) {
        let zz = ((v << 1) ^ (v >> 63)) as u64;
        write_varint(buf, zz);
    }

    fn write_str(buf: &mut Vec<u8>, s: &str) {
        write_varint(buf, s.len() as u64);
        buf.extend_from_slice(s.as_bytes());
    }

    fn encode_data_page_v1(num_values: i32, body: &[u8]) -> Vec<u8> {
        let mut page = Vec::new();
        // PageHeader:
        // field 1 (delta=1, i32=5): type = 0 (DATA_PAGE)
        page.push((1 << 4) | 5);
        write_zigzag_i64(&mut page, 0);
        // field 2 (delta=1, i32=5): uncompressed_page_size
        page.push((1 << 4) | 5);
        write_zigzag_i64(&mut page, body.len() as i64);
        // field 3 (delta=1, i32=5): compressed_page_size
        page.push((1 << 4) | 5);
        write_zigzag_i64(&mut page, body.len() as i64);
        // field 5 (delta=2, struct=12): data_page_header
        page.push((2 << 4) | 12);
        //   field 1: num_values
        page.push((1 << 4) | 5);
        write_zigzag_i64(&mut page, num_values as i64);
        //   field 2: encoding = 0 (PLAIN)
        page.push((1 << 4) | 5);
        write_zigzag_i64(&mut page, 0);
        //   field 3: definition_level_encoding = 3 (RLE)
        page.push((1 << 4) | 5);
        write_zigzag_i64(&mut page, 3);
        //   field 4: repetition_level_encoding = 3 (RLE)
        page.push((1 << 4) | 5);
        write_zigzag_i64(&mut page, 3);
        page.push(0); // stop DataPageHeader
        page.push(0); // stop PageHeader
        page.extend_from_slice(body);
        page
    }

    #[test]
    fn validates_and_decodes_full_parquet_schema_and_plain_sample_rows() {
        let mut file = Vec::new();
        file.extend_from_slice(b"PAR1");

        // Column 0: id (INT32, REQUIRED): [101, 102, 103]
        let col0_offset = file.len() as i64;
        let mut col0_body = Vec::new();
        for v in [101i32, 102, 103] {
            col0_body.extend_from_slice(&v.to_le_bytes());
        }
        let col0_page = encode_data_page_v1(3, &col0_body);
        file.extend_from_slice(&col0_page);

        // Column 1: score (DOUBLE, REQUIRED): [98.5, 87.25, 100.0]
        let col1_offset = file.len() as i64;
        let mut col1_body = Vec::new();
        for v in [98.5f64, 87.25, 100.0] {
            col1_body.extend_from_slice(&v.to_le_bytes());
        }
        let col1_page = encode_data_page_v1(3, &col1_body);
        file.extend_from_slice(&col1_page);

        // Column 2: name (BYTE_ARRAY UTF8, OPTIONAL with row 1 NULL): ["Alice", NULL, "Charlie"]
        let col2_offset = file.len() as i64;
        let mut col2_body = Vec::new();
        // RLE/bitpack definition levels (bit_width=1): 1 bit-packed group of 8 bits: 0b0000_0101 (1, 0, 1)
        let def_bytes = [0x03u8, 0b0000_0101u8]; // header=(1<<1)|1=3, 1 group byte
        col2_body.extend_from_slice(&(def_bytes.len() as u32).to_le_bytes());
        col2_body.extend_from_slice(&def_bytes);
        for s in ["Alice", "Charlie"] {
            col2_body.extend_from_slice(&(s.len() as u32).to_le_bytes());
            col2_body.extend_from_slice(s.as_bytes());
        }
        let col2_page = encode_data_page_v1(3, &col2_body);
        file.extend_from_slice(&col2_page);

        // Build FileMetaData Thrift Compact footer
        let mut footer = Vec::new();
        // field 1: version = 2
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 2);

        // field 2: schema (4 elements: root + id + score + name)
        footer.push((1 << 4) | 9);
        footer.push((4 << 4) | 12);
        // root: name="schema", num_children=3
        footer.push((4 << 4) | 8);
        write_str(&mut footer, "schema");
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 3);
        footer.push(0);
        // id: type=1(INT32), rep=0(REQUIRED), name="id"
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 1);
        footer.push((2 << 4) | 5);
        write_zigzag_i64(&mut footer, 0);
        footer.push((1 << 4) | 8);
        write_str(&mut footer, "id");
        footer.push(0);
        // score: type=5(DOUBLE), rep=0(REQUIRED), name="score"
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 5);
        footer.push((2 << 4) | 5);
        write_zigzag_i64(&mut footer, 0);
        footer.push((1 << 4) | 8);
        write_str(&mut footer, "score");
        footer.push(0);
        // name: type=6(BYTE_ARRAY), rep=1(OPTIONAL), name="name", converted_type=0(UTF8)
        footer.push((1 << 4) | 5);
        write_zigzag_i64(&mut footer, 6);
        footer.push((2 << 4) | 5);
        write_zigzag_i64(&mut footer, 1);
        footer.push((1 << 4) | 8);
        write_str(&mut footer, "name");
        footer.push((2 << 4) | 5);
        write_zigzag_i64(&mut footer, 0);
        footer.push(0);

        // field 3: num_rows = 3
        footer.push((1 << 4) | 6);
        write_zigzag_i64(&mut footer, 3);

        // field 4: row_groups (1 RowGroup with 3 ColumnChunks)
        footer.push((1 << 4) | 9);
        footer.push((1 << 4) | 12);
        //   field 1: columns (3 ColumnChunks)
        footer.push((1 << 4) | 9);
        footer.push((3 << 4) | 12);
        for (phys, name, offset, page_len) in [
            (1i64, "id", col0_offset, col0_page.len() as i64),
            (5i64, "score", col1_offset, col1_page.len() as i64),
            (6i64, "name", col2_offset, col2_page.len() as i64),
        ] {
            // ColumnChunk field 3: meta_data
            footer.push((3 << 4) | 12);
            //   field 1: type
            footer.push((1 << 4) | 5);
            write_zigzag_i64(&mut footer, phys);
            //   field 3: path_in_schema = [name]
            footer.push((2 << 4) | 9);
            footer.push((1 << 4) | 8);
            write_str(&mut footer, name);
            //   field 4: codec = 0 (UNCOMPRESSED)
            footer.push((1 << 4) | 5);
            write_zigzag_i64(&mut footer, 0);
            //   field 6: total_uncompressed_size
            footer.push((2 << 4) | 6);
            write_zigzag_i64(&mut footer, page_len);
            //   field 7: total_compressed_size
            footer.push((1 << 4) | 6);
            write_zigzag_i64(&mut footer, page_len);
            //   field 9: data_page_offset
            footer.push((2 << 4) | 6);
            write_zigzag_i64(&mut footer, offset);
            footer.push(0); // stop ColumnMetaData
            footer.push(0); // stop ColumnChunk
        }
        footer.push(0); // stop RowGroup

        // field 5: key_value_metadata (1 entry: "generator" = "peeksort-test")
        footer.push((1 << 4) | 9);
        footer.push((1 << 4) | 12);
        footer.push((1 << 4) | 8);
        write_str(&mut footer, "generator");
        footer.push((1 << 4) | 8);
        write_str(&mut footer, "peeksort-test");
        footer.push(0);

        // field 6: created_by = "peeksort-parquet-rs"
        footer.push((1 << 4) | 8);
        write_str(&mut footer, "peeksort-parquet-rs");
        footer.push(0); // stop FileMetaData

        file.extend_from_slice(&footer);
        file.extend_from_slice(&(footer.len() as u32).to_le_bytes());
        file.extend_from_slice(b"PAR1");

        let src = MemoryByteSource::from_vec(file);
        let parsed = inspect_parquet(&src).unwrap().expect("valid parquet");
        assert!(parsed.valid_magic);
        assert!(parsed.footer_parsed);
        assert_eq!(parsed.format_version, Some(2));
        assert_eq!(parsed.num_rows, Some(3));
        assert_eq!(parsed.row_group_count, Some(1));
        assert_eq!(parsed.columns.len(), 3);
        assert_eq!(parsed.columns[0].name, "id");
        assert_eq!(parsed.columns[0].physical_type, "INT32");
        assert_eq!(parsed.columns[0].codec.as_deref(), Some("UNCOMPRESSED"));
        assert_eq!(parsed.columns[2].converted_type.as_deref(), Some("UTF8"));
        assert_eq!(parsed.columns[2].repetition.as_deref(), Some("OPTIONAL"));
        assert_eq!(
            parsed.key_value_metadata.get("generator").map(String::as_str),
            Some("peeksort-test")
        );
        assert_eq!(parsed.headers, vec!["id", "score", "name"]);
        assert_eq!(
            parsed.sample_rows,
            vec![
                vec!["101", "98.5", "Alice"],
                vec!["102", "87.25", ""],
                vec!["103", "100.0", "Charlie"],
            ]
        );
    }
}
