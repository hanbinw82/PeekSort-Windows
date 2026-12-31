use crate::byte_source::{ByteSource, ByteSourceError};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

/// Raw JSON embedded directly from `SharedPreviewEngine/formats.json` (Single Source of Truth).
pub const EMBEDDED_FORMATS_JSON: &str = include_str!("../../../formats.json");

/// Top-level 9 scan types matching PeekSort's `0–9` keyboard slices on macOS & Windows.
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
    pub const ALL: &'static [ScanFileType] = &[
        Self::Images,
        Self::Videos,
        Self::Audio,
        Self::Documents,
        Self::Archives,
        Self::Installers,
        Self::Design,
        Self::PlainText,
        Self::Other,
    ];

    pub const DEFAULT_ENABLED: &'static [ScanFileType] = &[
        Self::Images,
        Self::Videos,
        Self::Audio,
        Self::Documents,
        Self::Archives,
        Self::Installers,
    ];

    pub fn from_category(category: FileCategory) -> Self {
        match category {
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

    pub fn matches(self, category: FileCategory) -> bool {
        Self::from_category(category) == self
    }
}

/// Canonical 10-way file category shared between macOS Swift and Windows Rust.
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

impl FileCategory {
    pub fn to_scan_file_type(self) -> ScanFileType {
        ScanFileType::from_category(self)
    }
}

/// 4-tier progressive preview routing strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PreviewTier {
    L1,
    L2,
    L3,
    L4,
}

/// Single format descriptor loaded from `formats.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormatSpec {
    pub ext: String,
    pub category: FileCategory,
    pub is_document_package: bool,
    pub preview_tier: PreviewTier,
    #[serde(default)]
    pub magic: Vec<String>,
    #[serde(default)]
    pub notes: String,
}

/// Scan type metadata loaded from `formats.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanTypeSpec {
    pub id: ScanFileType,
    pub default_enabled: bool,
    pub categories: Vec<FileCategory>,
    pub summary: String,
}

/// Canonical user-persona preset loaded from `formats.json` (deserializes both snake_case and camelCase,
/// always serializes camelCase for FFI and Tauri IPC per ARCHITECTURE.md Section 6.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonaPreset {
    pub id: String,
    #[serde(alias = "title_en")]
    pub title_en: String,
    #[serde(alias = "title_zh")]
    pub title_zh: String,
    #[serde(alias = "enabled_scan_types")]
    pub enabled_scan_types: Vec<ScanFileType>,
    #[serde(alias = "description_en")]
    pub description_en: String,
    #[serde(alias = "description_zh")]
    pub description_zh: String,
}

#[derive(Debug, Deserialize)]
struct FormatsDocument {
    schema_version: u32,
    scan_types: Vec<ScanTypeSpec>,
    #[serde(default)]
    persona_presets: Vec<PersonaPreset>,
    formats: Vec<FormatSpec>,
}

/// Classification result for an extension or path (matches ARCHITECTURE.md Section 6.2).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatClassification {
    pub extension: String,
    pub known: bool,
    pub category: FileCategory,
    pub scan_type: ScanFileType,
    pub is_document_package: bool,
    pub preview_tier: PreviewTier,
    pub notes: Option<String>,
}

/// Header/footer magic-byte rescue match for extensionless or misnamed files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MagicMatch {
    pub format_id: String,
    pub category: FileCategory,
    pub preview_tier: PreviewTier,
    pub notes: String,
}

/// Compiled O(1) lookup table built directly from `SharedPreviewEngine/formats.json`.
#[derive(Debug)]
pub struct FormatRegistry {
    schema_version: u32,
    scan_types: Vec<ScanTypeSpec>,
    persona_presets: Vec<PersonaPreset>,
    formats: Vec<FormatSpec>,
    index: HashMap<String, usize>,
}

static GLOBAL_REGISTRY: OnceLock<FormatRegistry> = OnceLock::new();

impl FormatRegistry {
    /// Returns the process-wide compiled [`FormatRegistry`] singleton.
    pub fn global() -> &'static Self {
        GLOBAL_REGISTRY.get_or_init(|| {
            Self::from_json_str(EMBEDDED_FORMATS_JSON)
                .expect("embedded SharedPreviewEngine/formats.json must be valid and conflict-free")
        })
    }

    /// Parses and indexes a `formats.json` document, rejecting duplicate extensions.
    pub fn from_json_str(json: &str) -> Result<Self, String> {
        let doc: FormatsDocument =
            serde_json::from_str(json).map_err(|e| format!("failed to parse formats.json: {e}"))?;

        let mut index = HashMap::with_capacity(doc.formats.len());
        for (idx, spec) in doc.formats.iter().enumerate() {
            let norm = normalize_extension(&spec.ext);
            if norm.is_empty() {
                return Err(format!("empty extension at index {idx}"));
            }
            if index.insert(norm.clone(), idx).is_some() {
                return Err(format!("duplicate extension '{norm}' in formats.json"));
            }
        }

        Ok(Self {
            schema_version: doc.schema_version,
            scan_types: doc.scan_types,
            persona_presets: doc.persona_presets,
            formats: doc.formats,
            index,
        })
    }

    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn format_count(&self) -> usize {
        self.formats.len()
    }

    pub fn all_formats(&self) -> &[FormatSpec] {
        &self.formats
    }

    pub fn scan_types(&self) -> &[ScanTypeSpec] {
        &self.scan_types
    }

    /// Returns all canonical user-persona presets loaded from `formats.json`.
    pub fn persona_presets(&self) -> &[PersonaPreset] {
        &self.persona_presets
    }

    /// Looks up a persona preset by ID (e.g. `"daily"`, `"photo_video"`, `"dev_ai"`).
    pub fn persona_preset(&self, id: &str) -> Option<&PersonaPreset> {
        self.persona_presets.iter().find(|p| p.id == id)
    }

    /// O(1) case-insensitive lookup with zero heap allocation on the hot path for short ASCII extensions.
    pub fn lookup(&self, raw_ext: &str) -> Option<&FormatSpec> {
        let trimmed = raw_ext.trim().trim_start_matches(['*', '.']).trim();
        if trimmed.is_empty() {
            return None;
        }
        // Fast stack-allocated lowercase path for ASCII extensions <= 32 bytes.
        if trimmed.is_ascii() && trimmed.len() <= 32 {
            let mut buf = [0u8; 32];
            for (dst, src) in buf.iter_mut().zip(trimmed.bytes()) {
                *dst = src.to_ascii_lowercase();
            }
            let key = std::str::from_utf8(&buf[..trimmed.len()]).ok()?;
            return self.index.get(key).map(|&idx| &self.formats[idx]);
        }
        let lower = trimmed.to_lowercase();
        self.index.get(&lower).map(|&idx| &self.formats[idx])
    }

    /// Classifies a raw file extension into category, scan type, package flag, and preview tier.
    pub fn classify_extension(&self, raw_ext: &str) -> FormatClassification {
        let norm = normalize_extension(raw_ext);
        if let Some(spec) = self.lookup(&norm) {
            FormatClassification {
                extension: norm,
                known: true,
                category: spec.category,
                scan_type: spec.category.to_scan_file_type(),
                is_document_package: spec.is_document_package,
                preview_tier: spec.preview_tier,
                notes: if spec.notes.is_empty() {
                    None
                } else {
                    Some(spec.notes.clone())
                },
            }
        } else {
            FormatClassification {
                extension: norm,
                known: false,
                category: FileCategory::Other,
                scan_type: ScanFileType::Other,
                is_document_package: false,
                preview_tier: PreviewTier::L4,
                notes: None,
            }
        }
    }

    /// Classifies a file path by extracting its extension.
    pub fn classify_path(&self, path: &Path) -> FormatClassification {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        self.classify_extension(ext)
    }

    /// Convenience helper returning only the canonical [`FileCategory`].
    pub fn category_for_extension(&self, raw_ext: &str) -> FileCategory {
        self.lookup(raw_ext)
            .map(|s| s.category)
            .unwrap_or(FileCategory::Other)
    }

    /// Convenience helper returning whether a directory extension is a macOS/document package.
    pub fn is_document_package(&self, raw_ext: &str) -> bool {
        self.lookup(raw_ext)
            .map(|s| s.is_document_package)
            .unwrap_or(false)
    }

    /// Returns all registered document-package extensions (e.g. `pages`, `logicx`, `textbundle`).
    pub fn document_package_extensions(&self) -> Vec<&str> {
        self.formats
            .iter()
            .filter(|f| f.is_document_package)
            .map(|f| f.ext.as_str())
            .collect()
    }

    /// Sniffs file magic bytes from a head buffer (O(1)) for extensionless or misnamed files.
    pub fn sniff_magic(head: &[u8]) -> Option<MagicMatch> {
        if head.len() < 4 {
            return None;
        }
        // GGUF
        if &head[0..4] == b"GGUF" {
            return Some(MagicMatch {
                format_id: "gguf".into(),
                category: FileCategory::Installer,
                preview_tier: PreviewTier::L2,
                notes: "GGUF quantized model".into(),
            });
        }
        // Parquet
        if &head[0..4] == b"PAR1" || &head[0..4] == b"PARE" {
            return Some(MagicMatch {
                format_id: "parquet".into(),
                category: FileCategory::Spreadsheet,
                preview_tier: PreviewTier::L2,
                notes: "Apache Parquet columnar dataset".into(),
            });
        }
        // SQLite 3
        if head.len() >= 16 && &head[0..16] == b"SQLite format 3\0" {
            return Some(MagicMatch {
                format_id: "sqlite".into(),
                category: FileCategory::Spreadsheet,
                preview_tier: PreviewTier::L2,
                notes: "SQLite 3 database".into(),
            });
        }
        // PDF
        if head.len() >= 5 && &head[0..5] == b"%PDF-" {
            return Some(MagicMatch {
                format_id: "pdf".into(),
                category: FileCategory::Document,
                preview_tier: PreviewTier::L1,
                notes: "PDF document".into(),
            });
        }
        // PNG
        if head.len() >= 8 && &head[0..8] == b"\x89PNG\r\n\x1A\n" {
            return Some(MagicMatch {
                format_id: "png".into(),
                category: FileCategory::Image,
                preview_tier: PreviewTier::L1,
                notes: "PNG image".into(),
            });
        }
        // JPEG
        if head[0..3] == [0xFF, 0xD8, 0xFF] {
            return Some(MagicMatch {
                format_id: "jpg".into(),
                category: FileCategory::Image,
                preview_tier: PreviewTier::L1,
                notes: "JPEG image".into(),
            });
        }
        // GIF
        if &head[0..4] == b"GIF8" {
            return Some(MagicMatch {
                format_id: "gif".into(),
                category: FileCategory::Image,
                preview_tier: PreviewTier::L1,
                notes: "GIF image".into(),
            });
        }
        // OpenEXR
        if head[0..4] == [0x76, 0x2F, 0x31, 0x01] {
            return Some(MagicMatch {
                format_id: "exr".into(),
                category: FileCategory::Image,
                preview_tier: PreviewTier::L3,
                notes: "OpenEXR HDR image".into(),
            });
        }
        // PCAPNG
        if head[0..4] == [0x0A, 0x0D, 0x0D, 0x0A] {
            return Some(MagicMatch {
                format_id: "pcapng".into(),
                category: FileCategory::Other,
                preview_tier: PreviewTier::L2,
                notes: "PCAPNG packet capture".into(),
            });
        }
        // PCAP
        let m_be = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        if matches!(
            m_be,
            0xA1B2_C3D4 | 0xD4C3_B2A1 | 0xA1B2_3C4D | 0x4D3C_B2A1
        ) {
            return Some(MagicMatch {
                format_id: "pcap".into(),
                category: FileCategory::Other,
                preview_tier: PreviewTier::L2,
                notes: "PCAP packet capture".into(),
            });
        }
        // QCOW2
        if &head[0..4] == b"QFI\xFB" {
            return Some(MagicMatch {
                format_id: "qcow2".into(),
                category: FileCategory::Installer,
                preview_tier: PreviewTier::L2,
                notes: "QEMU QCOW2 virtual disk".into(),
            });
        }
        // VMDK
        if &head[0..4] == b"KDMV" || head.starts_with(b"# Disk DescriptorFile") {
            return Some(MagicMatch {
                format_id: "vmdk".into(),
                category: FileCategory::Installer,
                preview_tier: PreviewTier::L2,
                notes: "VMware VMDK virtual disk".into(),
            });
        }
        // ZIP / OOXML / OFD / 3MF / EPUB / APK
        if head[0..4] == [0x50, 0x4B, 0x03, 0x04] || head[0..4] == [0x50, 0x4B, 0x05, 0x06] {
            return Some(MagicMatch {
                format_id: "zip".into(),
                category: FileCategory::Archive,
                preview_tier: PreviewTier::L2,
                notes: "ZIP / ZIP-based container".into(),
            });
        }
        // 7z
        if head.len() >= 6 && head[0..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
            return Some(MagicMatch {
                format_id: "7z".into(),
                category: FileCategory::Archive,
                preview_tier: PreviewTier::L3,
                notes: "7-Zip archive".into(),
            });
        }
        // RAR
        if head.len() >= 7 && &head[0..6] == b"Rar!\x1A\x07" {
            return Some(MagicMatch {
                format_id: "rar".into(),
                category: FileCategory::Archive,
                preview_tier: PreviewTier::L3,
                notes: "RAR archive".into(),
            });
        }
        // ELF / Mach-O / PE / WASM
        if &head[0..4] == b"\x7FELF" {
            return Some(MagicMatch {
                format_id: "elf".into(),
                category: FileCategory::Installer,
                preview_tier: PreviewTier::L4,
                notes: "ELF executable/library".into(),
            });
        }
        if matches!(
            m_be,
            0xFEED_FACE | 0xCEFA_EDFE | 0xFEED_FACF | 0xCFFA_EDFE
        ) {
            return Some(MagicMatch {
                format_id: "macho".into(),
                category: FileCategory::Installer,
                preview_tier: PreviewTier::L4,
                notes: "Mach-O binary".into(),
            });
        }
        if &head[0..4] == b"\0asm" {
            return Some(MagicMatch {
                format_id: "wasm".into(),
                category: FileCategory::Other,
                preview_tier: PreviewTier::L4,
                notes: "WebAssembly module".into(),
            });
        }
        if head[0..2] == *b"MZ" {
            return Some(MagicMatch {
                format_id: "pe".into(),
                category: FileCategory::Installer,
                preview_tier: PreviewTier::L4,
                notes: "Windows PE executable/DLL".into(),
            });
        }
        // BitTorrent Bencode dictionary (`d8:announce...` or `d4:info...`)
        if head.starts_with(b"d8:announce")
            || head.starts_with(b"d13:announce-list")
            || head.starts_with(b"d4:info")
        {
            return Some(MagicMatch {
                format_id: "torrent".into(),
                category: FileCategory::Archive,
                preview_tier: PreviewTier::L2,
                notes: "BitTorrent metainfo".into(),
            });
        }

        None
    }

    /// Sniffs both head magic bytes and known tail trailers (e.g. DMG `koly`) from a [`ByteSource`].
    pub fn sniff_source(source: &dyn ByteSource) -> Result<Option<MagicMatch>, ByteSourceError> {
        let head = source.read_head(64)?;
        if let Some(m) = Self::sniff_magic(&head) {
            return Ok(Some(m));
        }
        if source.len() >= 512 {
            let mut koly = [0u8; 4];
            source.read_exact_at(source.len() - 512, &mut koly)?;
            if &koly == b"koly" {
                return Ok(Some(MagicMatch {
                    format_id: "dmg".into(),
                    category: FileCategory::Installer,
                    preview_tier: PreviewTier::L2,
                    notes: "Apple UDIF Disk Image (koly)".into(),
                }));
            }
        }
        Ok(None)
    }
}

/// Normalizes an extension string by trimming whitespace and leading `*`/`.` and lowercasing.
pub fn normalize_extension(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(['*', '.'])
        .trim()
        .to_lowercase()
}
