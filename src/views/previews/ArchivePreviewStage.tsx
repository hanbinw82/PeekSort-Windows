import React, { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Archive,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Code2,
  Eye,
  File,
  FileArchive,
  FileAudio,
  FileCode,
  FileImage,
  FileSpreadsheet,
  FileText,
  FileVideo,
  Folder,
  Lock,
  Minimize2,
  PanelLeft,
  RotateCw,
  Search,
  X,
} from "lucide-react";
import type { ArchiveEntry, ArchiveEntryPreviewContent } from "../../types/peeksort";
import { tauriApi } from "../../services/tauriBridge";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { formatBytes, localizeBackendError, localizeBackendText, t, tf } from "../../i18n";
import { DocumentAndPdfStage } from "./DocumentAndPdfStage";
import { SpreadsheetStage } from "./SpreadsheetStage";
import { HtmlStage, MarkdownStage, PlainTextStage } from "./RichAndTextStages";
import {
  CHECKERBOARD_STYLE,
  CompactSegmentedToggle,
  PreviewStageErrorBoundary,
  extFromPath,
} from "./previewHelpers";

interface ArchiveStageProps {
  path: string;
  entries: ArchiveEntry[];
  totalUncompressedBytes: number;
  isEncrypted: boolean;
  formatNote?: string | null;
  canInspectEntries: boolean;
  compact?: boolean;
}

const IMAGE_EXTS = new Set(["jpg", "jpeg", "png", "webp", "gif", "heic", "avif", "bmp", "ico", "svg", "tif", "tiff"]);
const SHEET_EXTS = new Set(["xls", "xlsx", "xlsm", "xlsb", "ods", "csv", "tsv", "sqlite", "sqlite3", "db"]);
const DOC_EXTS = new Set(["pdf", "doc", "docx", "ppt", "pptx", "odt", "odp", "rtf", "hwp", "hwpx", "epub", "pages", "key"]);
const VIDEO_EXTS = new Set(["mp4", "mov", "mkv", "webm", "avi", "m4v"]);
const AUDIO_EXTS = new Set(["mp3", "m4a", "wav", "flac", "ogg", "aac"]);
const ARCHIVE_EXTS = new Set(["zip", "rar", "7z", "tar", "tgz", "gz", "cbz", "cbr", "jar", "apk", "ipa"]);
const CODE_EXTS = new Set(["ts", "tsx", "js", "jsx", "py", "rs", "swift", "go", "json", "html", "css", "md", "yml", "yaml", "toml", "xml", "sql", "sh"]);

function EntryIcon({ entryPath, isDirectory, selected }: { entryPath: string; isDirectory: boolean; selected: boolean }) {
  const color = selected
    ? "#FFFFFF"
    : isDirectory
      ? "var(--ck-warning)"
      : "var(--ck-on-surface-variant)";
  if (isDirectory) return <Folder size={13} style={{ color }} className="shrink-0" />;
  const ext = extFromPath(entryPath);
  if (IMAGE_EXTS.has(ext)) return <FileImage size={12.5} style={{ color }} className="shrink-0" />;
  if (SHEET_EXTS.has(ext)) return <FileSpreadsheet size={12.5} style={{ color }} className="shrink-0" />;
  if (DOC_EXTS.has(ext)) return <FileText size={12.5} style={{ color }} className="shrink-0" />;
  if (VIDEO_EXTS.has(ext)) return <FileVideo size={12.5} style={{ color }} className="shrink-0" />;
  if (AUDIO_EXTS.has(ext)) return <FileAudio size={12.5} style={{ color }} className="shrink-0" />;
  if (ARCHIVE_EXTS.has(ext)) return <FileArchive size={12.5} style={{ color }} className="shrink-0" />;
  if (CODE_EXTS.has(ext)) return <FileCode size={12.5} style={{ color }} className="shrink-0" />;
  return <File size={12.5} style={{ color }} className="shrink-0 opacity-75" />;
}

function parentDirDisplay(entryPath: string): string {
  const parts = entryPath.replace(/\/+$/, "").split("/");
  return parts.length > 1 ? parts.slice(0, -1).join("/") : "";
}

function normalizeDir(p: string): string {
  const trimmed = p.replace(/^\/+|\/+$/g, "");
  return trimmed ? `${trimmed}/` : "";
}

function entryDepth(p: string): number {
  const trimmed = p.replace(/^\/+|\/+$/g, "");
  if (!trimmed) return 0;
  return Math.max(0, trimmed.split("/").length - 1);
}

const NATURAL_COLLATOR = new Intl.Collator(undefined, { sensitivity: "base", numeric: true });

interface IndexedTreeEntry {
  entry: ArchiveEntry;
  parts: string[];
}

function compareIndexedTreeEntries(a: IndexedTreeEntry, b: IndexedTreeEntry): number {
  const aParts = a.parts;
  const bParts = b.parts;
  const minLen = Math.min(aParts.length, bParts.length);
  for (let i = 0; i < minLen; i++) {
    const aIsLast = i === aParts.length - 1;
    const bIsLast = i === bParts.length - 1;
    if (aParts[i] === bParts[i]) {
      if (aIsLast && bIsLast) {
        if (a.entry.isDirectory !== b.entry.isDirectory) return a.entry.isDirectory ? -1 : 1;
        return 0;
      }
      continue;
    }
    const aIsDirAtLevel = !aIsLast || a.entry.isDirectory;
    const bIsDirAtLevel = !bIsLast || b.entry.isDirectory;
    if (aIsDirAtLevel !== bIsDirAtLevel) {
      return aIsDirAtLevel ? -1 : 1;
    }
    return NATURAL_COLLATOR.compare(aParts[i], bParts[i]);
  }
  return aParts.length - bParts.length;
}

export const ArchivePreviewStage: React.FC<ArchiveStageProps> = ({
  path,
  entries,
  totalUncompressedBytes,
  isEncrypted,
  formatNote,
  canInspectEntries,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);

  const [sortMode, setSortMode] = useState<"tree" | "largest">("tree");
  const [searchQuery, setSearchQuery] = useState("");
  const deferredSearchQuery = useDeferredValue(searchQuery);
  const [collapsedDirs, setCollapsedDirs] = useState<Set<string>>(new Set());
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [entryPreview, setEntryPreview] = useState<ArchiveEntryPreviewContent | null>(null);
  const [entryLoading, setEntryLoading] = useState(false);
  const [isPreviewExpanded, setIsPreviewExpanded] = useState(false);
  const [isEntrySourceMode, setIsEntrySourceMode] = useState(false);
  const [listWidthPct, setListWidthPct] = useState<number>(36);

  const splitContainerRef = useRef<HTMLDivElement | null>(null);
  const listScrollRef = useRef<HTMLDivElement | null>(null);
  const draggingDividerRef = useRef(false);
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const inspectDebounceRef = useRef<number | null>(null);
  const inspectNonceRef = useRef(0);
  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);
  const sessionIdRef = useRef(`arch_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`);

  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
      if (inspectDebounceRef.current !== null) {
        window.clearTimeout(inspectDebounceRef.current);
        inspectDebounceRef.current = null;
      }
    };
  }, []);

  // Count descendant files per directory for collapsed folder badges
  const descendantCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const e of entries) {
      if (e.isDirectory) continue;
      const parts = e.path.replace(/\/+$/, "").split("/");
      let prefix = "";
      for (let i = 0; i < parts.length - 1; i++) {
        prefix += `${parts[i]}/`;
        counts.set(prefix, (counts.get(prefix) ?? 0) + 1);
      }
    }
    return counts;
  }, [entries]);

  // Synthesize missing parent directory rows (common in ZIP/JAR/APK/WHL archives) and sort into true tree order
  const treeEntries = useMemo(() => {
    const existingDirs = new Set<string>();
    for (const e of entries) {
      if (e.isDirectory) {
        const norm = normalizeDir(e.path);
        if (norm) existingDirs.add(norm);
      }
    }
    const combined: ArchiveEntry[] = [...entries];
    for (const e of entries) {
      const parts = e.path.replace(/^\/+|\/+$/g, "").split("/").filter(Boolean);
      let prefix = "";
      for (let i = 0; i < parts.length - 1; i++) {
        prefix += `${parts[i]}/`;
        if (!existingDirs.has(prefix)) {
          existingDirs.add(prefix);
          combined.push({
            id: `__vdir__:${prefix}`,
            path: prefix,
            isDirectory: true,
            uncompressedSize: 0,
          });
        }
      }
    }
    const indexed: IndexedTreeEntry[] = combined.map((entry) => ({
      entry,
      parts: entry.path.replace(/^\/+|\/+$/g, "").split("/").filter(Boolean),
    }));
    indexed.sort(compareIndexedTreeEntries);
    return indexed.map((it) => it.entry);
  }, [entries]);

  const hasDirectories = useMemo(() => treeEntries.some((e) => e.isDirectory), [treeEntries]);
  const allDirNorms = useMemo(
    () => treeEntries.filter((e) => e.isDirectory).map((e) => normalizeDir(e.path)).filter(Boolean),
    [treeEntries]
  );

  const inspectEntry = useCallback(
    async (entry: ArchiveEntry) => {
      if (entry.isDirectory || !canInspectEntries) return;
      const reqId = ++inspectNonceRef.current;
      setEntryLoading(true);
      setIsEntrySourceMode(false);
      try {
        const res = await tauriApi.getArchiveEntryPreview(
          path,
          entry.path,
          entry.uncompressedSize,
          isEncrypted,
          sessionIdRef.current
        );
        if (inspectNonceRef.current === reqId) {
          setEntryPreview(res);
        }
      } catch (err) {
        if (inspectNonceRef.current === reqId) {
          setEntryPreview({ type: "unsupported", reason: String(err) });
        }
      } finally {
        if (inspectNonceRef.current === reqId) {
          setEntryLoading(false);
        }
      }
    },
    [path, isEncrypted, canInspectEntries]
  );

  // Reset state, auto-collapse deep dirs (>40 entries), and auto-open first image for .cbz/.cbr
  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setSearchQuery("");
    setSelectedPath(null);
    setEntryPreview(null);
    setIsPreviewExpanded(false);
    setIsEntrySourceMode(false);

    if (treeEntries.length > 40) {
      const deep = new Set<string>();
      for (const e of treeEntries) {
        if (e.isDirectory && entryDepth(e.path) >= 2) {
          const norm = normalizeDir(e.path);
          if (norm) deep.add(norm);
        }
      }
      setCollapsedDirs(deep);
    } else {
      setCollapsedDirs(new Set());
    }

    // Comic archive (.cbz / .cbr): auto-select & preview first cover image
    const archiveExt = extFromPath(path);
    if ((archiveExt === "cbz" || archiveExt === "cbr") && canInspectEntries) {
      const firstImg = entries.find(
        (e) =>
          !e.isDirectory &&
          !e.path.includes("__MACOSX/") &&
          IMAGE_EXTS.has(extFromPath(e.path))
      );
      if (firstImg) {
        setSelectedPath(firstImg.path);
        void inspectEntry(firstImg);
      }
    }

    return () => {
      if (inspectDebounceRef.current !== null) {
        window.clearTimeout(inspectDebounceRef.current);
        inspectDebounceRef.current = null;
      }
      inspectNonceRef.current++;
      void tauriApi.cleanupArchivePreviewTemp(sessionIdRef.current).catch(() => {});
    };
  }, [path, entries, treeEntries, canInspectEntries, inspectEntry]);

  const queryLower = deferredSearchQuery.trim().toLowerCase();

  const visibleEntries = useMemo(() => {
    if (queryLower) {
      return entries.filter((e) => !e.isDirectory && e.path.toLowerCase().includes(queryLower));
    }
    if (sortMode === "largest") {
      return [...entries]
        .filter((e) => !e.isDirectory)
        .sort((a, b) =>
          b.uncompressedSize !== a.uncompressedSize
            ? b.uncompressedSize - a.uncompressedSize
            : NATURAL_COLLATOR.compare(a.path, b.path)
        );
    }
    return treeEntries.filter((e) => {
      const parts = e.path.replace(/\/+$/, "").split("/");
      let prefix = "";
      for (let i = 0; i < parts.length - 1; i++) {
        prefix += `${parts[i]}/`;
        if (collapsedDirs.has(prefix)) return false;
      }
      return true;
    });
  }, [entries, treeEntries, sortMode, collapsedDirs, queryLower]);

  const showTwoLineRows = sortMode === "largest" || Boolean(queryLower);
  const entryVirtualizer = useVirtualizer({
    count: isPreviewExpanded ? 0 : visibleEntries.length,
    getScrollElement: () => listScrollRef.current,
    estimateSize: () => (showTwoLineRows ? 44 : 30),
    overscan: 16,
  });

  useEffect(() => {
    if (!isPreviewExpanded) {
      entryVirtualizer.measure();
    }
  }, [showTwoLineRows, isPreviewExpanded, entryVirtualizer]);

  // Navigable files (matches macOS ArchiveNavigationHelper: skips directories for ←/→ stepping!)
  const navigableFiles = useMemo(() => {
    const visibleFiles = visibleEntries.filter((e) => !e.isDirectory);
    if (visibleFiles.length > 0) return visibleFiles;
    return entries.filter((e) => !e.isDirectory);
  }, [visibleEntries, entries]);

  const selectedEntry = useMemo(
    () => entries.find((e) => e.path === selectedPath) ?? null,
    [entries, selectedPath]
  );

  const currentFileIdx = useMemo(
    () => (selectedPath ? navigableFiles.findIndex((f) => f.path === selectedPath) : -1),
    [navigableFiles, selectedPath]
  );

  const selectAndInspect = useCallback(
    (entry: ArchiveEntry, debounce = false) => {
      setSelectedPath(entry.path);
      if (inspectDebounceRef.current !== null) {
        window.clearTimeout(inspectDebounceRef.current);
        inspectDebounceRef.current = null;
      }
      if (!entry.isDirectory) {
        if (debounce) {
          setEntryLoading(true);
          inspectDebounceRef.current = window.setTimeout(() => {
            inspectDebounceRef.current = null;
            void inspectEntry(entry);
          }, 80);
        } else {
          void inspectEntry(entry);
        }
      }
    },
    [inspectEntry]
  );

  const stepFile = useCallback(
    (delta: number) => {
      if (navigableFiles.length === 0) return;
      const baseIdx = currentFileIdx < 0 ? (delta > 0 ? -1 : navigableFiles.length) : currentFileIdx;
      const nextIdx = Math.max(0, Math.min(navigableFiles.length - 1, baseIdx + delta));
      const target = navigableFiles[nextIdx];
      if (target) {
        selectAndInspect(target, true);
      }
    },
    [navigableFiles, currentFileIdx, selectAndInspect]
  );

  // Auto-scroll selected row into view cleanly via virtualizer
  useEffect(() => {
    if (!selectedPath || isPreviewExpanded) return;
    const visIdx = visibleEntries.findIndex((e) => e.path === selectedPath);
    if (visIdx >= 0) {
      entryVirtualizer.scrollToIndex(visIdx, { align: "auto" });
    }
  }, [selectedPath, sortMode, visibleEntries, isPreviewExpanded, entryVirtualizer]);

  // Keyboard ←/→ / Shift+←/→ step navigable files & auto-preview; Space toggles MD/HTML source or inspects first file
  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (navigableFiles.length === 0) return;
    if (stageSignal.kind === "next") {
      stepFile(1);
    } else if (stageSignal.kind === "prev") {
      stepFile(-1);
    } else if (stageSignal.kind === "nextFast") {
      stepFile(10);
    } else if (stageSignal.kind === "prevFast") {
      stepFile(-10);
    } else if (stageSignal.kind === "primary") {
      if (entryPreview && (entryPreview.type === "markdown" || entryPreview.type === "html")) {
        setIsEntrySourceMode((v) => !v);
      } else if (selectedEntry && !selectedEntry.isDirectory) {
        void inspectEntry(selectedEntry);
      } else if (navigableFiles[0]) {
        selectAndInspect(navigableFiles[0]);
      }
    }
  }, [
    stageSignal,
    compact,
    navigableFiles,
    stepFile,
    entryPreview,
    selectedEntry,
    inspectEntry,
    selectAndInspect,
  ]);

  // Resizable split divider mouse drag handlers (strictly cleaned up on unmount)
  const startDividerDrag = (e: React.MouseEvent) => {
    e.preventDefault();
    dragCleanupRef.current?.();
    draggingDividerRef.current = true;
    const onMove = (ev: MouseEvent) => {
      if (!draggingDividerRef.current || !splitContainerRef.current) return;
      const rect = splitContainerRef.current.getBoundingClientRect();
      if (rect.width <= 0) return;
      const pct = ((ev.clientX - rect.left) / rect.width) * 100;
      setListWidthPct(Math.max(22, Math.min(54, Math.round(pct))));
    };
    const cleanup = () => {
      draggingDividerRef.current = false;
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      window.removeEventListener("blur", cleanup);
      if (dragCleanupRef.current === cleanup) {
        dragCleanupRef.current = null;
      }
    };
    dragCleanupRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
    window.addEventListener("blur", cleanup);
  };

  if (entries.length === 0) {
    return (
      <div className="w-full h-full flex flex-col items-center justify-center gap-3 p-8 pb-24 text-center">
        {isEncrypted ? (
          <Lock size={34} style={{ color: "var(--ck-warning)" }} />
        ) : (
          <Archive size={34} style={{ color: "var(--ck-warning)" }} />
        )}
        <div className="text-[14px] font-medium max-w-[420px]" style={{ color: "var(--ck-on-surface)" }}>
          {localizeBackendText(formatNote, lang) || (isEncrypted ? t("preview.encrypted", lang) : t("preview.empty_file", lang))}
        </div>
      </div>
    );
  }

  const formatBadge = (() => {
    if (!entryPreview) return null;
    switch (entryPreview.type) {
      case "pdf":
        return entryPreview.pageCount
          ? `PDF · ${tf("preview.pages_count", [entryPreview.pageCount], lang)}`
          : "PDF";
      case "spreadsheet":
        return `${entryPreview.formatLabel}${entryPreview.sheets.length > 1 ? ` · ${entryPreview.sheets.length}` : ""}`;
      case "document":
        return entryPreview.formatLabel;
      case "image":
        return entryPreview.pixelWidth && entryPreview.pixelHeight
          ? `${entryPreview.formatLabel} · ${entryPreview.pixelWidth}×${entryPreview.pixelHeight}`
          : entryPreview.formatLabel;
      case "markdown":
        return `Markdown · ${entryPreview.encodingName}`;
      case "html":
        return `HTML · ${entryPreview.encodingName}`;
      case "plainText":
        return entryPreview.encodingName;
      case "nestedArchive":
        return `${entryPreview.formatLabel} · ${entryPreview.entries.length}`;
      default:
        return null;
    }
  })();

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      {/* Archive Header Bar: Sort Mode + Expand/Collapse + Search + Counts */}
      <div
        className="px-4 py-2 flex items-center justify-between gap-2.5 shrink-0 flex-wrap"
        style={{
          background: "var(--ck-surface)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        <div className="flex items-center gap-2 flex-wrap">
          <CompactSegmentedToggle
            value={sortMode}
            onChange={setSortMode}
            options={[
              { value: "tree", label: t("preview.tree", lang) },
              { value: "largest", label: t("preview.largest", lang) },
            ]}
          />

          {sortMode === "tree" && hasDirectories && !isPreviewExpanded && !queryLower && (
            <button
              type="button"
              onClick={() => {
                if (collapsedDirs.size > 0) {
                  setCollapsedDirs(new Set());
                } else {
                  setCollapsedDirs(new Set(allDirNorms));
                }
              }}
              className="px-2 py-1 rounded-[6px] text-[11px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)]"
              style={{
                background: "var(--ck-surface-container)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {collapsedDirs.size > 0
                ? t("preview.expand_all", lang)
                : t("preview.collapse_all", lang)}
            </button>
          )}

          {!compact && (
            <div
              className="flex items-center gap-1.5 px-2.5 h-7 rounded-[7px]"
              style={{
                background: "var(--ck-surface-container)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <Search size={12} style={{ color: "var(--ck-on-surface-muted)" }} />
              <input
                type="text"
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.preventDefault();
                    e.stopPropagation();
                    e.currentTarget.blur();
                  }
                }}
                placeholder={t("preview.search_archive", lang)}
                className="w-[140px] bg-transparent outline-none text-[12px]"
                style={{ color: "var(--ck-on-surface)" }}
              />
              {searchQuery && (
                <button
                  type="button"
                  onClick={() => setSearchQuery("")}
                  className="cursor-pointer opacity-60 hover:opacity-100"
                >
                  <X size={11} />
                </button>
              )}
            </div>
          )}
        </div>

        <div className="flex items-center gap-2 shrink-0">
          {isEncrypted && (
            <span
              className="inline-flex items-center gap-1 text-[11px] font-semibold px-2 py-0.5 rounded-full"
              style={{ background: "var(--ck-danger-container)", color: "var(--ck-danger)" }}
            >
              <Lock size={10} /> {t("preview.encrypted", lang)}
            </span>
          )}
          <span className="font-mono-ck text-[11px]" style={{ color: "var(--ck-on-surface-muted)" }}>
            {currentFileIdx >= 0
              ? `${currentFileIdx + 1} / ${navigableFiles.length}`
              : tf("common.items_count", [navigableFiles.length], lang)}
            {totalUncompressedBytes > 0 ? ` · ${formatBytes(totalUncompressedBytes)}` : ""}
          </span>
        </div>
      </div>

      {/* Format Note Banner (e.g., Installed App Hint for IPSW/ISO/MSIX) */}
      {formatNote && (
        <div
          className="px-4 py-1.5 text-[12px] shrink-0 truncate"
          style={{
            background: "var(--ck-surface-container)",
            color: "var(--ck-on-surface-variant)",
            borderBottom: "1px solid var(--ck-outline-variant)",
          }}
          title={localizeBackendText(formatNote, lang)}
        >
          {localizeBackendText(formatNote, lang)}
        </div>
      )}

      {/* Split Pane: Resizable Entry Tree + Rich Direct Single-File Preview Stage */}
      <div ref={splitContainerRef} className="flex-1 flex min-h-0 overflow-hidden">
        {!isPreviewExpanded && (
          <>
            <div
              ref={listScrollRef}
              style={{ width: `${listWidthPct}%`, minWidth: 210, maxWidth: 420 }}
              className="h-full overflow-y-auto p-2 pb-24 shrink-0"
            >
              <div
                style={{
                  height: `${entryVirtualizer.getTotalSize()}px`,
                  width: "100%",
                  position: "relative",
                }}
              >
                {entryVirtualizer.getVirtualItems().map((vItem) => {
                  const entry = visibleEntries[vItem.index];
                  if (!entry) return null;
                  const isSel = !entry.isDirectory && entry.path === selectedPath;
                  const depth = sortMode === "tree" && !queryLower ? Math.min(entryDepth(entry.path), 5) : 0;
                  const norm = entry.isDirectory ? normalizeDir(entry.path) : "";
                  const isCollapsed = entry.isDirectory && collapsedDirs.has(norm);
                  const displayName =
                    entry.path.replace(/\/+$/, "").split("/").pop() ?? entry.path;
                  const parentSub = showTwoLineRows ? parentDirDisplay(entry.path) : "";
                  const hiddenDescCount =
                    entry.isDirectory && isCollapsed ? descendantCounts.get(norm) ?? 0 : 0;

                  return (
                    <div
                      key={vItem.key}
                      style={{
                        position: "absolute",
                        top: 0,
                        left: 0,
                        width: "100%",
                        transform: `translateY(${vItem.start}px)`,
                      }}
                    >
                      <button
                        type="button"
                        title={entry.path}
                        onClick={(e) => {
                          e.currentTarget.blur();
                          if (entry.isDirectory) {
                            setCollapsedDirs((prev) => {
                              const next = new Set(prev);
                              if (next.has(norm)) next.delete(norm);
                              else next.add(norm);
                              return next;
                            });
                          } else {
                            selectAndInspect(entry, false);
                          }
                        }}
                        className="w-full px-2 py-1.5 rounded-[7px] flex items-center justify-between gap-2 text-left text-[12px] cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                        style={{
                          paddingLeft: `${8 + depth * 13}px`,
                          background: isSel ? "var(--ck-accent)" : undefined,
                          color: isSel ? "#FFFFFF" : "var(--ck-on-surface)",
                        }}
                      >
                        <span className="flex items-center gap-1.5 min-w-0">
                          {entry.isDirectory ? (
                            isCollapsed ? (
                              <ChevronRight size={11} className="shrink-0 opacity-70" />
                            ) : (
                              <ChevronDown size={11} className="shrink-0 opacity-70" />
                            )
                          ) : sortMode === "tree" && !queryLower ? (
                            <span className="w-[11px] shrink-0" />
                          ) : null}

                          <EntryIcon
                            entryPath={entry.path}
                            isDirectory={entry.isDirectory}
                            selected={isSel}
                          />

                          <span className="min-w-0 flex flex-col">
                            <span className="truncate font-medium">{displayName}</span>
                            {parentSub && (
                              <span
                                className="font-mono-ck text-[10px] truncate"
                                style={{
                                  color: isSel ? "rgba(255,255,255,0.78)" : "var(--ck-on-surface-muted)",
                                }}
                              >
                                {parentSub}
                              </span>
                            )}
                          </span>
                        </span>

                        {entry.isDirectory && isCollapsed && hiddenDescCount > 0 ? (
                          <span
                            className="font-mono-ck text-[10px] px-1.5 py-0.5 rounded-full shrink-0"
                            style={{
                              background: "var(--ck-surface)",
                              color: "var(--ck-on-surface-muted)",
                            }}
                          >
                            {hiddenDescCount}
                          </span>
                        ) : !entry.isDirectory && entry.uncompressedSize > 0 ? (
                          <span
                            className="font-mono-ck text-[11px] shrink-0"
                            style={{
                              color: isSel ? "rgba(255,255,255,0.85)" : "var(--ck-on-surface-muted)",
                            }}
                          >
                            {formatBytes(entry.uncompressedSize)}
                          </span>
                        ) : null}
                      </button>
                    </div>
                  );
                })}
              </div>
            </div>

            {/* Draggable Split Resize Divider (double-click resets width) */}
            <div
              onMouseDown={startDividerDrag}
              onDoubleClick={() => setListWidthPct(36)}
              className="w-[4px] shrink-0 cursor-col-resize hover:bg-[var(--ck-outline)] transition-colors"
              style={{
                background: "var(--ck-outline-variant)",
              }}
            />
          </>
        )}

        {/* Right: On-Demand Single Entry Stage + Toolbar */}
        <div
          className="flex-1 min-w-0 h-full flex flex-col overflow-hidden"
          style={{ background: "var(--ck-surface-container)" }}
        >
          {selectedEntry && (
            <div
              className="px-3.5 py-2 flex items-center justify-between gap-2 shrink-0"
              style={{
                background: "var(--ck-surface)",
                borderBottom: "1px solid var(--ck-outline-variant)",
              }}
            >
              <div className="flex items-center gap-2 min-w-0">
                <button
                  type="button"
                  onClick={() => setIsPreviewExpanded((v) => !v)}
                  className="w-6 h-6 rounded-[6px] flex items-center justify-center cursor-pointer shrink-0"
                  style={{
                    background: isPreviewExpanded
                      ? "var(--ck-accent-container)"
                      : "var(--ck-surface-container)",
                    color: isPreviewExpanded ? "var(--ck-accent)" : "var(--ck-on-surface-variant)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {isPreviewExpanded ? <Minimize2 size={12} /> : <PanelLeft size={12} />}
                </button>

                <div className="min-w-0 flex flex-col">
                  <div className="flex items-center gap-1.5 min-w-0">
                    <span
                      className="text-[13px] font-semibold truncate"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {selectedEntry.path.replace(/\/+$/, "").split("/").pop()}
                    </span>
                    {formatBadge && (
                      <span
                        className="font-mono-ck text-[10px] font-medium px-1.5 py-0.5 rounded-full shrink-0"
                        style={{
                          background: "var(--ck-accent-container)",
                          color: "var(--ck-on-accent-container)",
                        }}
                      >
                        {formatBadge}
                      </span>
                    )}
                  </div>
                  <div
                    className="font-mono-ck text-[11px] truncate"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                    title={selectedEntry.path}
                  >
                    {selectedEntry.path}
                    {selectedEntry.uncompressedSize > 0
                      ? ` · ${formatBytes(selectedEntry.uncompressedSize)}`
                      : ""}
                  </div>
                </div>
              </div>

              <div className="flex items-center gap-1.5 shrink-0">
                {entryPreview &&
                  (entryPreview.type === "markdown" || entryPreview.type === "html") && (
                    <CompactSegmentedToggle
                      value={isEntrySourceMode}
                      onChange={setIsEntrySourceMode}
                      options={[
                        { value: false, label: t("preview.rendered", lang), icon: <Eye size={11} /> },
                        { value: true, label: t("preview.source", lang), icon: <Code2 size={11} /> },
                      ]}
                    />
                  )}

                {navigableFiles.length > 1 && (
                  <div className="inline-flex items-center gap-0.5">
                    <button
                      type="button"
                      disabled={currentFileIdx <= 0}
                      onClick={() => stepFile(-1)}
                      className="w-6 h-6 rounded-[6px] flex items-center justify-center disabled:opacity-35 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                      style={{
                        background: "var(--ck-surface-container)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      <ChevronLeft size={13} />
                    </button>
                    <span
                      className="font-mono-ck text-[10px] px-1.5 py-0.5 rounded-[5px] mr-0.5 hidden sm:inline"
                      style={{
                        background: "var(--ck-surface-container)",
                        color: "var(--ck-on-surface-muted)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      ←/→
                    </span>
                    <button
                      type="button"
                      disabled={currentFileIdx >= navigableFiles.length - 1}
                      onClick={() => stepFile(1)}
                      className="w-6 h-6 rounded-[6px] flex items-center justify-center disabled:opacity-35 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                      style={{
                        background: "var(--ck-surface-container)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      <ChevronRight size={13} />
                    </button>
                  </div>
                )}
              </div>
            </div>
          )}

          {/* Entry Preview Body (isolated in ErrorBoundary so a corrupt nested PDF/sheet never crashes the archive tree) */}
          <div className="flex-1 min-h-0 overflow-hidden">
            <PreviewStageErrorBoundary
              resetKey={`${path}::${selectedPath ?? ""}::${entryPreview?.type ?? "none"}`}
              itemName={selectedEntry?.path.replace(/\/+$/, "").split("/").pop() ?? "Entry"}
              compact
              lang={lang}
            >
            <div className="w-full h-full overflow-auto">
            {entryLoading ? (
              <div
                className="h-full flex items-center justify-center text-[13px] pb-16"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                {t("preview.extracting_entry", lang)}
              </div>
            ) : !entryPreview ? (
              <div className="h-full flex flex-col items-center justify-center gap-2 p-6 pb-20 text-center">
                <Eye size={22} style={{ color: "var(--ck-accent)" }} />
                <div className="text-[13px] font-medium" style={{ color: "var(--ck-on-surface)" }}>
                  {t("preview.archive_direct_title", lang)}
                </div>
              </div>
            ) : entryPreview.type === "image" ? (
              <div className="h-full flex items-center justify-center p-5 pb-20">
                <div
                  className="p-3 rounded-[10px] flex items-center justify-center max-w-full max-h-full shadow-sm"
                  style={{
                    ...CHECKERBOARD_STYLE,
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <img
                    src={entryPreview.dataUrl}
                    alt={selectedEntry?.path ?? "Archive image"}
                    className="max-w-full max-h-[62vh] object-contain rounded-[6px]"
                  />
                </div>
              </div>
            ) : entryPreview.type === "pdf" ? (
              <DocumentAndPdfStage
                path={entryPreview.tempFilePath}
                formatLabel="PDF"
                isPdf
                pageCount={entryPreview.pageCount}
                snippet={entryPreview.snippet}
                compact
              />
            ) : entryPreview.type === "spreadsheet" ? (
              <SpreadsheetStage sheets={entryPreview.sheets} compact />
            ) : entryPreview.type === "document" ? (
              <DocumentAndPdfStage
                path={selectedEntry?.path ?? ""}
                formatLabel={entryPreview.formatLabel}
                isPdf={false}
                pageCount={entryPreview.pageCount}
                snippet={entryPreview.snippet}
                embeddedThumbnailDataUrl={entryPreview.embeddedThumbnailDataUrl}
                compact
              />
            ) : entryPreview.type === "plainText" ? (
              <PlainTextStage
                path={selectedEntry?.path ?? ""}
                lines={entryPreview.lines}
                truncated={entryPreview.truncated}
                encodingName={entryPreview.encodingName}
                characterCount={entryPreview.characterCount}
                isProseDocument={entryPreview.isProseDocument}
                compact
              />
            ) : entryPreview.type === "markdown" ? (
              <MarkdownStage
                path={selectedEntry?.path ?? ""}
                blocks={entryPreview.blocks}
                sourceLines={entryPreview.sourceLines}
                truncated={entryPreview.truncated}
                encodingName={entryPreview.encodingName}
                externalSourceMode={isEntrySourceMode}
                compact
              />
            ) : entryPreview.type === "html" ? (
              <HtmlStage
                title={entryPreview.title}
                sourceLines={entryPreview.sourceLines}
                inlineHtml={entryPreview.inlineHtml}
                truncated={entryPreview.truncated}
                encodingName={entryPreview.encodingName}
                externalSourceMode={isEntrySourceMode}
                compact
              />
            ) : entryPreview.type === "nestedArchive" ? (
              <div className="p-5 pb-24 flex flex-col gap-3">
                <div
                  className="rounded-[12px] p-3.5 flex items-center gap-3"
                  style={{
                    background: "var(--ck-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <Archive size={16} style={{ color: "var(--ck-warning)" }} />
                  <div className="text-[13px] font-semibold" style={{ color: "var(--ck-on-surface)" }}>
                    {tf(
                      "preview.nested_archive",
                      [
                        entryPreview.formatLabel,
                        entryPreview.entries.length,
                        formatBytes(entryPreview.totalUncompressedBytes),
                      ],
                      lang
                    )}
                  </div>
                </div>
                <div className="flex flex-col gap-1">
                  {entryPreview.entries.slice(0, 80).map((ne) => (
                    <div
                      key={ne.id}
                      className="font-mono-ck text-[11px] px-2.5 py-1.5 rounded-[6px] flex justify-between gap-3"
                      style={{
                        background: "var(--ck-surface)",
                        color: "var(--ck-on-surface-variant)",
                      }}
                    >
                      <span className="truncate">{ne.path}</span>
                      {ne.uncompressedSize > 0 && (
                        <span className="shrink-0 opacity-75">
                          {formatBytes(ne.uncompressedSize)}
                        </span>
                      )}
                    </div>
                  ))}
                </div>
              </div>
            ) : (
              <div className="h-full flex flex-col items-center justify-center gap-3 p-6 pb-20 text-center">
                <span className="text-[13px] max-w-[340px]" style={{ color: "var(--ck-on-surface-muted)" }}>
                  {localizeBackendError(entryPreview.reason, lang)}
                </span>
                {selectedEntry && !isEncrypted && canInspectEntries && (
                  <button
                    type="button"
                    onClick={() => void inspectEntry(selectedEntry)}
                    className="inline-flex items-center gap-1.5 px-3 py-1 rounded-[7px] text-[12px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                    style={{
                      background: "var(--ck-surface)",
                      color: "var(--ck-on-surface)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    <RotateCw size={12} />
                    <span>{t("preview.retry", lang)}</span>
                  </button>
                )}
              </div>
            )}
            </div>
            </PreviewStageErrorBoundary>
          </div>
        </div>
      </div>
    </div>
  );
};
