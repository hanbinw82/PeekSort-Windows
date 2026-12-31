use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanFileType {
    Images,
    Videos,
    Audio,
    Documents,
    Archives,
    Installers,
    Design,
    PlainText,
    Other,
}

impl ScanFileType {
    pub fn all() -> &'static [ScanFileType] {
        &[
            Self::Images,
            Self::Videos,
            Self::Audio,
            Self::Documents,
            Self::Archives,
            Self::Installers,
            Self::Design,
            Self::PlainText,
            Self::Other,
        ]
    }

    pub fn default_enabled() -> Vec<ScanFileType> {
        vec![
            Self::Images,
            Self::Videos,
            Self::Audio,
            Self::Documents,
            Self::Archives,
            Self::Installers,
        ]
    }

    pub fn from_category(cat: FileCategory) -> Self {
        match cat {
            FileCategory::Image => Self::Images,
            FileCategory::Video => Self::Videos,
            FileCategory::Audio => Self::Audio,
            FileCategory::Document | FileCategory::Spreadsheet => Self::Documents,
            FileCategory::Archive => Self::Archives,
            FileCategory::Installer => Self::Installers,
            FileCategory::Design => Self::Design,
            FileCategory::PlainText => Self::PlainText,
            FileCategory::Other => Self::Other,
        }
    }
}

impl From<peeksort_preview_core::ScanFileType> for ScanFileType {
    fn from(value: peeksort_preview_core::ScanFileType) -> Self {
        match value {
            peeksort_preview_core::ScanFileType::Images => Self::Images,
            peeksort_preview_core::ScanFileType::Videos => Self::Videos,
            peeksort_preview_core::ScanFileType::Audio => Self::Audio,
            peeksort_preview_core::ScanFileType::Documents => Self::Documents,
            peeksort_preview_core::ScanFileType::Archives => Self::Archives,
            peeksort_preview_core::ScanFileType::Installers => Self::Installers,
            peeksort_preview_core::ScanFileType::Design => Self::Design,
            peeksort_preview_core::ScanFileType::PlainText => Self::PlainText,
            peeksort_preview_core::ScanFileType::Other => Self::Other,
        }
    }
}

impl From<ScanFileType> for peeksort_preview_core::ScanFileType {
    fn from(value: ScanFileType) -> Self {
        match value {
            ScanFileType::Images => Self::Images,
            ScanFileType::Videos => Self::Videos,
            ScanFileType::Audio => Self::Audio,
            ScanFileType::Documents => Self::Documents,
            ScanFileType::Archives => Self::Archives,
            ScanFileType::Installers => Self::Installers,
            ScanFileType::Design => Self::Design,
            ScanFileType::PlainText => Self::PlainText,
            ScanFileType::Other => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileCategory {
    Image,
    Document,
    Spreadsheet,
    Video,
    Audio,
    Archive,
    Installer,
    Design,
    PlainText,
    Other,
}

impl From<peeksort_preview_core::FileCategory> for FileCategory {
    fn from(value: peeksort_preview_core::FileCategory) -> Self {
        match value {
            peeksort_preview_core::FileCategory::Image => Self::Image,
            peeksort_preview_core::FileCategory::Document => Self::Document,
            peeksort_preview_core::FileCategory::Spreadsheet => Self::Spreadsheet,
            peeksort_preview_core::FileCategory::Video => Self::Video,
            peeksort_preview_core::FileCategory::Audio => Self::Audio,
            peeksort_preview_core::FileCategory::Archive => Self::Archive,
            peeksort_preview_core::FileCategory::Installer => Self::Installer,
            peeksort_preview_core::FileCategory::Design => Self::Design,
            peeksort_preview_core::FileCategory::PlainText => Self::PlainText,
            peeksort_preview_core::FileCategory::Other => Self::Other,
        }
    }
}

impl From<FileCategory> for peeksort_preview_core::FileCategory {
    fn from(value: FileCategory) -> Self {
        match value {
            FileCategory::Image => Self::Image,
            FileCategory::Document => Self::Document,
            FileCategory::Spreadsheet => Self::Spreadsheet,
            FileCategory::Video => Self::Video,
            FileCategory::Audio => Self::Audio,
            FileCategory::Archive => Self::Archive,
            FileCategory::Installer => Self::Installer,
            FileCategory::Design => Self::Design,
            FileCategory::PlainText => Self::PlainText,
            FileCategory::Other => Self::Other,
        }
    }
}

impl FileCategory {
    /// Delegates extension classification to the shared cross-platform `FormatRegistry`
    /// (`SharedPreviewEngine/formats.json`), guaranteeing 100% parity with macOS.
    pub fn from_extension(ext: &str) -> Self {
        peeksort_preview_core::FormatRegistry::global()
            .category_for_extension(ext)
            .into()
    }
}

/// Returns the 5 canonical user-persona scan-type presets from `SharedPreviewEngine/formats.json`.
pub fn canonical_persona_presets() -> Vec<peeksort_preview_core::PersonaPreset> {
    peeksort_preview_core::FormatRegistry::global()
        .persona_presets()
        .to_vec()
}

/// Returns whether an extension represents a document/project package bundle
/// (e.g. `pages`, `key`, `numbers`, `logicx`, `band`, `scriv`, `textbundle`, `notability`).
pub fn is_document_package_extension(ext: &str) -> bool {
    peeksort_preview_core::FormatRegistry::global().is_document_package(ext)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FileStatus {
    Pending,
    Trashed,
    Archived,
}

impl<'de> Deserialize<'de> for FileStatus {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "trashed" => Ok(FileStatus::Trashed),
            "archived" => Ok(FileStatus::Archived),
            // Smoothly migrate legacy kept/deferred/pendingSort to Pending (1:1 with macOS DecisionStatus)
            "pending" | "kept" | "deferred" | "pendingSort" => Ok(FileStatus::Pending),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["pending", "trashed", "archived"],
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudSyncStatus {
    Local,
    CloudOnly,
    Synced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineageHint {
    pub kind: String, // "extractedArchive" | "exportedPDF" | "rawJpgPair" | "alreadyInstalled"
    pub related_name: String,
    #[serde(default)]
    pub related_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageExifSummary {
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub focal_length_mm: Option<String>,
    pub aperture: Option<String>,
    pub shutter_speed: Option<String>,
    pub iso: Option<u32>,
    pub captured_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileItem {
    pub id: String,
    pub path: String,
    pub name: String,
    pub extension: String,
    pub parent_path: String,
    pub parent_name: String,
    #[serde(default)]
    pub relative_breadcrumb: String,
    pub size_bytes: u64,
    pub modified_at: i64,
    pub last_opened_at: Option<i64>,
    pub category: FileCategory,
    pub status: FileStatus,
    pub is_screenshot: bool,
    pub download_origin: Option<String>,
    pub cloud_provider: Option<String>,
    pub cloud_status: CloudSyncStatus,
    pub tags: Vec<String>,
    pub lineage_hint: Option<LineageHint>,
    pub group_id: Option<String>,
    pub is_recommended_keep: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComparisonGroupKind {
    ExactDuplicate,
    VersionSeries,
    SimilarImage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonGroup {
    pub id: String,
    pub kind: ComparisonGroupKind,
    pub title: String,
    pub item_ids: Vec<String>,
    pub recommended_keep_id: String,
    pub reclaimable_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanMode {
    FullDisk,
    AllPresets,
    Preset,
    CustomFolder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedIMApp {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedCloudDrive {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HotSpotPreset {
    pub id: String,
    pub title_key: String,
    pub display_name: String,
    pub icon: String,
    pub paths: Vec<String>,
    pub requires_im_warning: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub scanned_items: usize,
    pub scanned_bytes: u64,
    pub current_root_name: String,
    pub latest_file_name: String,
    pub recent_trail: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanRequest {
    pub mode: ScanMode,
    pub roots: Vec<String>,
    pub enabled_types: Vec<ScanFileType>,
    pub custom_extensions: Vec<String>,
    pub excluded_patterns: Vec<String>,
    pub min_size_mb: u64,
    pub include_im: bool,
    pub include_external_volumes: bool,
    pub include_cloud_drives: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub items: Vec<FileItem>,
    pub groups: Vec<ComparisonGroup>,
    pub total_bytes: u64,
    pub scanned_roots: Vec<String>,
    #[serde(default)]
    pub unreadable_roots: Vec<String>,
    pub duration_ms: u64,
}

// MARK: - Undo Transactions

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UndoActionType {
    TrashSingle,
    TrashBatch,
    TrashFolder,
    TrashComparisonSplit,
    ArchiveMove,
    Rename,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoRecord {
    pub item_id: String,
    pub original_path: String,
    pub resulting_path: Option<String>,
    pub recycle_info_path: Option<String>, // Windows $Ixxxxxx metadata file for clean atomic undo/empty
    pub previous_status: FileStatus,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoTransaction {
    pub id: String,
    pub action_type: UndoActionType,
    pub summary: String,
    pub records: Vec<UndoRecord>,
    pub timestamp: i64,
    pub is_reverted: bool,
}

impl UndoTransaction {
    pub fn is_trash_action(&self) -> bool {
        matches!(
            self.action_type,
            UndoActionType::TrashSingle
                | UndoActionType::TrashBatch
                | UndoActionType::TrashFolder
                | UndoActionType::TrashComparisonSplit
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevertResult {
    pub transaction: UndoTransaction,
    pub restored_count: usize,
    pub missing_count: usize,
    #[serde(default)]
    pub restored_item_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmptyTrashResult {
    pub removed_count: usize,
    pub missing_count: usize,
    pub freed_bytes: u64,
    #[serde(default)]
    pub cleared_item_ids: Vec<String>,
}

// MARK: - Preview Payloads (All 22 PeekSort variants)

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetPreview {
    pub id: usize,
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total_estimated_rows: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntry {
    pub id: String,
    pub path: String,
    pub is_directory: bool,
    pub uncompressed_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoKeyframe {
    pub id: usize,
    pub timestamp_seconds: f64,
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoFallbackResult {
    pub duration_seconds: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub codec_name: Option<String>,
    pub decoder_backend: String, // "mediaFoundation" | "ffmpeg" | "shell"
    pub keyframes: Vec<VideoKeyframe>,
    pub playable_proxy_path: Option<String>,
    pub ffmpeg_available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpubBookPreview {
    pub title: String,
    pub author: Option<String>,
    #[serde(default)]
    pub publisher: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    pub language: Option<String>,
    pub chapters: Vec<String>,
    pub excerpt: Option<String>,
    pub cover_data_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XMindOutlineNode {
    pub id: String,
    pub title: String,
    pub depth: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XMindPreview {
    pub sheet_title: String,
    pub outline: Vec<XMindOutlineNode>,
    pub total_nodes: usize,
    #[serde(default)]
    pub thumbnail_data_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailMessagePreview {
    pub subject: String,
    pub from: Option<String>,
    pub to: Option<String>,
    pub date: Option<String>,
    pub plain_text_body: Option<String>,
    pub html_body: Option<String>,
    pub attachments: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredDataNode {
    pub id: String,
    pub key: Option<String>,
    pub kind: String, // "object" | "array" | "string" | "number" | "bool" | "null" | "data" | "date"
    pub value_text: String,
    pub child_count: Option<usize>,
    pub children: Vec<StructuredDataNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredDataResult {
    pub format_label: String,
    pub root_nodes: Vec<StructuredDataNode>,
    pub pretty_lines: Vec<String>,
    pub total_node_count: usize,
    pub truncated: bool,
    pub encoding_name: String,
    pub summary_snippet: Option<String>,
    pub sqlite_tables: Option<Vec<SheetPreview>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleCue {
    pub index: usize,
    pub time_range: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InfoCardField {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredInfoCard {
    pub title: String,
    pub subtitle: Option<String>,
    pub badge: String,
    pub fields: Vec<InfoCardField>,
    pub preview_image_data_url: Option<String>,
    pub installed_hint: Option<String>,
    #[serde(default)]
    pub action_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownBlock {
    pub id: usize,
    pub kind: String, // "heading" | "paragraph" | "code" | "quote" | "list" | "table" | "hr"
    pub level: Option<u8>,
    pub language: Option<String>,
    pub text: String,
    pub items: Option<Vec<String>>,
    pub table_headers: Option<Vec<String>>,
    pub table_rows: Option<Vec<Vec<String>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PreviewPayload {
    CloudPlaceholder {
        filename: String,
        size_bytes: u64,
        cloud_provider: Option<String>,
    },
    Image {
        path: String,
        pixel_width: Option<u32>,
        pixel_height: Option<u32>,
        color_model: Option<String>,
        frame_count: usize,
        is_animated: bool,
        exif: Option<ImageExifSummary>,
        embedded_preview_data_url: Option<String>,
        #[serde(default)]
        shell_thumbnail_data_url: Option<String>,
    },
    Svg {
        path: String,
        source_lines: Vec<String>,
        truncated: bool,
        encoding_name: String,
    },
    Spreadsheet {
        path: String,
        sheets: Vec<SheetPreview>,
    },
    Document {
        path: String,
        format_label: String,
        is_pdf: bool,
        page_count: Option<usize>,
        snippet: Option<String>,
        embedded_thumbnail_data_url: Option<String>,
        #[serde(default)]
        shell_thumbnail_data_url: Option<String>,
    },
    RichText {
        path: String,
        plain_text_snippet: Option<String>,
    },
    Epub {
        path: String,
        book: EpubBookPreview,
    },
    Xmind {
        path: String,
        mind_map: XMindPreview,
    },
    Email {
        path: String,
        message: EmailMessagePreview,
    },
    Font {
        path: String,
        format: String,
        family_name: String,
        #[serde(default)]
        style_name: Option<String>,
        #[serde(default)]
        post_script_name: Option<String>,
        #[serde(default)]
        glyph_count: Option<usize>,
    },
    Model3D {
        path: String,
        format: String,
        vertex_count: Option<usize>,
        face_count: Option<usize>,
    },
    GeometryWireframe {
        path: String,
        format: String,
        file_size_bytes: u64,
        vertex_count: Option<u64>,
        face_count: Option<u64>,
        entity_count: Option<u64>,
        layer_count: Option<u64>,
        bounding_box: Option<peeksort_preview_core::BoundingBox3D>,
        is_estimated: bool,
        units: Option<String>,
        fields: Vec<InfoCardField>,
        #[serde(rename = "previewSegments2D")]
        preview_segments_2d: Vec<[f64; 4]>,
    },
    StructuredData {
        path: String,
        result: StructuredDataResult,
    },
    Subtitle {
        path: String,
        cues: Vec<SubtitleCue>,
        source_lines: Vec<String>,
        truncated: bool,
        encoding_name: String,
    },
    InfoCard {
        path: String,
        card: StructuredInfoCard,
        source_lines: Vec<String>,
        truncated: bool,
        encoding_name: String,
    },
    Video {
        path: String,
        duration_seconds: f64,
        width: Option<u32>,
        height: Option<u32>,
        keyframes: Vec<VideoKeyframe>,
        #[serde(default)]
        shell_thumbnail_data_url: Option<String>,
    },
    Audio {
        path: String,
        duration_seconds: f64,
        waveform_peaks: Vec<f32>,
        leading_silence_seconds: f64,
    },
    Archive {
        path: String,
        entries: Vec<ArchiveEntry>,
        total_uncompressed_bytes: u64,
        is_encrypted: bool,
        format_note: Option<String>,
        can_inspect_entries: bool,
    },
    Design {
        path: String,
        format: String,
        pixel_width: Option<u32>,
        pixel_height: Option<u32>,
        is_pdf_compatible: bool,
        embedded_thumbnail_data_url: Option<String>,
        #[serde(default)]
        shell_thumbnail_data_url: Option<String>,
    },
    Html {
        path: String,
        title: Option<String>,
        source_lines: Vec<String>,
        extracted_text: Option<String>,
        truncated: bool,
        encoding_name: String,
        inline_html: Option<String>,
    },
    Markdown {
        path: String,
        blocks: Vec<MarkdownBlock>,
        source_lines: Vec<String>,
        extracted_text: Option<String>,
        truncated: bool,
        encoding_name: String,
    },
    PlainText {
        path: String,
        lines: Vec<String>,
        truncated: bool,
        encoding_name: String,
        character_count: usize,
        is_prose_document: bool,
    },
    MetadataFallback {
        path: String,
        #[serde(default)]
        shell_thumbnail_data_url: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ArchiveEntryPreviewContent {
    Pdf {
        temp_file_path: String,
        page_count: Option<usize>,
        snippet: Option<String>,
    },
    Spreadsheet {
        sheets: Vec<SheetPreview>,
        format_label: String,
    },
    Document {
        format_label: String,
        page_count: Option<usize>,
        snippet: Option<String>,
        embedded_thumbnail_data_url: Option<String>,
    },
    Image {
        data_url: String,
        pixel_width: Option<u32>,
        pixel_height: Option<u32>,
        format_label: String,
    },
    Markdown {
        blocks: Vec<MarkdownBlock>,
        source_lines: Vec<String>,
        truncated: bool,
        encoding_name: String,
    },
    Html {
        title: Option<String>,
        source_lines: Vec<String>,
        inline_html: Option<String>,
        truncated: bool,
        encoding_name: String,
    },
    PlainText {
        lines: Vec<String>,
        truncated: bool,
        encoding_name: String,
        character_count: usize,
        is_prose_document: bool,
    },
    NestedArchive {
        entries: Vec<ArchiveEntry>,
        total_uncompressed_bytes: u64,
        is_encrypted: bool,
        format_label: String,
    },
    Unsupported {
        reason: String,
    },
}

// MARK: - Settings, Key Bindings, License & Directory Listing

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyBindingConfig {
    pub map: HashMap<String, String>,
}

impl Default for KeyBindingConfig {
    fn default() -> Self {
        let mut map = HashMap::new();
        map.insert("trashCurrent".into(), "d".into());
        map.insert("openArchivePicker".into(), "m".into());
        map.insert("undoAtomic".into(), "z".into());
        map.insert("focusFilter".into(), "/".into());
        map.insert("nextFile".into(), "j".into());
        map.insert("previousFile".into(), "k".into());
        map.insert("cycleStageTabPrevious".into(), "h".into());
        map.insert("cycleStageTabNext".into(), "l".into());
        Self { map }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersistedSettings {
    pub appearance_mode: String, // "light" | "system" | "dark"
    pub language_code: String,   // "system" | "en" | "ja" | "ko" | "zh-Hant" | "de" | "fr" | "zh-Hans"
    pub min_size_mb: u64,
    pub dormant_threshold_days: u32,
    pub scan_mode: ScanMode,
    pub full_scan_include_im: bool,
    pub full_scan_include_external_volumes: bool,
    pub full_scan_include_cloud_drives: bool,
    pub warn_before_trashing_cloud_files: bool,
    pub enabled_hot_spot_ids: Vec<String>,
    pub custom_scan_root_paths: Vec<String>,
    pub active_custom_folder_paths: Vec<String>,
    pub excluded_patterns: Vec<String>,
    pub enabled_scan_types: Vec<ScanFileType>,
    pub custom_scan_extensions: Vec<String>,
    pub key_bindings: KeyBindingConfig,
    pub has_completed_onboarding: bool,
    pub recent_archive_paths: Vec<String>,
    pub pinned_archive_paths: Vec<String>,
    pub left_sidebar_width: f64,
    pub right_list_width: f64,
    pub is_left_sidebar_collapsed: bool,
    pub is_right_list_collapsed: bool,
    pub sort_order: String,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            appearance_mode: "light".into(),
            language_code: "system".into(),
            min_size_mb: 0,
            dormant_threshold_days: 30,
            scan_mode: ScanMode::Preset,
            full_scan_include_im: false,
            full_scan_include_external_volumes: true,
            full_scan_include_cloud_drives: false,
            warn_before_trashing_cloud_files: true,
            enabled_hot_spot_ids: vec!["downloads".into(), "desktop".into()],
            custom_scan_root_paths: vec![],
            active_custom_folder_paths: vec![],
            excluded_patterns: vec!["Projects".into(), ".git".into(), "node_modules".into()],
            enabled_scan_types: ScanFileType::default_enabled(),
            custom_scan_extensions: vec![],
            key_bindings: KeyBindingConfig::default(),
            has_completed_onboarding: false,
            recent_archive_paths: vec![],
            pinned_archive_paths: vec![],
            left_sidebar_width: 276.0,
            right_list_width: 340.0,
            is_left_sidebar_collapsed: false,
            is_right_list_collapsed: false,
            sort_order: "sizeDesc".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
    pub has_children: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickLocation {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub title_key: Option<String>,
    #[serde(default)]
    pub section: String, // "favorites" | "locations" | "others"
    pub path: String,
    pub icon: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentSnapshot {
    pub platform: String, // "windows" | "macos" | "linux"
    pub home_dir: String,
    pub presets: Vec<HotSpotPreset>,
    pub im_apps: Vec<DetectedIMApp>,
    pub cloud_drives: Vec<DetectedCloudDrive>,
    pub external_volumes: Vec<String>,
    pub quick_locations: Vec<QuickLocation>,
    #[serde(default)]
    pub keyboard_layout: String, // "ansiQWERTY" | "jis" | "isoQWERTZ" | "isoAZERTY"
}

pub fn file_ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_preview_enums_with_camel_case_fields() {
        let img = PreviewPayload::Image {
            path: "C:\\test.png".into(),
            pixel_width: Some(1920),
            pixel_height: Some(1080),
            color_model: Some("RGBA".into()),
            frame_count: 1,
            is_animated: false,
            exif: None,
            embedded_preview_data_url: None,
            shell_thumbnail_data_url: Some("data:image/png;base64,AA==".into()),
        };
        let img_json = serde_json::to_value(&img).unwrap();
        assert_eq!(img_json["type"], "image");
        assert_eq!(img_json["pixelWidth"], 1920);
        assert_eq!(img_json["pixelHeight"], 1080);
        assert_eq!(img_json["frameCount"], 1);
        assert_eq!(img_json["isAnimated"], false);
        assert_eq!(img_json["shellThumbnailDataUrl"], "data:image/png;base64,AA==");
        assert!(img_json.get("pixel_width").is_none());
        assert!(img_json.get("shell_thumbnail_data_url").is_none());

        let doc = PreviewPayload::Document {
            path: "C:\\a.pdf".into(),
            format_label: "PDF".into(),
            is_pdf: true,
            page_count: Some(5),
            snippet: None,
            embedded_thumbnail_data_url: None,
            shell_thumbnail_data_url: None,
        };
        let doc_json = serde_json::to_value(&doc).unwrap();
        assert_eq!(doc_json["type"], "document");
        assert_eq!(doc_json["formatLabel"], "PDF");
        assert_eq!(doc_json["isPdf"], true);
        assert_eq!(doc_json["pageCount"], 5);
        assert!(doc_json.get("is_pdf").is_none());

        let entry = ArchiveEntryPreviewContent::Pdf {
            temp_file_path: "C:\\tmp\\doc.pdf".into(),
            page_count: Some(3),
            snippet: None,
        };
        let entry_json = serde_json::to_value(&entry).unwrap();
        assert_eq!(entry_json["type"], "pdf");
        assert_eq!(entry_json["tempFilePath"], "C:\\tmp\\doc.pdf");
        assert_eq!(entry_json["pageCount"], 3);
        assert!(entry_json.get("temp_file_path").is_none());
    }

    #[test]
    fn extension_classification_matches_shared_formats_json_100_percent() {
        let registry = peeksort_preview_core::FormatRegistry::global();
        assert!(registry.format_count() >= 400);

        for spec in registry.all_formats() {
            let win_cat = FileCategory::from_extension(&spec.ext);
            let core_cat: FileCategory = spec.category.into();
            assert_eq!(
                win_cat, core_cat,
                "category mismatch for extension '.{}'",
                spec.ext
            );

            let win_scan = ScanFileType::from_category(win_cat);
            let core_scan: ScanFileType = spec.category.to_scan_file_type().into();
            assert_eq!(
                win_scan, core_scan,
                "scan type mismatch for extension '.{}'",
                spec.ext
            );

            assert_eq!(
                is_document_package_extension(&spec.ext),
                spec.is_document_package,
                "document package flag mismatch for extension '.{}'",
                spec.ext
            );
        }

        // Guardrail regressions & Phase 1 highlights
        assert_eq!(FileCategory::from_extension("ts"), FileCategory::PlainText);
        assert_eq!(FileCategory::from_extension("mm"), FileCategory::PlainText);
        assert_eq!(FileCategory::from_extension("torrent"), FileCategory::Archive);
        assert_eq!(FileCategory::from_extension("gguf"), FileCategory::Installer);
        assert_eq!(FileCategory::from_extension("safetensors"), FileCategory::Installer);
        assert_eq!(FileCategory::from_extension("parquet"), FileCategory::Spreadsheet);
        assert_eq!(FileCategory::from_extension("ofd"), FileCategory::Document);
        assert_eq!(FileCategory::from_extension("3mf"), FileCategory::Design);
        assert_eq!(FileCategory::from_extension("pcapng"), FileCategory::Other);
        assert!(is_document_package_extension("logicx"));
        assert!(is_document_package_extension("textbundle"));
        assert!(is_document_package_extension("notability"));
        assert!(is_document_package_extension("scriv"));
        assert!(!is_document_package_extension("pdf"));
    }

    #[test]
    fn persona_presets_match_shared_formats_json_100_percent() {
        let presets = canonical_persona_presets();
        assert_eq!(presets.len(), 5);
        let ids: Vec<&str> = presets.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["daily", "photo_video", "design_3d", "dev_ai", "academic"]);

        // Parse preview-engine/formats.json directly to assert zero drift
        let raw_json = std::fs::read_to_string("../preview-engine/formats.json")
            .expect("preview-engine/formats.json must exist");
        let parsed: serde_json::Value = serde_json::from_str(&raw_json).unwrap();
        let json_presets = parsed["persona_presets"].as_array().unwrap();
        assert_eq!(json_presets.len(), presets.len());

        for (preset, json_item) in presets.iter().zip(json_presets.iter()) {
            assert_eq!(preset.id, json_item["id"].as_str().unwrap());
            assert_eq!(preset.title_en, json_item["title_en"].as_str().unwrap());
            assert_eq!(preset.title_zh, json_item["title_zh"].as_str().unwrap());
            let expected_types: Vec<&str> = json_item["enabled_scan_types"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            let serialized = serde_json::to_value(preset).unwrap();
            let actual_types: Vec<&str> = serialized["enabledScanTypes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert_eq!(actual_types, expected_types, "preset '{}' types mismatch", preset.id);
            assert_eq!(serialized["titleEn"], preset.title_en);
            assert_eq!(serialized["titleZh"], preset.title_zh);
            assert!(serialized.get("enabled_scan_types").is_none());
        }
    }
}
