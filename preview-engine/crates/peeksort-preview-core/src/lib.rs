//! PeekSort Cross-Platform Universal Preview Core (`peeksort-preview-core`).
//!
//! 100% pure local offline, zero AI, zero network calls, constant-memory O(1) first-screen design.
//! Shared directly as a Rust crate by `PeekSortWindows` (Tauri) and via C ABI (`include/peeksort_preview_core.h`)
//! by `PeekSort` (macOS Swift).

pub mod byte_source;
pub mod ffi;
pub mod format_registry;
pub mod provider;
pub mod providers;
pub mod supervisor;

pub use byte_source::{
    BudgetedByteSource, ByteSource, ByteSourceError, FileByteSource, MemoryByteSource,
    SliceByteSource,
};
pub use format_registry::{
    normalize_extension, FileCategory, FormatClassification, FormatRegistry, FormatSpec,
    MagicMatch, PersonaPreset, PreviewTier, ScanFileType, ScanTypeSpec, EMBEDDED_FORMATS_JSON,
};
pub use provider::{
    format_bytes, InfoField, PreviewError, PreviewPayload, PreviewProvider,
    PreviewProviderRegistry, PreviewResult, PreviewSource, PreviewStage,
    DEFAULT_PREVIEW_READ_BUDGET,
};
pub use providers::{
    decompress_snappy_raw, inspect_binary, inspect_geometry, inspect_gguf, inspect_parquet,
    inspect_safetensors, inspect_torrent, BinaryFormatKind, BinaryInspection, BoundingBox3D,
    DetectedEncoding, GeometryInspection, GgufInspection, HexRow, LineEndingStyle,
    ParquetColumnInfo, ParquetInspection, SafetensorsInspection, TensorSummary, TorrentFileEntry,
    TorrentInspection, VirtualHexInspector, VirtualHexWindow, VirtualTextOptions,
    VirtualTextViewportProvider, VirtualTextWindow,
};
pub use supervisor::{
    build_l4_fallback_result, read_ipc_frame, write_ipc_frame, IpcError, PostSpawnHook,
    SupervisedInspectOutcome, SupervisorConfig, SupervisorError, WorkerFailureKind, WorkerOp,
    WorkerRequest, WorkerResponse, WorkerSupervisor, DEFAULT_WORKER_MEMORY_LIMIT_MB,
    DEFAULT_WORKER_TIMEOUT, MAX_IPC_FRAME_BYTES,
};
