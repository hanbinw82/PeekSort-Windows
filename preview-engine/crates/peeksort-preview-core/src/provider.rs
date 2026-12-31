use crate::byte_source::{
    BudgetedByteSource, ByteSource, ByteSourceError, FileByteSource, MemoryByteSource,
};
use crate::format_registry::{
    normalize_extension, FileCategory, FormatClassification, FormatRegistry, MagicMatch,
    PreviewTier,
};
use crate::providers::{
    inspect_binary, inspect_geometry, inspect_gguf, inspect_parquet, inspect_safetensors,
    inspect_torrent, BinaryFormatKind, BoundingBox3D, ParquetColumnInfo, TorrentFileEntry,
    VirtualTextOptions, VirtualTextViewportProvider, VirtualTextWindow,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;
use thiserror::Error;

/// Default O(1) read budget per preview inspection (2 MiB, per ARCHITECTURE.md Section 6.1).
pub const DEFAULT_PREVIEW_READ_BUDGET: u64 = 2 * 1024 * 1024;

/// Errors emitted during preview resolution.
#[derive(Debug, Error)]
pub enum PreviewError {
    #[error(transparent)]
    ByteSource(#[from] ByteSourceError),

    #[error("no preview provider could inspect source '{0}'")]
    NoProviderMatched(String),
}

/// Two-stage progressive preview lifecycle (matches ARCHITECTURE.md Section 3 & 6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewStage {
    Initial,
    Refined,
}

/// Human-readable key-value field suitable for macOS InfoCard / Windows Inspector panels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InfoField {
    pub label: String,
    pub value: String,
}

impl InfoField {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
        }
    }
}

/// Frozen Phase 1 tagged `PreviewPayload` contract (matches ARCHITECTURE.md Section 6.2).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PreviewPayload {
    VirtualText {
        window: VirtualTextWindow,
        language_hint: Option<String>,
    },
    InfoCard {
        badge: String,
        title: String,
        subtitle: Option<String>,
        fields: Vec<InfoField>,
        items: Vec<String>,
    },
    Torrent {
        name: String,
        total_bytes: u64,
        file_count: usize,
        announce: Option<String>,
        comment: Option<String>,
        created_at: Option<i64>,
        files: Vec<TorrentFileEntry>,
        truncated: bool,
    },
    Parquet {
        valid: bool,
        file_size_bytes: u64,
        footer_length: u32,
        footer_length_bytes: u32,
        valid_header_magic: bool,
        valid_footer_magic: bool,
        version: Option<i32>,
        num_rows: Option<i64>,
        row_group_count: Option<usize>,
        created_by: Option<String>,
        total_compressed_bytes: Option<i64>,
        total_uncompressed_bytes: Option<i64>,
        columns: Vec<ParquetColumnInfo>,
        key_value_metadata: Vec<InfoField>,
        headers: Vec<String>,
        sample_rows: Vec<Vec<String>>,
        fields: Vec<InfoField>,
    },
    GeometrySummary {
        format: String,
        file_size_bytes: u64,
        vertex_count: u64,
        face_count: u64,
        entity_count: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        layer_count: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        bounding_box: Option<BoundingBox3D>,
        is_estimated: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        units: Option<String>,
        fields: Vec<InfoField>,
        #[serde(rename = "previewSegments2D")]
        preview_segments_2d: Vec<[f64; 4]>,
    },
    BinaryInspector {
        detected_format: String,
        mime_hint: Option<String>,
        magic_hex: String,
        architecture: Option<String>,
        fields: Vec<InfoField>,
    },
    Unsupported {
        reason: String,
    },
}

/// Envelope returned by [`PreviewProviderRegistry::inspect`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewResult {
    pub provider_id: String,
    pub tier: PreviewTier,
    pub stage: PreviewStage,
    pub classification: FormatClassification,
    pub magic_match: Option<MagicMatch>,
    pub bytes_read: u64,
    pub elapsed_us: u64,
    pub payload: PreviewPayload,
}

/// Input descriptor for preview inspection, wrapping a [`ByteSource`] with read budget & cancellation.
pub struct PreviewSource {
    source: Arc<dyn ByteSource>,
    extension: String,
    file_name: Option<String>,
    classification: FormatClassification,
    read_budget_bytes: u64,
    cancel: Arc<AtomicBool>,
}

impl PreviewSource {
    /// Opens a file path for O(1) positioned preview inspection.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, ByteSourceError> {
        let path_ref = path.as_ref();
        let file_src = FileByteSource::open(path_ref)?;
        let file_name = path_ref
            .file_name()
            .and_then(|s| s.to_str())
            .map(ToOwned::to_owned);
        let raw_ext = path_ref
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let extension = normalize_extension(raw_ext);
        let classification = FormatRegistry::global().classify_extension(&extension);

        Ok(Self {
            source: Arc::new(file_src),
            extension,
            file_name,
            classification,
            read_budget_bytes: DEFAULT_PREVIEW_READ_BUDGET,
            cancel: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Creates an in-memory preview source (ideal for extracted archive entries & unit tests).
    pub fn from_bytes(
        bytes: impl Into<Arc<[u8]>>,
        file_name: Option<&str>,
        extension_hint: Option<&str>,
    ) -> Self {
        let ext_from_name = file_name
            .and_then(|n| Path::new(n).extension())
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let extension = normalize_extension(extension_hint.unwrap_or(ext_from_name));
        let classification = FormatRegistry::global().classify_extension(&extension);
        let mem = MemoryByteSource::new(bytes, file_name.map(ToOwned::to_owned));

        Self {
            source: Arc::new(mem),
            extension,
            file_name: file_name.map(ToOwned::to_owned),
            classification,
            read_budget_bytes: DEFAULT_PREVIEW_READ_BUDGET,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Wraps any custom [`ByteSource`].
    pub fn from_byte_source(
        source: Arc<dyn ByteSource>,
        extension_hint: Option<&str>,
    ) -> Self {
        let file_name = source.source_name().map(ToOwned::to_owned);
        let ext_from_name = file_name
            .as_deref()
            .and_then(|n| Path::new(n).extension())
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let extension = normalize_extension(extension_hint.unwrap_or(ext_from_name));
        let classification = FormatRegistry::global().classify_extension(&extension);

        Self {
            source,
            extension,
            file_name,
            classification,
            read_budget_bytes: DEFAULT_PREVIEW_READ_BUDGET,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn with_budget(mut self, max_bytes: u64) -> Self {
        if max_bytes > 0 {
            self.read_budget_bytes = max_bytes;
        }
        self
    }

    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = cancel;
        self
    }

    pub fn len(&self) -> u64 {
        self.source.len()
    }

    pub fn is_empty(&self) -> bool {
        self.source.is_empty()
    }

    pub fn extension(&self) -> &str {
        &self.extension
    }

    pub fn file_name(&self) -> Option<&str> {
        self.file_name.as_deref()
    }

    pub fn classification(&self) -> &FormatClassification {
        &self.classification
    }

    pub fn read_budget_bytes(&self) -> u64 {
        self.read_budget_bytes
    }

    pub fn cancel_token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    /// Creates a [`BudgetedByteSource`] enforcing both per-provider cap and overall source budget.
    pub fn budgeted(&self, provider_cap: u64) -> BudgetedByteSource<Arc<dyn ByteSource>> {
        let effective = provider_cap.min(self.read_budget_bytes);
        BudgetedByteSource::with_cancel(
            Arc::clone(&self.source),
            effective,
            Arc::clone(&self.cancel),
        )
    }
}

/// Extensible preview provider contract across L1–L4 tiers.
pub trait PreviewProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn tier(&self) -> PreviewTier;
    fn priority(&self) -> i32;
    fn can_handle(&self, source: &PreviewSource, magic: Option<&MagicMatch>) -> bool;
    fn inspect(
        &self,
        source: &PreviewSource,
        budgeted: &BudgetedByteSource<Arc<dyn ByteSource>>,
    ) -> Result<Option<(PreviewStage, PreviewPayload)>, PreviewError>;
}

/// Priority-ordered 4-tier preview dispatch registry.
pub struct PreviewProviderRegistry {
    providers: Vec<Box<dyn PreviewProvider>>,
}

impl Default for PreviewProviderRegistry {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl PreviewProviderRegistry {
    /// Creates a registry populated with all Phase 1 O(1) Rust providers + L4 fallback.
    pub fn with_defaults() -> Self {
        let mut reg = Self {
            providers: Vec::new(),
        };
        reg.register(Box::new(GgufPreviewProvider));
        reg.register(Box::new(SafetensorsPreviewProvider));
        reg.register(Box::new(TorrentPreviewProvider));
        reg.register(Box::new(ParquetPreviewProvider));
        reg.register(Box::new(GeometryPreviewProvider));
        reg.register(Box::new(VirtualTextPreviewProvider));
        reg.register(Box::new(BinaryInspectorPreviewProvider));
        reg
    }

    /// Registers a provider, keeping deterministic order: tier ascending (`L1 -> L4`), priority descending.
    pub fn register(&mut self, provider: Box<dyn PreviewProvider>) {
        self.providers.push(provider);
        self.providers.sort_by(|a, b| {
            a.tier()
                .cmp(&b.tier())
                .then_with(|| b.priority().cmp(&a.priority()))
        });
    }

    /// Inspects a file path through the 4-tier fallback chain.
    pub fn inspect_path(&self, path: impl AsRef<Path>) -> Result<PreviewResult, PreviewError> {
        let source = PreviewSource::from_path(path)?;
        self.inspect(&source)
    }

    /// Runs magic sniffing + priority provider fallback chain with strict O(1) read budgets.
    pub fn inspect(&self, source: &PreviewSource) -> Result<PreviewResult, PreviewError> {
        let start = Instant::now();
        let budgeted = source.budgeted(source.read_budget_bytes());
        let magic_match = FormatRegistry::sniff_source(&budgeted)?;

        for provider in &self.providers {
            if !provider.can_handle(source, magic_match.as_ref()) {
                continue;
            }
            if let Some((stage, payload)) = provider.inspect(source, &budgeted)? {
                return Ok(PreviewResult {
                    provider_id: provider.id().to_owned(),
                    tier: provider.tier(),
                    stage,
                    classification: source.classification().clone(),
                    magic_match,
                    bytes_read: budgeted.bytes_read(),
                    elapsed_us: start.elapsed().as_micros() as u64,
                    payload,
                });
            }
        }

        Ok(PreviewResult {
            provider_id: "core.unsupported".to_owned(),
            tier: PreviewTier::L4,
            stage: PreviewStage::Initial,
            classification: source.classification().clone(),
            magic_match,
            bytes_read: budgeted.bytes_read(),
            elapsed_us: start.elapsed().as_micros() as u64,
            payload: PreviewPayload::Unsupported {
                reason: "no preview provider matched".to_owned(),
            },
        })
    }
}

// ============================================================================
// Built-in Phase 1 O(1) Providers
// ============================================================================

pub struct GgufPreviewProvider;

impl PreviewProvider for GgufPreviewProvider {
    fn id(&self) -> &'static str {
        "core.gguf"
    }

    fn tier(&self) -> PreviewTier {
        PreviewTier::L2
    }

    fn priority(&self) -> i32 {
        100
    }

    fn can_handle(&self, source: &PreviewSource, magic: Option<&MagicMatch>) -> bool {
        source.extension() == "gguf" || magic.is_some_and(|m| m.format_id == "gguf")
    }

    fn inspect(
        &self,
        source: &PreviewSource,
        budgeted: &BudgetedByteSource<Arc<dyn ByteSource>>,
    ) -> Result<Option<(PreviewStage, PreviewPayload)>, PreviewError> {
        let Some(info) = inspect_gguf(budgeted)? else {
            return Ok(None);
        };
        let title = info
            .name
            .clone()
            .or_else(|| source.file_name().map(ToOwned::to_owned))
            .unwrap_or_else(|| "GGUF Model".to_owned());
        let subtitle = Some(format!(
            "GGUF v{} · {} tensors",
            info.version, info.tensor_count
        ));

        let mut fields = Vec::new();
        if let Some(ref arch) = info.architecture {
            fields.push(InfoField::new("Architecture", arch.clone()));
        }
        if let Some(ref q) = info.quantization {
            fields.push(InfoField::new("Quantization", q.clone()));
        }
        if let Some(ref p) = info.parameter_hint {
            fields.push(InfoField::new("Parameters", p.clone()));
        }
        if let Some(ctx) = info.context_length {
            fields.push(InfoField::new("Context Length", ctx.to_string()));
        }
        if let Some(emb) = info.embedding_length {
            fields.push(InfoField::new("Embedding Dim", emb.to_string()));
        }
        if let Some(blocks) = info.block_count {
            fields.push(InfoField::new("Layers", blocks.to_string()));
        }
        fields.push(InfoField::new("Tensor Count", info.tensor_count.to_string()));
        fields.push(InfoField::new("Metadata KV", info.kv_count.to_string()));
        fields.push(InfoField::new("File Size", format_bytes(info.file_size_bytes)));

        let items = info
            .metadata
            .iter()
            .take(12)
            .map(|(k, v)| format!("{k} = {v}"))
            .collect();

        Ok(Some((
            PreviewStage::Initial,
            PreviewPayload::InfoCard {
                badge: "GGUF".to_owned(),
                title,
                subtitle,
                fields,
                items,
            },
        )))
    }
}

pub struct SafetensorsPreviewProvider;

impl PreviewProvider for SafetensorsPreviewProvider {
    fn id(&self) -> &'static str {
        "core.safetensors"
    }

    fn tier(&self) -> PreviewTier {
        PreviewTier::L2
    }

    fn priority(&self) -> i32 {
        100
    }

    fn can_handle(&self, source: &PreviewSource, _magic: Option<&MagicMatch>) -> bool {
        source.extension() == "safetensors"
    }

    fn inspect(
        &self,
        source: &PreviewSource,
        budgeted: &BudgetedByteSource<Arc<dyn ByteSource>>,
    ) -> Result<Option<(PreviewStage, PreviewPayload)>, PreviewError> {
        let Some(info) = inspect_safetensors(budgeted)? else {
            return Ok(None);
        };
        let title = source
            .file_name()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "Safetensors Weights".to_owned());
        let subtitle = Some(if info.header_truncated {
            format!("Header {} (bounded preview)", format_bytes(info.header_length))
        } else {
            format!(
                "{} tensors · {}",
                info.tensor_count,
                format_count(info.total_parameters)
            )
        });

        let mut fields = Vec::new();
        fields.push(InfoField::new("Header Size", format_bytes(info.header_length)));
        fields.push(InfoField::new("Tensor Count", info.tensor_count.to_string()));
        if info.total_parameters > 0 {
            fields.push(InfoField::new(
                "Parameters",
                format_count(info.total_parameters),
            ));
        }
        if !info.dtype_histogram.is_empty() {
            let dtypes = info
                .dtype_histogram
                .iter()
                .map(|(k, v)| format!("{k}×{v}"))
                .collect::<Vec<_>>()
                .join(", ");
            fields.push(InfoField::new("DTypes", dtypes));
        }
        if let Some(fmt) = info.metadata.get("format") {
            fields.push(InfoField::new("Framework", fmt.clone()));
        }
        fields.push(InfoField::new("File Size", format_bytes(info.file_size_bytes)));

        let items = info
            .sample_tensors
            .iter()
            .map(|t| format!("{} [{:?}] ({})", t.name, t.shape, t.dtype))
            .collect();

        Ok(Some((
            PreviewStage::Initial,
            PreviewPayload::InfoCard {
                badge: "SAFETENSORS".to_owned(),
                title,
                subtitle,
                fields,
                items,
            },
        )))
    }
}

pub struct TorrentPreviewProvider;

impl PreviewProvider for TorrentPreviewProvider {
    fn id(&self) -> &'static str {
        "core.torrent"
    }

    fn tier(&self) -> PreviewTier {
        PreviewTier::L2
    }

    fn priority(&self) -> i32 {
        100
    }

    fn can_handle(&self, source: &PreviewSource, magic: Option<&MagicMatch>) -> bool {
        source.extension() == "torrent" || magic.is_some_and(|m| m.format_id == "torrent")
    }

    fn inspect(
        &self,
        _source: &PreviewSource,
        budgeted: &BudgetedByteSource<Arc<dyn ByteSource>>,
    ) -> Result<Option<(PreviewStage, PreviewPayload)>, PreviewError> {
        let Some(info) = inspect_torrent(budgeted)? else {
            return Ok(None);
        };
        let truncated = info.file_count > info.top_files.len();
        Ok(Some((
            PreviewStage::Initial,
            PreviewPayload::Torrent {
                name: info.name,
                total_bytes: info.total_bytes,
                file_count: info.file_count,
                announce: info.announce,
                comment: info.comment,
                created_at: info.creation_date,
                files: info.top_files,
                truncated,
            },
        )))
    }
}

pub struct ParquetPreviewProvider;

impl PreviewProvider for ParquetPreviewProvider {
    fn id(&self) -> &'static str {
        "core.parquet"
    }

    fn tier(&self) -> PreviewTier {
        PreviewTier::L2
    }

    fn priority(&self) -> i32 {
        100
    }

    fn can_handle(&self, source: &PreviewSource, magic: Option<&MagicMatch>) -> bool {
        source.extension() == "parquet" || magic.is_some_and(|m| m.format_id == "parquet")
    }

    fn inspect(
        &self,
        _source: &PreviewSource,
        budgeted: &BudgetedByteSource<Arc<dyn ByteSource>>,
    ) -> Result<Option<(PreviewStage, PreviewPayload)>, PreviewError> {
        let Some(info) = inspect_parquet(budgeted)? else {
            return Ok(None);
        };
        let mut fields = Vec::new();
        fields.push(InfoField::new(
            "Format",
            if info.encrypted_footer {
                "Apache Parquet (Encrypted Footer)".to_owned()
            } else {
                format!(
                    "Apache Parquet{}",
                    info.format_version
                        .map(|v| format!(" v{v}"))
                        .unwrap_or_default()
                )
            },
        ));
        if let Some(nr) = info.num_rows {
            fields.push(InfoField::new("Rows", nr.to_string()));
        }
        if let Some(rg) = info.row_group_count {
            fields.push(InfoField::new("Row Groups", rg.to_string()));
        }
        if let Some(cols) = info.schema_column_count {
            fields.push(InfoField::new("Columns", cols.to_string()));
        }
        if !info.sample_columns.is_empty() {
            fields.push(InfoField::new(
                "Schema Preview",
                info.sample_columns.join(", "),
            ));
        }
        if !info.compressions.is_empty() {
            fields.push(InfoField::new("Compression", info.compressions.join(", ")));
        }
        if let Some(ref creator) = info.created_by {
            fields.push(InfoField::new("Created By", creator.clone()));
        }
        fields.push(InfoField::new(
            "Footer Length",
            format_bytes(info.footer_length as u64),
        ));
        fields.push(InfoField::new("File Size", format_bytes(info.file_size_bytes)));

        let key_value_metadata = info
            .key_value_metadata
            .into_iter()
            .map(|(k, v)| InfoField::new(k, v))
            .collect();

        Ok(Some((
            PreviewStage::Initial,
            PreviewPayload::Parquet {
                valid: info.valid_magic,
                file_size_bytes: info.file_size_bytes,
                footer_length: info.footer_length,
                footer_length_bytes: info.footer_length,
                valid_header_magic: info.valid_magic,
                valid_footer_magic: info.valid_magic,
                version: info.format_version,
                num_rows: info.num_rows,
                row_group_count: info.row_group_count,
                created_by: info.created_by,
                total_compressed_bytes: info.total_compressed_bytes,
                total_uncompressed_bytes: info.total_uncompressed_bytes,
                columns: info.columns,
                key_value_metadata,
                headers: info.headers,
                sample_rows: info.sample_rows,
                fields,
            },
        )))
    }
}

pub struct GeometryPreviewProvider;

impl PreviewProvider for GeometryPreviewProvider {
    fn id(&self) -> &'static str {
        "core.geometry"
    }

    fn tier(&self) -> PreviewTier {
        PreviewTier::L2
    }

    fn priority(&self) -> i32 {
        90
    }

    fn can_handle(&self, source: &PreviewSource, _magic: Option<&MagicMatch>) -> bool {
        matches!(source.extension(), "stl" | "obj" | "ply" | "dxf" | "gcode")
    }

    fn inspect(
        &self,
        source: &PreviewSource,
        budgeted: &BudgetedByteSource<Arc<dyn ByteSource>>,
    ) -> Result<Option<(PreviewStage, PreviewPayload)>, PreviewError> {
        let Some(info) = inspect_geometry(budgeted, source.extension())? else {
            return Ok(None);
        };
        Ok(Some((
            PreviewStage::Initial,
            PreviewPayload::GeometrySummary {
                format: info.format,
                file_size_bytes: info.file_size_bytes,
                vertex_count: info.vertex_count,
                face_count: info.face_count,
                entity_count: info.entity_count,
                layer_count: info.layer_count,
                bounding_box: info.bounding_box,
                is_estimated: info.is_estimated,
                units: info.units,
                fields: info.fields,
                preview_segments_2d: info.preview_segments_2d,
            },
        )))
    }
}

pub struct VirtualTextPreviewProvider;

impl PreviewProvider for VirtualTextPreviewProvider {
    fn id(&self) -> &'static str {
        "core.virtual_text"
    }

    fn tier(&self) -> PreviewTier {
        PreviewTier::L2
    }

    fn priority(&self) -> i32 {
        50
    }

    fn can_handle(&self, source: &PreviewSource, magic: Option<&MagicMatch>) -> bool {
        if let Some(m) = magic {
            if !matches!(m.category, FileCategory::PlainText) {
                return false;
            }
        }
        matches!(source.classification().category, FileCategory::PlainText)
            || matches!(
                source.extension(),
                "csv" | "tsv" | "gcode" | "cube" | "3dl" | "fcpxml" | "opml" | "canvas"
            )
    }

    fn inspect(
        &self,
        source: &PreviewSource,
        budgeted: &BudgetedByteSource<Arc<dyn ByteSource>>,
    ) -> Result<Option<(PreviewStage, PreviewPayload)>, PreviewError> {
        let window =
            VirtualTextViewportProvider::read_window(budgeted, VirtualTextOptions::default())?;
        if window.is_binary_likely {
            return Ok(None);
        }
        let language_hint = if source.extension().is_empty() {
            None
        } else {
            Some(source.extension().to_owned())
        };
        Ok(Some((
            PreviewStage::Initial,
            PreviewPayload::VirtualText {
                window,
                language_hint,
            },
        )))
    }
}

pub struct BinaryInspectorPreviewProvider;

impl PreviewProvider for BinaryInspectorPreviewProvider {
    fn id(&self) -> &'static str {
        "core.binary_inspector"
    }

    fn tier(&self) -> PreviewTier {
        PreviewTier::L4
    }

    fn priority(&self) -> i32 {
        10
    }

    fn can_handle(&self, _source: &PreviewSource, _magic: Option<&MagicMatch>) -> bool {
        true
    }

    fn inspect(
        &self,
        _source: &PreviewSource,
        budgeted: &BudgetedByteSource<Arc<dyn ByteSource>>,
    ) -> Result<Option<(PreviewStage, PreviewPayload)>, PreviewError> {
        let info = inspect_binary(budgeted)?;
        let mime_hint = match info.kind {
            BinaryFormatKind::Pdf => Some("application/pdf".to_owned()),
            BinaryFormatKind::Sqlite => Some("application/vnd.sqlite3".to_owned()),
            BinaryFormatKind::Wasm => Some("application/wasm".to_owned()),
            BinaryFormatKind::Pcap => Some("application/vnd.tcpdump.pcap".to_owned()),
            BinaryFormatKind::PcapNg => Some("application/x-pcapng".to_owned()),
            BinaryFormatKind::ZipContainer => Some("application/zip".to_owned()),
            BinaryFormatKind::Dmg => Some("application/x-apple-diskimage".to_owned()),
            BinaryFormatKind::Qcow2 => Some("application/x-qemu-disk".to_owned()),
            BinaryFormatKind::Vmdk => Some("application/x-vmdk-disk".to_owned()),
            BinaryFormatKind::MachO | BinaryFormatKind::MachOFat => {
                Some("application/x-mach-binary".to_owned())
            }
            BinaryFormatKind::Elf => Some("application/x-executable".to_owned()),
            BinaryFormatKind::Pe => Some("application/vnd.microsoft.portable-executable".to_owned()),
            BinaryFormatKind::Unknown => None,
        };

        let architecture = info
            .details
            .get("arch")
            .or_else(|| info.details.get("architectures"))
            .cloned();

        let mut fields = Vec::new();
        fields.push(InfoField::new("Format", info.format_name.clone()));
        if let Some(ref sub) = info.sub_format {
            fields.push(InfoField::new("Subtype", sub.clone()));
        }
        fields.push(InfoField::new("File Size", format_bytes(info.file_size_bytes)));
        for (k, v) in &info.details {
            fields.push(InfoField::new(k.clone(), v.clone()));
        }

        Ok(Some((
            PreviewStage::Initial,
            PreviewPayload::BinaryInspector {
                detected_format: info.format_name,
                mime_hint,
                magic_hex: info.magic_hex,
                architecture,
                fields,
            },
        )))
    }
}

/// Formats byte counts cleanly for summary rows.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut unit = 0usize;
    while val >= 1024.0 && unit + 1 < UNITS.len() {
        val /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.2} {}", UNITS[unit])
    }
}

fn format_count(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}
