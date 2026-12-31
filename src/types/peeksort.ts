export type ScanFileType =
  | "images"
  | "videos"
  | "audio"
  | "documents"
  | "archives"
  | "installers"
  | "design"
  | "plainText"
  | "other";

export const ALL_SCAN_FILE_TYPES: ScanFileType[] = [
  "images",
  "videos",
  "audio",
  "documents",
  "archives",
  "installers",
  "design",
  "plainText",
  "other",
];

export const DEFAULT_ENABLED_TYPES: ScanFileType[] = [
  "images",
  "videos",
  "audio",
  "documents",
  "archives",
  "installers",
];

export type FileCategory =
  | "image"
  | "document"
  | "spreadsheet"
  | "video"
  | "audio"
  | "archive"
  | "installer"
  | "design"
  | "plainText"
  | "other";

export type FileStatus = "pending" | "trashed" | "archived";
export type CloudSyncStatus = "local" | "cloudOnly" | "synced";

export interface LineageHint {
  kind: "extractedArchive" | "exportedPDF" | "rawJpgPair" | "alreadyInstalled";
  relatedName: string;
  relatedPath?: string | null;
}

export interface ImageExifSummary {
  cameraModel?: string | null;
  lensModel?: string | null;
  focalLengthMm?: string | null;
  aperture?: string | null;
  shutterSpeed?: string | null;
  iso?: number | null;
  capturedAt?: string | null;
}

export interface FileItem {
  id: string;
  path: string;
  name: string;
  extension: string;
  parentPath: string;
  parentName: string;
  relativeBreadcrumb?: string;
  sizeBytes: number;
  modifiedAt: number;
  lastOpenedAt?: number | null;
  category: FileCategory;
  status: FileStatus;
  isScreenshot: boolean;
  downloadOrigin?: string | null;
  cloudProvider?: string | null;
  cloudStatus: CloudSyncStatus;
  tags: string[];
  lineageHint?: LineageHint | null;
  groupId?: string | null;
  isRecommendedKeep: boolean;
}

export type ComparisonGroupKind = "exactDuplicate" | "versionSeries" | "similarImage";

export interface ComparisonGroup {
  id: string;
  kind: ComparisonGroupKind;
  title: string;
  itemIds: string[];
  recommendedKeepId: string;
  reclaimableBytes: number;
}

export type ScanMode = "fullDisk" | "allPresets" | "preset" | "customFolder";

export interface DetectedIMApp {
  id: string;
  name: string;
  path: string;
}

export interface DetectedCloudDrive {
  name: string;
  path: string;
}

export interface HotSpotPreset {
  id: string;
  titleKey: string;
  displayName: string;
  icon: string;
  paths: string[];
  requiresImWarning: boolean;
}

export interface QuickLocation {
  id: string;
  name: string;
  titleKey?: string | null;
  section?: "favorites" | "locations" | "others" | string;
  path: string;
  icon: string;
}

export type KeyboardLayoutKind = "ansiQWERTY" | "jis" | "isoQWERTZ" | "isoAZERTY";

export interface EnvironmentSnapshot {
  platform: "windows" | "macos" | "linux";
  homeDir: string;
  presets: HotSpotPreset[];
  imApps: DetectedIMApp[];
  cloudDrives: DetectedCloudDrive[];
  externalVolumes: string[];
  quickLocations: QuickLocation[];
  keyboardLayout?: KeyboardLayoutKind | string;
}

export interface ScanProgress {
  scannedItems: number;
  scannedBytes: number;
  currentRootName: string;
  latestFileName: string;
  recentTrail: string[];
}

export interface ScanRequest {
  mode: ScanMode;
  roots: string[];
  enabledTypes: ScanFileType[];
  customExtensions: string[];
  excludedPatterns: string[];
  minSizeMb: number;
  includeIm: boolean;
  includeExternalVolumes: boolean;
  includeCloudDrives: boolean;
}

export interface ScanResult {
  items: FileItem[];
  groups: ComparisonGroup[];
  totalBytes: number;
  scannedRoots: string[];
  unreadableRoots?: string[];
  durationMs: number;
}

export type UndoActionType =
  | "trashSingle"
  | "trashBatch"
  | "trashFolder"
  | "trashComparisonSplit"
  | "archiveMove"
  | "rename";

export interface UndoRecord {
  itemId: string;
  originalPath: string;
  resultingPath?: string | null;
  recycleInfoPath?: string | null;
  previousStatus: FileStatus;
  sizeBytes: number;
}

export interface UndoTransaction {
  id: string;
  actionType: UndoActionType;
  summary: string;
  records: UndoRecord[];
  timestamp: number;
  isReverted: boolean;
}

export interface RevertResult {
  transaction: UndoTransaction;
  restoredCount: number;
  missingCount: number;
  restoredItemIds?: string[];
}

export interface EmptyTrashResult {
  removedCount: number;
  missingCount: number;
  freedBytes: number;
  clearedItemIds?: string[];
}

export interface SheetPreview {
  id: number;
  name: string;
  headers: string[];
  rows: string[][];
  totalEstimatedRows: number;
}

export interface ArchiveEntry {
  id: string;
  path: string;
  isDirectory: boolean;
  uncompressedSize: number;
}

export interface VideoKeyframe {
  id: number;
  timestampSeconds: number;
  dataUrl: string;
}

export type VideoDecoderBackend = "mediaFoundation" | "ffmpeg" | "shell";

export interface VideoFallbackResult {
  durationSeconds: number;
  width?: number | null;
  height?: number | null;
  codecName?: string | null;
  decoderBackend: VideoDecoderBackend | string;
  keyframes: VideoKeyframe[];
  playableProxyPath?: string | null;
  ffmpegAvailable: boolean;
}

export interface PreviewRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface EpubBookPreview {
  title: string;
  author?: string | null;
  publisher?: string | null;
  description?: string | null;
  language?: string | null;
  chapters: string[];
  excerpt?: string | null;
  coverDataUrl?: string | null;
}

export interface XMindOutlineNode {
  id: string;
  title: string;
  depth: number;
}

export interface XMindPreview {
  sheetTitle: string;
  outline: XMindOutlineNode[];
  totalNodes: number;
  thumbnailDataUrl?: string | null;
}

export interface EmailMessagePreview {
  subject: string;
  from?: string | null;
  to?: string | null;
  date?: string | null;
  plainTextBody?: string | null;
  htmlBody?: string | null;
  attachments: string[];
}

export interface StructuredDataNode {
  id: string;
  key?: string | null;
  kind: string;
  valueText: string;
  childCount?: number | null;
  children: StructuredDataNode[];
}

export interface StructuredDataResult {
  formatLabel: string;
  rootNodes: StructuredDataNode[];
  prettyLines: string[];
  totalNodeCount: number;
  truncated: boolean;
  encodingName: string;
  summarySnippet?: string | null;
  sqliteTables?: SheetPreview[] | null;
}

export interface SubtitleCue {
  index: number;
  timeRange: string;
  text: string;
}

export interface InfoCardField {
  label: string;
  value: string;
}

export interface StructuredInfoCard {
  title: string;
  subtitle?: string | null;
  badge: string;
  fields: InfoCardField[];
  previewImageDataUrl?: string | null;
  installedHint?: string | null;
  actionUrl?: string | null;
}

export interface MarkdownBlock {
  id: number;
  kind: string;
  level?: number | null;
  language?: string | null;
  text: string;
  items?: string[] | null;
  tableHeaders?: string[] | null;
  tableRows?: string[][] | null;
}

export type PreviewPayload =
  | { type: "cloudPlaceholder"; filename: string; sizeBytes: number; cloudProvider?: string | null }
  | {
      type: "image";
      path: string;
      pixelWidth?: number | null;
      pixelHeight?: number | null;
      colorModel?: string | null;
      frameCount: number;
      isAnimated: boolean;
      exif?: ImageExifSummary | null;
      embeddedPreviewDataUrl?: string | null;
      shellThumbnailDataUrl?: string | null;
    }
  | { type: "svg"; path: string; sourceLines: string[]; truncated: boolean; encodingName: string }
  | { type: "spreadsheet"; path: string; sheets: SheetPreview[] }
  | {
      type: "document";
      path: string;
      formatLabel: string;
      isPdf: boolean;
      pageCount?: number | null;
      snippet?: string | null;
      embeddedThumbnailDataUrl?: string | null;
      shellThumbnailDataUrl?: string | null;
    }
  | { type: "richText"; path: string; plainTextSnippet?: string | null }
  | { type: "epub"; path: string; book: EpubBookPreview }
  | { type: "xmind"; path: string; mindMap: XMindPreview }
  | { type: "email"; path: string; message: EmailMessagePreview }
  | {
      type: "font";
      path: string;
      format: string;
      familyName: string;
      styleName?: string | null;
      postScriptName?: string | null;
      glyphCount?: number | null;
    }
  | { type: "model3D"; path: string; format: string; vertexCount?: number | null; faceCount?: number | null }
  | {
      type: "geometryWireframe";
      path: string;
      format: string;
      fileSizeBytes: number;
      vertexCount?: number | null;
      faceCount?: number | null;
      entityCount?: number | null;
      layerCount?: number | null;
      boundingBox?: GeometryBoundingBox | null;
      isEstimated: boolean;
      units?: string | null;
      fields: InfoCardField[];
      previewSegments2D: [number, number, number, number][];
    }
  | { type: "structuredData"; path: string; result: StructuredDataResult }
  | { type: "subtitle"; path: string; cues: SubtitleCue[]; sourceLines: string[]; truncated: boolean; encodingName: string }
  | { type: "infoCard"; path: string; card: StructuredInfoCard; sourceLines: string[]; truncated: boolean; encodingName: string }
  | {
      type: "video";
      path: string;
      durationSeconds: number;
      width?: number | null;
      height?: number | null;
      keyframes: VideoKeyframe[];
      shellThumbnailDataUrl?: string | null;
    }
  | { type: "audio"; path: string; durationSeconds: number; waveformPeaks: number[]; leadingSilenceSeconds: number }
  | {
      type: "archive";
      path: string;
      entries: ArchiveEntry[];
      totalUncompressedBytes: number;
      isEncrypted: boolean;
      formatNote?: string | null;
      canInspectEntries: boolean;
    }
  | {
      type: "design";
      path: string;
      format: string;
      pixelWidth?: number | null;
      pixelHeight?: number | null;
      isPdfCompatible: boolean;
      embeddedThumbnailDataUrl?: string | null;
      shellThumbnailDataUrl?: string | null;
    }
  | {
      type: "html";
      path: string;
      title?: string | null;
      sourceLines: string[];
      extractedText?: string | null;
      truncated: boolean;
      encodingName: string;
      inlineHtml?: string | null;
    }
  | {
      type: "markdown";
      path: string;
      blocks: MarkdownBlock[];
      sourceLines: string[];
      extractedText?: string | null;
      truncated: boolean;
      encodingName: string;
    }
  | {
      type: "plainText";
      path: string;
      lines: string[];
      truncated: boolean;
      encodingName: string;
      characterCount: number;
      isProseDocument: boolean;
    }
  | { type: "metadataFallback"; path: string; shellThumbnailDataUrl?: string | null };

export type ArchiveEntryPreviewContent =
  | { type: "pdf"; tempFilePath: string; pageCount?: number | null; snippet?: string | null }
  | { type: "spreadsheet"; sheets: SheetPreview[]; formatLabel: string }
  | {
      type: "document";
      formatLabel: string;
      pageCount?: number | null;
      snippet?: string | null;
      embeddedThumbnailDataUrl?: string | null;
      shellThumbnailDataUrl?: string | null;
    }
  | { type: "image"; dataUrl: string; pixelWidth?: number | null; pixelHeight?: number | null; formatLabel: string }
  | { type: "markdown"; blocks: MarkdownBlock[]; sourceLines: string[]; truncated: boolean; encodingName: string }
  | { type: "html"; title?: string | null; sourceLines: string[]; inlineHtml?: string | null; truncated: boolean; encodingName: string }
  | { type: "plainText"; lines: string[]; truncated: boolean; encodingName: string; characterCount: number; isProseDocument: boolean }
  | { type: "nestedArchive"; entries: ArchiveEntry[]; totalUncompressedBytes: number; isEncrypted: boolean; formatLabel: string }
  | { type: "unsupported"; reason: string };

export type RebindableAction =
  | "trashCurrent"
  | "openArchivePicker"
  | "undoAtomic"
  | "focusFilter"
  | "nextFile"
  | "previousFile"
  | "cycleStageTabPrevious"
  | "cycleStageTabNext";

export interface KeyBindingConfig {
  map: Record<string, string>;
}

export type AppAppearanceMode = "light" | "system" | "dark";
export type AppLanguage = "system" | "en" | "ja" | "ko" | "zh-Hant" | "de" | "fr" | "zh-Hans";
export type SortOrder =
  | "sizeDesc"
  | "folderSizeDesc"
  | "dormantDesc"
  | "nameAsc"
  | "folderAsc"
  | "sizeAsc"
  | "dateDesc"
  | "dateAsc";

export interface PersistedSettings {
  appearanceMode: AppAppearanceMode;
  languageCode: AppLanguage;
  minSizeMb: number;
  dormantThresholdDays: number;
  scanMode: ScanMode;
  fullScanIncludeIm: boolean;
  fullScanIncludeExternalVolumes: boolean;
  fullScanIncludeCloudDrives: boolean;
  warnBeforeTrashingCloudFiles: boolean;
  enabledHotSpotIds: string[];
  customScanRootPaths: string[];
  activeCustomFolderPaths: string[];
  excludedPatterns: string[];
  enabledScanTypes: ScanFileType[];
  customScanExtensions: string[];
  keyBindings: KeyBindingConfig;
  hasCompletedOnboarding: boolean;
  recentArchivePaths: string[];
  pinnedArchivePaths: string[];
  leftSidebarWidth: number;
  rightListWidth: number;
  isLeftSidebarCollapsed: boolean;
  isRightListCollapsed: boolean;
  sortOrder: SortOrder;
}

export interface DirectoryEntry {
  name: string;
  path: string;
  isDirectory: boolean;
  hasChildren: boolean;
}

export type SidebarPool =
  | { kind: "slice"; sliceIndex: number }
  | { kind: "comparison"; filter: "all" | ComparisonGroupKind }
  | { kind: "trash" };

export type StageFlyState = "idle" | "flyingToArchive" | "poppingIn";

export interface ComparisonUiState {
  layout: "columns" | "grid";
  scaleFactor: number;
  columnWeights: Record<string, number>;
  gridRowHeight: number;
  isCanvasExpanded: boolean;
  focusedItemId: string | null;
  hiddenItemIds: string[];
  syncImageZoom: boolean;
  docTextMode: boolean;
  syncPdfPage: boolean;
  sharedPdfPageIndex: number;
  lightboxItemId: string | null;
  isScalePopoverOpen: boolean;
}

/** 6 Zero-Purple Semantic Color Labels (matching MacFileMetadata.swift) */
export const COLOR_TAG_PRESETS = [
  { id: "Red", color: "#D70015" },
  { id: "Orange", color: "#C25E00" },
  { id: "Yellow", color: "#D97706" },
  { id: "Green", color: "#167930" },
  { id: "Blue", color: "#2563EB" },
  { id: "Gray", color: "#71717A" },
] as const;

export interface VirtualTextWindow {
  fileSizeBytes: number;
  requestedOffset: number;
  actualStartOffset: number;
  prevOffset: number;
  nextOffset: number;
  eof: boolean;
  hasMoreBefore: boolean;
  hasMoreAfter: boolean;
  progressRatio: number;
  lineCount: number;
  encoding: string;
  newlineStyle: string;
  lines: string[];
  bytesRead: number;
  isBinaryLikely: boolean;
}

export interface HexRow {
  offset: number;
  hex: string;
  ascii: string;
}

export interface VirtualHexWindow {
  fileSizeBytes: number;
  requestedOffset: number;
  actualStartOffset: number;
  bytesRead: number;
  bytesPerRow: number;
  prevOffset: number;
  nextOffset: number;
  hasMoreBefore: boolean;
  hasMoreAfter: boolean;
  progressRatio: number;
  shannonEntropy: number;
  rows: HexRow[];
  extractedStrings: string[];
}

export interface GeometryBoundingBox {
  min: [number, number, number];
  max: [number, number, number];
}

export type PersonaPresetId = "daily" | "photo_video" | "design_3d" | "dev_ai" | "academic";

export interface PersonaPreset {
  id: PersonaPresetId | string;
  titleEn: string;
  titleZh: string;
  enabledScanTypes: ScanFileType[];
  descriptionEn: string;
  descriptionZh: string;
}

/** 1:1 fallback matching SharedPreviewEngine/formats.json persona_presets (live runtime fetches via get_persona_presets). */
export const CANONICAL_PERSONA_PRESETS: PersonaPreset[] = [
  {
    id: "daily",
    titleEn: "Daily Cleanup",
    titleZh: "日常高频清理",
    enabledScanTypes: ["images", "videos", "audio", "documents", "archives", "installers"],
    descriptionEn: "Default 6 everyday types: photos, videos, audio, documents, archives, and installers.",
    descriptionZh: "默认 6 类日常高频格式：图片、视频、音频、文档表格、压缩包与安装包。",
  },
  {
    id: "photo_video",
    titleEn: "Photo & Video",
    titleZh: "摄影剪辑",
    enabledScanTypes: ["images", "videos", "audio", "archives", "design"],
    descriptionEn: "Camera RAW, cinema footage, NLE/DAW projects, LUTs, color assets, and delivery archives.",
    descriptionZh: "覆盖相机 RAW、剪辑工程、音视频素材、LUT 调色与交付压缩包。",
  },
  {
    id: "design_3d",
    titleEn: "Design & 3D / CAD",
    titleZh: "设计 / 3D / CAD",
    enabledScanTypes: ["images", "documents", "archives", "design"],
    descriptionEn: "PSD/Figma/Procreate, 3D meshes, CAD/BIM drawings, fonts, references, and asset packs.",
    descriptionZh: "覆盖 PSD/Figma/Procreate、3D/CAD 图纸、字体素材、规范文档与压缩包。",
  },
  {
    id: "dev_ai",
    titleEn: "Dev & AI Engineering",
    titleZh: "开发与 AI 工程",
    enabledScanTypes: ["documents", "archives", "installers", "plainText", "other"],
    descriptionEn: "GGUF/Safetensors weights, datasets, disk images, logs, source code, certs, and packet captures.",
    descriptionZh: "覆盖 GGUF/Safetensors 模型权重、数据集、镜像安装包、代码日志、证书与抓包。",
  },
  {
    id: "academic",
    titleEn: "Academic & Research",
    titleZh: "学术科研",
    enabledScanTypes: ["images", "documents", "archives", "plainText"],
    descriptionEn: "Papers (PDF/CAJ/DjVu), notebooks, spreadsheets/Parquet/HDF5, citations, charts, and data packs.",
    descriptionZh: "覆盖论文（PDF/CAJ/DjVu）、笔记、表格/Parquet/HDF5 数据集、引文与图表资料。",
  },
];

export const FILE_TYPE_EXTENSIONS_SUMMARY: Record<ScanFileType, string> = {
  images: "JPG / PNG / HEIC / WebP / RAW / EXR",
  videos: "MP4 / MOV / MKV / WebM / RAW / NLE",
  audio: "MP3 / M4A / WAV / FLAC / DAW",
  documents: "PDF / Office / OFD / Ebook / Parquet / SQLite",
  archives: "ZIP / RAR / 7Z / TAR / CBZ / Torrent",
  installers: "DMG / PKG / ISO / EXE / GGUF / Models",
  design: "PSD / AI / Figma / CAD / 3D / Fonts / LUT",
  plainText: "TXT / MD / JSON / Code / Logs / Certs",
  other: "PCAP / Keystores / Binary & Other",
};
