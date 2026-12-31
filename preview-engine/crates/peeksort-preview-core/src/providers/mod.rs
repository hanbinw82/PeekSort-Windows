pub mod binary_inspector;
pub mod geometry;
pub mod gguf;
pub mod parquet;
pub mod safetensors;
pub mod torrent;
pub mod virtual_hex;
pub mod virtual_text;

pub use binary_inspector::{inspect_binary, BinaryFormatKind, BinaryInspection};
pub use geometry::{
    inspect_geometry, BoundingBox3D, GeometryInspection, GEOMETRY_MAX_READ_BYTES,
    MAX_PREVIEW_SEGMENTS_2D,
};
pub use gguf::{inspect_gguf, GgufInspection};
pub use parquet::{
    decompress_snappy_raw, inspect_parquet, ParquetColumnInfo, ParquetInspection,
    MAX_DECOMPRESSED_PAGE_BYTES,
};
pub use safetensors::{inspect_safetensors, SafetensorsInspection, TensorSummary};
pub use torrent::{inspect_torrent, TorrentFileEntry, TorrentInspection};
pub use virtual_hex::{
    HexRow, VirtualHexInspector, VirtualHexWindow, DEFAULT_HEX_BYTES_PER_ROW,
    DEFAULT_HEX_WINDOW_BYTES, MAX_HEX_BYTES_PER_ROW, MAX_HEX_WINDOW_BYTES, MIN_HEX_BYTES_PER_ROW,
};
pub use virtual_text::{
    DetectedEncoding, LineEndingStyle, VirtualTextOptions, VirtualTextViewportProvider,
    VirtualTextWindow, DEFAULT_VIRTUAL_TEXT_MAX_LINES, DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES,
    MAX_VIRTUAL_TEXT_WINDOW_BYTES,
};
