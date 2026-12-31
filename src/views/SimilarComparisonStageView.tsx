import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  Check,
  CheckSquare,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Columns2,
  ExternalLink,
  Eye,
  EyeOff,
  Folder,
  FolderOpen,
  LayoutGrid,
  Link2,
  Loader2,
  Maximize2,
  Minimize2,
  PanelLeft,
  PanelRight,
  RotateCcw,
  Sparkles,
  Square,
  Trash2,
} from "lucide-react";
import {
  getActiveComparisonGroups,
  useWorkbenchStore,
} from "../store/workbenchStore";
import type { ComparisonGroupKind, FileItem, PreviewPayload } from "../types/peeksort";
import { PhysicalKeycap } from "../components/DesignPrimitives";
import { PeekSortErrorBoundary } from "../components/ErrorBoundary";
import { BrandAppMenu, handleWindowDragMouseDown } from "../components/WindowTitleBar";
import { PreviewStageRouter } from "./previews/PreviewStageRouter";
import { toAssetUrl } from "../services/tauriBridge";
import { getDisplayKey } from "../keyboard/router";
import { formatBytes, formatTimestamp, t, tf } from "../i18n";

const MIN_COLUMN_WIDTH = 290;
const DIVIDER_HIT_WIDTH = 10;
const SCALE_PRESETS = [0.8, 1.0, 1.35, 1.7, 2.1] as const;
const MAX_COMPARISON_SOURCE_LINES = 2000;

function recommendationHintKey(kind: ComparisonGroupKind): string {
  if (kind === "exactDuplicate") return "compare.recommended_exact_hint";
  if (kind === "versionSeries") return "compare.recommended_version_hint";
  return "compare.recommended_similar_hint";
}

function groupBadgeKey(kind: ComparisonGroupKind): string {
  if (kind === "exactDuplicate") return "group.exact_duplicate";
  if (kind === "versionSeries") return "group.version_series";
  return "group.similar_image";
}

function formatPaneExtraMeta(
  payload: PreviewPayload | undefined,
  lang: Parameters<typeof t>[1]
): string | null {
  if (!payload) return null;
  if (payload.type === "image") {
    const parts: string[] = [];
    if (payload.pixelWidth && payload.pixelHeight) {
      parts.push(`${payload.pixelWidth}×${payload.pixelHeight}`);
    }
    if (payload.exif?.cameraModel) {
      parts.push(payload.exif.cameraModel);
    }
    return parts.length > 0 ? parts.join(" · ") : null;
  }
  if (payload.type === "document" && payload.pageCount && payload.pageCount > 0) {
    return tf("preview.pages_count", [payload.pageCount], lang);
  }
  if (payload.type === "spreadsheet" && payload.sheets.length > 0) {
    return `${payload.sheets.length}×`;
  }
  return null;
}

/**
 * 1:1 port of macOS SimilarComparisonStageView.swift:
 * - Minimal 48px header (badge + keep/trash count + compact ‹ 1/N › pager + Columns/Grid + Scale Popover + Synced Format Controls + Widescreen)
 * - Full embedded rich previews inside every pane (all 22 PreviewPayload types via PreviewStageRouter)
 * - Columns draggable vertical splitters + Grid draggable bottom height handle + double-click reset
 * - Single-File Lightbox Magnification modal
 * - Bottom centered floating Liquid Glass action dock (single destructive focus + Undo)
 * - 100% localized via t()/tf()
 */
export const SimilarComparisonStageView: React.FC<{ isDark?: boolean }> = ({
  isDark = false,
}) => {
  const items = useWorkbenchStore((s) => s.items);
  const groups = useWorkbenchStore((s) => s.groups);
  const activePool = useWorkbenchStore((s) => s.activePool);
  const similarKindFilter = useWorkbenchStore((s) => s.similarKindFilter);
  const activeGroupId = useWorkbenchStore((s) => s.activeComparisonGroupId);
  const activeItemId = useWorkbenchStore((s) => s.activeItemId);
  const keepMap = useWorkbenchStore((s) => s.comparisonKeepIds);
  const comparisonState = useWorkbenchStore((s) => s.comparisonState);
  const previewCache = useWorkbenchStore((s) => s.previewCache);
  const settings = useWorkbenchStore((s) => s.settings);
  const history = useWorkbenchStore((s) => s.history);
  const isPerformingBatchDiskAction = useWorkbenchStore((s) => s.isPerformingBatchDiskAction);

  const setActivePool = useWorkbenchStore((s) => s.setActivePool);
  const updateSettings = useWorkbenchStore((s) => s.updateSettings);
  const stepComparisonGroup = useWorkbenchStore((s) => s.stepComparisonGroup);
  const toggleComparisonKeep = useWorkbenchStore((s) => s.toggleComparisonKeep);
  const setComparisonLayout = useWorkbenchStore((s) => s.setComparisonLayout);
  const setComparisonScale = useWorkbenchStore((s) => s.setComparisonScale);
  const setComparisonScalePopoverOpen = useWorkbenchStore(
    (s) => s.setComparisonScalePopoverOpen
  );
  const setComparisonColumnWeights = useWorkbenchStore((s) => s.setComparisonColumnWeights);
  const resetComparisonColumnWeights = useWorkbenchStore((s) => s.resetComparisonColumnWeights);
  const setComparisonGridRowHeight = useWorkbenchStore((s) => s.setComparisonGridRowHeight);
  const resetComparisonSizes = useWorkbenchStore((s) => s.resetComparisonSizes);
  const toggleComparisonCanvasExpanded = useWorkbenchStore((s) => s.toggleComparisonCanvasExpanded);
  const setFocusedComparisonItem = useWorkbenchStore((s) => s.setFocusedComparisonItem);
  const stepFocusedComparisonItem = useWorkbenchStore((s) => s.stepFocusedComparisonItem);
  const toggleComparisonItemVisibility = useWorkbenchStore((s) => s.toggleComparisonItemVisibility);
  const showAllComparisonItems = useWorkbenchStore((s) => s.showAllComparisonItems);
  const toggleComparisonSyncImageZoom = useWorkbenchStore((s) => s.toggleComparisonSyncImageZoom);
  const toggleComparisonDocTextMode = useWorkbenchStore((s) => s.toggleComparisonDocTextMode);
  const toggleComparisonSyncPdfPage = useWorkbenchStore((s) => s.toggleComparisonSyncPdfPage);
  const stepComparisonSharedPdfPage = useWorkbenchStore((s) => s.stepComparisonSharedPdfPage);
  const setComparisonLightboxItem = useWorkbenchStore((s) => s.setComparisonLightboxItem);
  const loadComparisonPreviews = useWorkbenchStore((s) => s.loadComparisonPreviews);
  const trashSingleComparisonItem = useWorkbenchStore((s) => s.trashSingleComparisonItem);
  const commitComparisonGroupSplit = useWorkbenchStore((s) => s.commitComparisonGroupSplit);
  const undoLast = useWorkbenchStore((s) => s.undoLast);
  const revealActiveInExplorer = useWorkbenchStore((s) => s.revealActiveInExplorer);
  const openActiveInDefaultApp = useWorkbenchStore((s) => s.openActiveInDefaultApp);
  const registerLocalOverlay = useWorkbenchStore((s) => s.registerLocalOverlay);
  const closeLocalOverlaysToken = useWorkbenchStore((s) => s.closeLocalOverlaysToken);

  const lang = settings.languageCode;
  const stageRef = useRef<HTMLDivElement | null>(null);
  const scalePopoverRef = useRef<HTMLDivElement | null>(null);
  const activeResizeCleanupRef = useRef<(() => void) | null>(null);
  const [stageWidth, setStageWidth] = useState(960);

  useEffect(() => {
    return () => {
      activeResizeCleanupRef.current?.();
      activeResizeCleanupRef.current = null;
    };
  }, []);
  const isScalePopoverOpen = comparisonState.isScalePopoverOpen;
  const [paneMenu, setPaneMenu] = useState<{ item: FileItem; x: number; y: number } | null>(null);

  const isPaneMenuOpen = Boolean(paneMenu);
  useEffect(() => {
    if (!isPaneMenuOpen) return;
    return registerLocalOverlay();
  }, [isPaneMenuOpen, registerLocalOverlay]);

  const lastCloseTokenRef = useRef(closeLocalOverlaysToken);
  useEffect(() => {
    if (closeLocalOverlaysToken === lastCloseTokenRef.current) return;
    lastCloseTokenRef.current = closeLocalOverlaysToken;
    setPaneMenu(null);
  }, [closeLocalOverlaysToken]);

  // Track stage container width for responsive column & grid sizing
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        if (entry.contentRect.width > 0) {
          setStageWidth(entry.contentRect.width);
        }
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Dismiss scale popover & pane context menu on outside click
  useEffect(() => {
    if (!isScalePopoverOpen && !paneMenu) return;
    const onDown = (e: MouseEvent) => {
      if (
        isScalePopoverOpen &&
        scalePopoverRef.current &&
        !scalePopoverRef.current.contains(e.target as Node)
      ) {
        setComparisonScalePopoverOpen(false);
      }
      if (paneMenu) {
        setPaneMenu(null);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [isScalePopoverOpen, paneMenu, setComparisonScalePopoverOpen]);

  const visibleGroups = useMemo(
    () =>
      getActiveComparisonGroups({
        items,
        groups,
        activePool,
        similarKindFilter,
      }),
    [items, groups, activePool, similarKindFilter]
  );

  const currentGroup = useMemo(() => {
    if (visibleGroups.length === 0) return null;
    return visibleGroups.find((g) => g.id === activeGroupId) ?? visibleGroups[0];
  }, [visibleGroups, activeGroupId]);

  const currentGroupIdx = useMemo(() => {
    if (!currentGroup) return 0;
    const idx = visibleGroups.findIndex((g) => g.id === currentGroup.id);
    return idx >= 0 ? idx : 0;
  }, [visibleGroups, currentGroup]);

  const pendingById = useMemo(() => {
    const map = new Map<string, FileItem>();
    for (let i = 0; i < items.length; i++) {
      if (items[i].status === "pending") map.set(items[i].id, items[i]);
    }
    return map;
  }, [items]);

  const groupItems = useMemo(() => {
    if (!currentGroup) return [];
    const out: FileItem[] = [];
    for (let i = 0; i < currentGroup.itemIds.length; i++) {
      const found = pendingById.get(currentGroup.itemIds[i]);
      if (found) out.push(found);
    }
    return out;
  }, [currentGroup, pendingById]);

  const hiddenSet = useMemo(
    () => new Set(comparisonState.hiddenItemIds),
    [comparisonState.hiddenItemIds]
  );

  const visibleItems = useMemo(() => {
    const filtered = groupItems.filter((it) => !hiddenSet.has(it.id));
    return filtered.length > 0 ? filtered : groupItems;
  }, [groupItems, hiddenSet]);

  // Preload full rich previews for all items in the active group
  useEffect(() => {
    if (groupItems.length > 0) {
      void loadComparisonPreviews(groupItems);
    }
  }, [currentGroup?.id, groupItems.length, loadComparisonPreviews]);

  const undoCount = useMemo(
    () => history.filter((tx) => !tx.isReverted).length,
    [history]
  );

  if (!currentGroup || groupItems.length === 0) {
    return (
      <div
        className="w-full h-full flex flex-col items-center justify-center gap-3 p-8 text-center"
        style={{ background: "var(--ck-surface-container)" }}
      >
        <div
          className="w-12 h-12 rounded-[14px] flex items-center justify-center"
          style={{
            background: "var(--ck-success-container)",
            color: "var(--ck-success)",
          }}
        >
          <Sparkles size={22} />
        </div>
        <div
          className="text-[15px] font-semibold"
          style={{ color: "var(--ck-on-surface)" }}
        >
          {t("compare.empty_title", lang)}
        </div>
        <button
          type="button"
          onClick={() => setActivePool({ kind: "slice", sliceIndex: 0 })}
          className="ck-pressable mt-1 px-4 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer"
          style={{
            background: "var(--ck-accent)",
            color: "var(--ck-on-accent)",
          }}
        >
          {t("common.back_to_all", lang)}
        </button>
      </div>
    );
  }

  const keptIds = new Set(keepMap[currentGroup.id] ?? [currentGroup.recommendedKeepId]);
  const trashItems = groupItems.filter((i) => !keptIds.has(i.id));
  const trashBytes = trashItems.reduce((sum, i) => sum + i.sizeBytes, 0);

  // Smart diff-only highlighting (1:1 macOS SimilarComparisonStageView.swift:41-59)
  // Uses iterative scan instead of Math.max(...arr) to prevent call-stack overflow on huge duplicate groups
  let largestByteSize = 0;
  let newestModifiedAt = 0;
  const distinctSizes = new Set<number>();
  const distinctMinutes = new Set<number>();
  for (let i = 0; i < groupItems.length; i++) {
    const it = groupItems[i];
    if (i === 0 || it.sizeBytes > largestByteSize) largestByteSize = it.sizeBytes;
    if (i === 0 || it.modifiedAt > newestModifiedAt) newestModifiedAt = it.modifiedAt;
    if (distinctSizes.size < 2) distinctSizes.add(it.sizeBytes);
    if (distinctMinutes.size < 2) distinctMinutes.add(Math.floor(it.modifiedAt / 60));
  }
  const hasSizeDifference = groupItems.length > 1 && distinctSizes.size > 1;
  const hasMeaningfulDateHighlight =
    groupItems.length > 1 &&
    currentGroup.kind !== "exactDuplicate" &&
    distinctMinutes.size > 1;

  // Format capabilities in current group for header synced controls
  const hasImageItems = visibleItems.some((i) => i.category === "image");
  const hasOfficeDocItems = visibleItems.some(
    (i) => i.category === "document" && i.extension.toLowerCase() !== "pdf"
  );
  const hasMultiPagePdfs =
    visibleItems.filter((i) => {
      const p = previewCache[i.path];
      return p?.type === "document" && p.isPdf && (p.pageCount ?? 0) > 1;
    }).length >= 2;

  const focusedId = comparisonState.focusedItemId ?? activeItemId;
  const lightboxItem = comparisonState.lightboxItemId
    ? groupItems.find((i) => i.id === comparisonState.lightboxItemId) ?? null
    : null;

  const scalePercent = Math.round(comparisonState.scaleFactor * 100);
  const isSizeModified =
    Math.abs(comparisonState.scaleFactor - 1.0) > 0.01 ||
    Object.keys(comparisonState.columnWeights).length > 0 ||
    Math.abs(comparisonState.gridRowHeight - 460) > 1;

  const undoKey = getDisplayKey(settings.keyBindings, "undoAtomic");

  // Compute column widths for side-by-side mode
  const colCount = Math.max(1, visibleItems.length);
  const dividerTotal = Math.max(0, colCount - 1) * DIVIDER_HIT_WIDTH;
  const availableForPanes = Math.max(MIN_COLUMN_WIDTH, stageWidth - dividerTotal);
  const targetTotalPanesWidth = Math.max(
    availableForPanes * comparisonState.scaleFactor,
    colCount * MIN_COLUMN_WIDTH
  );
  const weights = visibleItems.map((it) => comparisonState.columnWeights[it.id] ?? 1.0);
  const weightSum = Math.max(0.001, weights.reduce((a, b) => a + b, 0));
  const paneWidths = weights.map((w) =>
    Math.max(MIN_COLUMN_WIDTH * 0.72, targetTotalPanesWidth * (w / weightSum))
  );

  // Grid mode dimensions
  const gridCols =
    stageWidth >= 1220 && visibleItems.length >= 3 && comparisonState.scaleFactor <= 1.15
      ? 3
      : 2;
  const effectiveGridCardHeight = Math.min(
    1080,
    Math.max(260, Math.round(comparisonState.gridRowHeight * comparisonState.scaleFactor))
  );

  const startColumnResize = (
    e: React.MouseEvent,
    leftId: string,
    rightId: string,
    baseLeftWidth: number,
    baseRightWidth: number
  ) => {
    e.preventDefault();
    activeResizeCleanupRef.current?.();
    const startX = e.clientX;
    const pairTotal = baseLeftWidth + baseRightWidth;
    const effectiveMin = Math.min(220, pairTotal * 0.35);

    const onMove = (ev: MouseEvent) => {
      const delta = ev.clientX - startX;
      const nextLeft = Math.min(Math.max(effectiveMin, baseLeftWidth + delta), pairTotal - effectiveMin);
      const nextRight = pairTotal - nextLeft;
      const newLeftWeight = (nextLeft / targetTotalPanesWidth) * weightSum;
      const newRightWeight = (nextRight / targetTotalPanesWidth) * weightSum;
      setComparisonColumnWeights(leftId, newLeftWeight, rightId, newRightWeight);
    };
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      window.removeEventListener("blur", cleanup);
      if (activeResizeCleanupRef.current === cleanup) {
        activeResizeCleanupRef.current = null;
      }
    };
    activeResizeCleanupRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
    window.addEventListener("blur", cleanup);
  };

  const startGridHeightResize = (e: React.MouseEvent) => {
    e.preventDefault();
    activeResizeCleanupRef.current?.();
    const startY = e.clientY;
    const baseHeight = comparisonState.gridRowHeight;
    const scale = Math.max(0.5, comparisonState.scaleFactor);

    const onMove = (ev: MouseEvent) => {
      const delta = (ev.clientY - startY) / scale;
      setComparisonGridRowHeight(baseHeight + delta);
    };
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      window.removeEventListener("blur", cleanup);
      if (activeResizeCleanupRef.current === cleanup) {
        activeResizeCleanupRef.current = null;
      }
    };
    activeResizeCleanupRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
    window.addEventListener("blur", cleanup);
  };

  return (
    <div
      ref={stageRef}
      className="w-full h-full flex flex-col overflow-hidden relative"
      style={{ background: "var(--ck-surface-container)" }}
    >
      {/* ==================== 1. MINIMAL RESPONSIVE HEADER ==================== */}
      <header
        data-tauri-drag-region
        onMouseDown={handleWindowDragMouseDown}
        className={`min-h-[48px] pl-5 py-1.5 flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5 shrink-0 select-none ${
          settings.isRightListCollapsed ? "pr-[136px]" : "pr-5"
        }`}
        style={{
          background: "var(--ck-surface-container)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        {/* Left: Collapsed Left Sidebar Reopen, Back (if lightbox), Group Kind Badge, Keep/Trash Summary, Compact ‹ 1/N › Pager */}
        <div className="flex items-center gap-2 min-w-0 flex-wrap">
          {settings.isLeftSidebarCollapsed && (
            <div className="flex items-center gap-1 shrink-0 mr-1">
              <button
                type="button"
                onClick={() => void updateSettings({ isLeftSidebarCollapsed: false })}
                title={t("titlebar.toggle_sidebar", lang)}
                aria-label={t("titlebar.toggle_sidebar", lang)}
                className="ck-pressable ck-titlebar-icon-btn w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer"
              >
                <PanelLeft size={14.5} strokeWidth={1.6} />
              </button>
              <BrandAppMenu isDark={isDark} compact />
              <span
                aria-hidden="true"
                className="w-[1px] h-3.5 mx-1 shrink-0"
                style={{ background: "var(--ck-outline-variant)" }}
              />
            </div>
          )}

          {lightboxItem && (
            <button
              type="button"
              onClick={() => setComparisonLightboxItem(null)}
              className="ck-pressable inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[12px] font-semibold shrink-0 cursor-pointer"
              style={{
                background: "var(--ck-accent-container)",
                color: "var(--ck-on-accent-container)",
                border: "1px solid var(--ck-accent-border)",
              }}
            >
              <ArrowLeft size={12} />
              <span>{t("compare.columns", lang)}</span>
            </button>
          )}

          <span
            className="text-[14px] font-semibold shrink-0"
            style={{ color: "var(--ck-on-surface)" }}
          >
            {t(groupBadgeKey(currentGroup.kind), lang)}
          </span>

          <span
            className="font-mono-ck text-[12px] shrink-0"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            {tf(
              "compare.keep_trash_summary",
              [groupItems.length, keptIds.size, trashItems.length],
              lang
            )}
          </span>

          {visibleGroups.length > 1 && (
            <div
              className="inline-flex items-center gap-0.5 px-1 py-0.5 rounded-[8px] shrink-0"
              style={{
                background: "var(--ck-surface)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <button
                type="button"
                onClick={() => stepComparisonGroup(-1)}
                title="Shift+↑"
                className="w-5 h-5 rounded-[5px] flex items-center justify-center cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                style={{ color: "var(--ck-on-surface-variant)" }}
              >
                <ChevronLeft size={12} />
              </button>
              <span
                className="font-mono-ck text-[11px] font-medium px-1"
                style={{ color: "var(--ck-on-surface-variant)" }}
              >
                {currentGroupIdx + 1} / {visibleGroups.length}
              </span>
              <button
                type="button"
                onClick={() => stepComparisonGroup(1)}
                title="Shift+↓"
                className="w-5 h-5 rounded-[5px] flex items-center justify-center cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                style={{ color: "var(--ck-on-surface-variant)" }}
              >
                <ChevronRight size={12} />
              </button>
            </div>
          )}

          {comparisonState.hiddenItemIds.length > 0 && (
            <button
              type="button"
              onClick={() => showAllComparisonItems()}
              className="ck-pressable inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[11px] font-medium shrink-0 cursor-pointer"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <Eye size={11} />
              <span>+{comparisonState.hiddenItemIds.length}</span>
            </button>
          )}
        </div>

        {/* Right: Compact Icon & Short-Code Controls (No Red Delete Button Here!) */}
        <div className="flex items-center gap-1.5 flex-wrap shrink-0 ml-auto">
          {/* Columns / Grid Segmented Toggle */}
          {!lightboxItem && (
            <div
              className="inline-flex rounded-[8px] p-0.5"
              style={{
                background: "var(--ck-surface)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <button
                type="button"
                onClick={() => setComparisonLayout("columns")}
                title={t("compare.columns", lang)}
                className="w-[26px] h-[22px] rounded-[6px] flex items-center justify-center cursor-pointer"
                style={{
                  background:
                    comparisonState.layout === "columns"
                      ? "var(--ck-surface-container)"
                      : "transparent",
                  color:
                    comparisonState.layout === "columns"
                      ? "var(--ck-on-surface)"
                      : "var(--ck-on-surface-variant)",
                  boxShadow:
                    comparisonState.layout === "columns"
                      ? "0 1px 2px rgba(0,0,0,0.08)"
                      : "none",
                }}
              >
                <Columns2 size={13} />
              </button>
              <button
                type="button"
                onClick={() => setComparisonLayout("grid")}
                title={t("compare.grid", lang)}
                className="w-[26px] h-[22px] rounded-[6px] flex items-center justify-center cursor-pointer"
                style={{
                  background:
                    comparisonState.layout === "grid"
                      ? "var(--ck-surface-container)"
                      : "transparent",
                  color:
                    comparisonState.layout === "grid"
                      ? "var(--ck-on-surface)"
                      : "var(--ck-on-surface-variant)",
                  boxShadow:
                    comparisonState.layout === "grid"
                      ? "0 1px 2px rgba(0,0,0,0.08)"
                      : "none",
                }}
              >
                <LayoutGrid size={13} />
              </button>
            </div>
          )}

          {/* Scale Factor Popover (100% ▾) */}
          {!lightboxItem && (
            <div ref={scalePopoverRef} className="relative">
              <button
                type="button"
                onClick={() => setComparisonScalePopoverOpen(!isScalePopoverOpen)}
                title={`${t("compare.scale_popover", lang)} (Ctrl+ / Ctrl- / Ctrl+0)`}
                className="ck-pressable h-[26px] px-2 rounded-[8px] inline-flex items-center gap-1 font-mono-ck text-[11px] font-medium cursor-pointer"
                style={{
                  background: isSizeModified
                    ? "var(--ck-accent-container)"
                    : "var(--ck-surface)",
                  color: isSizeModified
                    ? "var(--ck-on-accent-container)"
                    : "var(--ck-on-surface-variant)",
                  border: isSizeModified
                    ? "1px solid var(--ck-accent-border)"
                    : "1px solid var(--ck-outline-variant)",
                }}
              >
                <span>{scalePercent}%</span>
                <ChevronDown size={10} className="opacity-75" />
              </button>

              {isScalePopoverOpen && (
                <div
                  className="absolute right-0 top-[32px] z-40 w-[268px] rounded-[12px] p-3.5 flex flex-col gap-3"
                  style={{
                    background: "var(--ck-surface-container)",
                    border: "1px solid var(--ck-outline)",
                    boxShadow: "0 16px 40px rgba(0,0,0,0.18)",
                  }}
                >
                  <div className="flex items-center justify-between">
                    <span
                      className="text-[12px] font-semibold"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {t("compare.scale_popover", lang)}
                    </span>
                    <button
                      type="button"
                      onClick={() => resetComparisonSizes()}
                      className="inline-flex items-center gap-1 text-[11px] font-medium cursor-pointer"
                      style={{ color: "var(--ck-accent)" }}
                    >
                      <RotateCcw size={10.5} />
                      <span>{t("compare.reset_sizes", lang)}</span>
                    </button>
                  </div>

                  {/* Scale Slider 75%–220% */}
                  <div className="flex flex-col gap-1">
                    <div className="flex items-center justify-between text-[12px]">
                      <span style={{ color: "var(--ck-on-surface-variant)" }}>
                        {t("compare.scale_popover", lang)}
                      </span>
                      <span
                        className="font-mono-ck font-semibold"
                        style={{ color: "var(--ck-on-surface)" }}
                      >
                        {scalePercent}%
                      </span>
                    </div>
                    <input
                      type="range"
                      min={0.75}
                      max={2.2}
                      step={0.05}
                      value={comparisonState.scaleFactor}
                      onChange={(e) => setComparisonScale(Number(e.target.value))}
                      className="w-full accent-[var(--ck-accent)] cursor-pointer"
                    />
                  </div>

                  {/* Grid Height Slider (280–900px) when in Grid mode */}
                  {comparisonState.layout === "grid" && (
                    <div className="flex flex-col gap-1">
                      <div className="flex items-center justify-between text-[12px]">
                        <span style={{ color: "var(--ck-on-surface-variant)" }}>
                          {t("compare.grid_height", lang)}
                        </span>
                        <span
                          className="font-mono-ck font-semibold"
                          style={{ color: "var(--ck-on-surface)" }}
                        >
                          {comparisonState.gridRowHeight} px
                        </span>
                      </div>
                      <input
                        type="range"
                        min={280}
                        max={900}
                        step={10}
                        value={comparisonState.gridRowHeight}
                        onChange={(e) => setComparisonGridRowHeight(Number(e.target.value))}
                        className="w-full accent-[var(--ck-accent)] cursor-pointer"
                      />
                    </div>
                  )}

                  {/* 5 Quick Scale Presets */}
                  <div className="grid grid-cols-5 gap-1">
                    {SCALE_PRESETS.map((preset) => {
                      const active = Math.abs(comparisonState.scaleFactor - preset) < 0.04;
                      return (
                        <button
                          key={preset}
                          type="button"
                          onClick={() => setComparisonScale(preset)}
                          className="font-mono-ck text-[11px] py-1 rounded-[6px] cursor-pointer"
                          style={{
                            background: active
                              ? "var(--ck-accent-container)"
                              : "var(--ck-surface)",
                            color: active
                              ? "var(--ck-on-accent-container)"
                              : "var(--ck-on-surface-variant)",
                            border: active
                              ? "1px solid var(--ck-accent-border)"
                              : "1px solid var(--ck-outline-variant)",
                            fontWeight: active ? 600 : 500,
                          }}
                        >
                          {Math.round(preset * 100)}%
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* Format-Specific Synced Controls */}
          {hasImageItems && (
            <button
              type="button"
              onClick={() => toggleComparisonSyncImageZoom()}
              title={t("compare.sync_zoom", lang)}
              className="ck-pressable h-[26px] px-2 rounded-[8px] font-mono-ck text-[11px] font-medium cursor-pointer"
              style={{
                background: comparisonState.syncImageZoom
                  ? "var(--ck-accent-container)"
                  : "var(--ck-surface)",
                color: comparisonState.syncImageZoom
                  ? "var(--ck-on-accent-container)"
                  : "var(--ck-on-surface-variant)",
                border: comparisonState.syncImageZoom
                  ? "1px solid var(--ck-accent-border)"
                  : "1px solid var(--ck-outline-variant)",
              }}
            >
              {comparisonState.syncImageZoom
                ? t("preview.actual_size", lang)
                : t("preview.fit", lang)}
            </button>
          )}

          {!hasImageItems && hasOfficeDocItems && (
            <button
              type="button"
              onClick={() => toggleComparisonDocTextMode()}
              className="ck-pressable h-[26px] px-2 rounded-[8px] text-[11px] font-medium cursor-pointer"
              style={{
                background: comparisonState.docTextMode
                  ? "var(--ck-accent-container)"
                  : "var(--ck-surface)",
                color: comparisonState.docTextMode
                  ? "var(--ck-on-accent-container)"
                  : "var(--ck-on-surface-variant)",
                border: comparisonState.docTextMode
                  ? "1px solid var(--ck-accent-border)"
                  : "1px solid var(--ck-outline-variant)",
              }}
            >
              {comparisonState.docTextMode
                ? t("compare.doc_text_mode", lang)
                : t("compare.doc_visual_mode", lang)}
            </button>
          )}

          {!hasImageItems && !hasOfficeDocItems && hasMultiPagePdfs && (
            <div className="inline-flex items-center gap-1">
              <button
                type="button"
                onClick={() => toggleComparisonSyncPdfPage()}
                title={t("compare.sync_page", lang)}
                className="ck-pressable w-[26px] h-[26px] rounded-[8px] flex items-center justify-center cursor-pointer"
                style={{
                  background: comparisonState.syncPdfPage
                    ? "var(--ck-accent-container)"
                    : "var(--ck-surface)",
                  color: comparisonState.syncPdfPage
                    ? "var(--ck-on-accent-container)"
                    : "var(--ck-on-surface-variant)",
                  border: comparisonState.syncPdfPage
                    ? "1px solid var(--ck-accent-border)"
                    : "1px solid var(--ck-outline-variant)",
                }}
              >
                <Link2 size={12} />
              </button>
              {comparisonState.syncPdfPage && (
                <div
                  className="h-[26px] px-1 rounded-[8px] inline-flex items-center gap-0.5"
                  style={{
                    background: "var(--ck-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <button
                    type="button"
                    onClick={() => stepComparisonSharedPdfPage(-1)}
                    className="w-4 h-5 flex items-center justify-center cursor-pointer"
                    style={{ color: "var(--ck-on-surface-variant)" }}
                  >
                    <ChevronLeft size={11} />
                  </button>
                  <span
                    className="font-mono-ck text-[11px] font-medium px-0.5"
                    style={{ color: "var(--ck-on-surface)" }}
                  >
                    P{comparisonState.sharedPdfPageIndex + 1}
                  </span>
                  <button
                    type="button"
                    onClick={() => stepComparisonSharedPdfPage(1)}
                    className="w-4 h-5 flex items-center justify-center cursor-pointer"
                    style={{ color: "var(--ck-on-surface-variant)" }}
                  >
                    <ChevronRight size={11} />
                  </button>
                </div>
              )}
            </div>
          )}

          {/* Widescreen Focus Toggle */}
          <button
            type="button"
            onClick={() => toggleComparisonCanvasExpanded()}
            title={`${t("compare.widescreen", lang)} (Esc)`}
            className="ck-pressable w-[28px] h-[26px] rounded-[8px] flex items-center justify-center cursor-pointer"
            style={{
              background: comparisonState.isCanvasExpanded
                ? "var(--ck-accent-container)"
                : "var(--ck-surface)",
              color: comparisonState.isCanvasExpanded
                ? "var(--ck-on-accent-container)"
                : "var(--ck-on-surface-variant)",
              border: comparisonState.isCanvasExpanded
                ? "1px solid var(--ck-accent-border)"
                : "1px solid var(--ck-outline-variant)",
            }}
          >
            {comparisonState.isCanvasExpanded ? (
              <Minimize2 size={12.5} strokeWidth={1.6} />
            ) : (
              <Maximize2 size={12.5} strokeWidth={1.6} />
            )}
          </button>

          {settings.isRightListCollapsed && (
            <button
              type="button"
              onClick={() => void updateSettings({ isRightListCollapsed: false })}
              title={t("titlebar.toggle_queue", lang)}
              aria-label={t("titlebar.toggle_queue", lang)}
              className="ck-pressable ck-titlebar-icon-btn w-7 h-[26px] rounded-[7px] flex items-center justify-center cursor-pointer"
            >
              <PanelRight size={14.5} strokeWidth={1.6} />
            </button>
          )}
        </div>
      </header>

      {/* ==================== 2. MAIN COMPARISON BODY ==================== */}
      <div className="flex-1 min-h-0 relative overflow-hidden">
        {comparisonState.layout === "columns" ? (
          /* Mode 1: Side-by-Side Columns with Draggable Vertical Splitters */
          <div className="w-full h-full overflow-x-auto overflow-y-hidden flex">
            <div
              className="flex h-full shrink-0"
              style={{ minWidth: "100%" }}
            >
              {visibleItems.map((item, idx) => (
                <React.Fragment key={item.id}>
                  <div
                    className="h-full shrink-0"
                    style={{ width: paneWidths[idx] }}
                  >
                    <ComparisonFilePane
                      item={item}
                      groupKind={currentGroup.kind}
                      payload={previewCache[item.path]}
                      isKept={keptIds.has(item.id)}
                      isRecommended={item.id === currentGroup.recommendedKeepId}
                      isFocused={item.id === focusedId}
                      isLargest={hasSizeDifference && item.sizeBytes === largestByteSize}
                      isNewest={hasMeaningfulDateHighlight && item.modifiedAt === newestModifiedAt}
                      globalImageZoom={comparisonState.syncImageZoom}
                      globalDocTextMode={comparisonState.docTextMode}
                      syncPdfPage={comparisonState.syncPdfPage}
                      sharedPdfPageIndex={comparisonState.sharedPdfPageIndex}
                      lang={lang}
                      onFocus={() => setFocusedComparisonItem(item.id)}
                      onToggleKeep={() => toggleComparisonKeep(currentGroup.id, item.id)}
                      onExpandLightbox={() => setComparisonLightboxItem(item.id)}
                      onReveal={() => void revealActiveInExplorer(item.path)}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        setFocusedComparisonItem(item.id);
                        setPaneMenu({ item, x: e.clientX, y: e.clientY });
                      }}
                    />
                  </div>

                  {idx < visibleItems.length - 1 && (
                    <div
                      onMouseDown={(e) =>
                        startColumnResize(
                          e,
                          visibleItems[idx].id,
                          visibleItems[idx + 1].id,
                          paneWidths[idx],
                          paneWidths[idx + 1]
                        )
                      }
                      onDoubleClick={() => resetComparisonColumnWeights()}
                      title={t("compare.reset_sizes", lang)}
                      className="w-[10px] shrink-0 h-full flex items-center justify-center cursor-col-resize group select-none relative"
                    >
                      <div
                        className="w-[1px] h-full"
                        style={{ background: "var(--ck-outline-variant)" }}
                      />
                      <div
                        className="absolute w-[3px] h-7 rounded-full transition-all group-hover:w-[4px] group-hover:h-9"
                        style={{ background: "var(--ck-outline)" }}
                      />
                    </div>
                  )}
                </React.Fragment>
              ))}
            </div>
          </div>
        ) : (
          /* Mode 2: Responsive Grid with Bottom Row-Height Drag Handle */
          <div
            className="w-full h-full overflow-y-auto px-5 pt-4 pb-24"
            style={{ background: "color-mix(in srgb, var(--ck-surface) 45%, var(--ck-surface-container))" }}
          >
            <div
              className="grid gap-3.5"
              style={{
                gridTemplateColumns: `repeat(${gridCols}, minmax(0, 1fr))`,
              }}
            >
              {visibleItems.map((item) => {
                const isFocused = item.id === focusedId;
                return (
                  <div
                    key={item.id}
                    className="rounded-[12px] overflow-hidden"
                    style={{
                      height: effectiveGridCardHeight,
                      border: isFocused
                        ? "1.5px solid var(--ck-accent)"
                        : "1px solid var(--ck-outline-variant)",
                      boxShadow: "0 2px 8px rgba(0,0,0,0.04)",
                    }}
                  >
                    <ComparisonFilePane
                      item={item}
                      groupKind={currentGroup.kind}
                      payload={previewCache[item.path]}
                      isKept={keptIds.has(item.id)}
                      isRecommended={item.id === currentGroup.recommendedKeepId}
                      isFocused={isFocused}
                      isLargest={hasSizeDifference && item.sizeBytes === largestByteSize}
                      isNewest={hasMeaningfulDateHighlight && item.modifiedAt === newestModifiedAt}
                      globalImageZoom={comparisonState.syncImageZoom}
                      globalDocTextMode={comparisonState.docTextMode}
                      syncPdfPage={comparisonState.syncPdfPage}
                      sharedPdfPageIndex={comparisonState.sharedPdfPageIndex}
                      lang={lang}
                      onFocus={() => setFocusedComparisonItem(item.id)}
                      onToggleKeep={() => toggleComparisonKeep(currentGroup.id, item.id)}
                      onExpandLightbox={() => setComparisonLightboxItem(item.id)}
                      onReveal={() => void revealActiveInExplorer(item.path)}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        setFocusedComparisonItem(item.id);
                        setPaneMenu({ item, x: e.clientX, y: e.clientY });
                      }}
                    />
                  </div>
                );
              })}
            </div>

            {/* Bottom Draggable Grid Height Handle (double-click resets to 460px) */}
            <div className="mt-3.5 flex justify-center">
              <div
                onMouseDown={startGridHeightResize}
                onDoubleClick={() => setComparisonGridRowHeight(460)}
                className="inline-flex items-center gap-2 px-3.5 py-1.5 rounded-full cursor-row-resize select-none transition-colors hover:bg-[var(--ck-surface-container)]"
                style={{
                  background: "var(--ck-surface)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                <span
                  className="w-10 h-1 rounded-full"
                  style={{ background: "var(--ck-outline)" }}
                />
                <span
                  className="font-mono-ck text-[11px]"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  {t("compare.grid_height", lang)} · {effectiveGridCardHeight} px
                </span>
              </div>
            </div>
          </div>
        )}

        {/* ==================== 3. SINGLE-FILE LIGHTBOX MAGNIFICATION MODAL ==================== */}
        {lightboxItem && (
          <div
            className="absolute inset-0 z-30 flex flex-col overflow-hidden"
            style={{ background: "var(--ck-surface-container)" }}
          >
            {/* Lightbox Sub-Bar with Prev/Next Stepping + Quick Actions */}
            <div
              className="px-4 py-2 flex items-center justify-between gap-3 shrink-0"
              style={{
                background: "var(--ck-surface)",
                borderBottom: "1px solid var(--ck-outline-variant)",
              }}
            >
              <div className="flex items-center gap-2 min-w-0">
                <button
                  type="button"
                  onClick={() => toggleComparisonKeep(currentGroup.id, lightboxItem.id)}
                  className="cursor-pointer shrink-0"
                  style={{
                    color: keptIds.has(lightboxItem.id)
                      ? "var(--ck-success)"
                      : "var(--ck-danger)",
                  }}
                >
                  {keptIds.has(lightboxItem.id) ? (
                    <CheckSquare size={16} />
                  ) : (
                    <Square size={16} />
                  )}
                </button>
                <span
                  className="text-[13px] font-semibold truncate"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  {lightboxItem.name}
                </span>
                <span
                  className="font-mono-ck text-[12px] shrink-0"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  {formatBytes(lightboxItem.sizeBytes)} · {formatTimestamp(lightboxItem.modifiedAt)}
                </span>
              </div>

              <div className="flex items-center gap-1.5 shrink-0">
                {visibleItems.length > 1 && (
                  <div
                    className="inline-flex items-center gap-0.5 px-1 py-0.5 rounded-[7px]"
                    style={{
                      background: "var(--ck-surface-container)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    <button
                      type="button"
                      onClick={() => stepFocusedComparisonItem(-1)}
                      className="w-6 h-5 flex items-center justify-center rounded cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                      style={{ color: "var(--ck-on-surface-variant)" }}
                    >
                      <ChevronLeft size={13} />
                    </button>
                    <span
                      className="font-mono-ck text-[11px] px-1"
                      style={{ color: "var(--ck-on-surface-variant)" }}
                    >
                      {Math.max(1, visibleItems.findIndex((i) => i.id === lightboxItem.id) + 1)} /{" "}
                      {visibleItems.length}
                    </span>
                    <button
                      type="button"
                      onClick={() => stepFocusedComparisonItem(1)}
                      className="w-6 h-5 flex items-center justify-center rounded cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                      style={{ color: "var(--ck-on-surface-variant)" }}
                    >
                      <ChevronRight size={13} />
                    </button>
                  </div>
                )}

                <button
                  type="button"
                  onClick={() => void revealActiveInExplorer(lightboxItem.path)}
                  title={t("action.reveal_finder", lang)}
                  className="w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                  style={{ color: "var(--ck-on-surface-variant)" }}
                >
                  <FolderOpen size={13.5} />
                </button>
                <button
                  type="button"
                  onClick={() => void openActiveInDefaultApp(lightboxItem.path)}
                  title={t("action.open_default", lang)}
                  className="w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                  style={{ color: "var(--ck-on-surface-variant)" }}
                >
                  <ExternalLink size={13.5} />
                </button>
                <button
                  type="button"
                  onClick={() => setComparisonLightboxItem(null)}
                  title={`${t("common.close", lang)} (Esc)`}
                  className="ck-pressable inline-flex items-center gap-1 px-2.5 py-1 rounded-[7px] text-[12px] font-medium cursor-pointer"
                  style={{
                    background: "var(--ck-surface-container)",
                    color: "var(--ck-on-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <Minimize2 size={12} />
                  <span>Esc</span>
                </button>
              </div>
            </div>

            <div className="flex-1 min-h-0 overflow-hidden pb-16">
              <PeekSortErrorBoundary resetKey={lightboxItem.id} compact>
                <PreviewStageRouter
                  item={lightboxItem}
                  payload={previewCache[lightboxItem.path]}
                  loading={!previewCache[lightboxItem.path]}
                  inLightbox
                />
              </PeekSortErrorBoundary>
            </div>
          </div>
        )}

        {/* ==================== 4. BOTTOM CENTERED FLOATING LIQUID GLASS ACTION DOCK ==================== */}
        <div className="absolute bottom-4 left-1/2 -translate-x-1/2 z-40 pointer-events-auto">
          <div className="ck-floating-glass rounded-full px-2.5 py-1.5 flex items-center gap-2">
            <button
              type="button"
              disabled={trashItems.length === 0 || isPerformingBatchDiskAction}
              onClick={() => void commitComparisonGroupSplit(currentGroup.id)}
              className="ck-pressable inline-flex items-center gap-2 px-3.5 py-1.5 rounded-full text-[13px] font-semibold cursor-pointer disabled:cursor-default"
              style={{
                background:
                  trashItems.length === 0
                    ? "var(--ck-surface-container-high)"
                    : "var(--ck-danger)",
                color:
                  trashItems.length === 0
                    ? "var(--ck-on-surface-muted)"
                    : "var(--ck-on-danger)",
              }}
            >
              {isPerformingBatchDiskAction ? (
                <Loader2 size={13} className="animate-spin" />
              ) : trashItems.length > 0 ? (
                <Trash2 size={13} />
              ) : (
                <Check size={13} />
              )}
              <span className="tabular-nums whitespace-nowrap">
                {trashItems.length === 0
                  ? t("compare.all_kept", lang)
                  : tf("compare.clean_btn", [trashItems.length, formatBytes(trashBytes)], lang)}
              </span>
              {trashItems.length > 0 && (
                <PhysicalKeycap label="↵" variant="dark" size="xs" />
              )}
            </button>

            {undoCount > 0 && (
              <>
                <div
                  className="w-[1px] h-4"
                  style={{ background: "var(--ck-outline-variant)" }}
                />
                <button
                  type="button"
                  onClick={() => void undoLast()}
                  className="ck-pressable inline-flex items-center gap-1.5 px-2 py-1 rounded-full text-[12px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                  style={{ color: "var(--ck-on-surface-variant)" }}
                >
                  <PhysicalKeycap label={undoKey} variant="surface" size="xs" />
                  <span className="tabular-nums whitespace-nowrap">
                    {t("action.undo", lang)} ({undoCount})
                  </span>
                </button>
              </>
            )}
          </div>
        </div>
      </div>

      {/* ==================== 5. RIGHT-CLICK CONTEXT MENU ON PANE ==================== */}
      {paneMenu && (
        <div
          className="fixed z-[60] min-w-[204px] rounded-[10px] p-1 flex flex-col gap-0.5"
          style={{
            left: Math.max(8, Math.min(paneMenu.x, window.innerWidth - 224)),
            top: Math.max(8, Math.min(paneMenu.y, window.innerHeight - 230)),
            background: "var(--ck-surface-container)",
            border: "1px solid var(--ck-outline)",
            boxShadow: "0 14px 36px rgba(0,0,0,0.22)",
          }}
          onMouseDown={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            onClick={() => {
              toggleComparisonKeep(currentGroup.id, paneMenu.item.id);
              setPaneMenu(null);
            }}
            className="w-full text-left px-2.5 py-1.5 rounded-[7px] text-[12px] flex items-center gap-2 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
            style={{ color: "var(--ck-on-surface)" }}
          >
            {keptIds.has(paneMenu.item.id) ? <Square size={13} /> : <CheckSquare size={13} />}
            <span>
              {keptIds.has(paneMenu.item.id)
                ? t("action.trash", lang)
                : t("action.keep", lang)}
            </span>
          </button>

          <button
            type="button"
            onClick={() => {
              void revealActiveInExplorer(paneMenu.item.path);
              setPaneMenu(null);
            }}
            className="w-full text-left px-2.5 py-1.5 rounded-[7px] text-[12px] flex items-center gap-2 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
            style={{ color: "var(--ck-on-surface)" }}
          >
            <FolderOpen size={13} />
            <span>{t("action.reveal_finder", lang)}</span>
          </button>

          <button
            type="button"
            onClick={() => {
              void openActiveInDefaultApp(paneMenu.item.path);
              setPaneMenu(null);
            }}
            className="w-full text-left px-2.5 py-1.5 rounded-[7px] text-[12px] flex items-center gap-2 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
            style={{ color: "var(--ck-on-surface)" }}
          >
            <ExternalLink size={13} />
            <span>{t("action.open_default", lang)}</span>
          </button>

          <button
            type="button"
            onClick={() => {
              setComparisonLightboxItem(paneMenu.item.id);
              setPaneMenu(null);
            }}
            className="w-full text-left px-2.5 py-1.5 rounded-[7px] text-[12px] flex items-center gap-2 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
            style={{ color: "var(--ck-on-surface)" }}
          >
            <Maximize2 size={13} />
            <span>{t("compare.expand_lightbox", lang)}</span>
          </button>

          <button
            type="button"
            onClick={() => {
              toggleComparisonItemVisibility(paneMenu.item.id);
              setPaneMenu(null);
            }}
            className="w-full text-left px-2.5 py-1.5 rounded-[7px] text-[12px] flex items-center gap-2 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
            style={{ color: "var(--ck-on-surface)" }}
          >
            <EyeOff size={13} />
            <span>{t("compare.hide_pane", lang)}</span>
          </button>

          <div
            className="h-[1px] my-0.5 mx-1.5"
            style={{ background: "var(--ck-outline-variant)" }}
          />

          <button
            type="button"
            onClick={() => {
              void trashSingleComparisonItem(paneMenu.item.id);
              setPaneMenu(null);
            }}
            className="w-full text-left px-2.5 py-1.5 rounded-[7px] text-[12px] flex items-center gap-2 cursor-pointer hover:bg-[var(--ck-danger-container)]"
            style={{ color: "var(--ck-danger)" }}
          >
            <Trash2 size={13} />
            <span>{t("compare.trash_single", lang)}</span>
          </button>
        </div>
      )}
    </div>
  );
};

interface ComparisonFilePaneProps {
  item: FileItem;
  groupKind: ComparisonGroupKind;
  payload?: PreviewPayload;
  isKept: boolean;
  isRecommended: boolean;
  isFocused: boolean;
  isLargest: boolean;
  isNewest: boolean;
  globalImageZoom: boolean;
  globalDocTextMode: boolean;
  syncPdfPage: boolean;
  sharedPdfPageIndex: number;
  lang: Parameters<typeof t>[1];
  onFocus: () => void;
  onToggleKeep: () => void;
  onExpandLightbox: () => void;
  onReveal: () => void;
  onContextMenu: (e: React.MouseEvent) => void;
}

const ComparisonFilePane: React.FC<ComparisonFilePaneProps> = ({
  item,
  groupKind,
  payload,
  isKept,
  isRecommended,
  isFocused,
  isLargest,
  isNewest,
  globalImageZoom,
  globalDocTextMode,
  syncPdfPage,
  sharedPdfPageIndex,
  lang,
  onFocus,
  onToggleKeep,
  onExpandLightbox,
  onReveal,
  onContextMenu,
}) => {
  const [localImageZoomOverride, setLocalImageZoomOverride] = useState<boolean | null>(null);
  const [localDocTextOverride, setLocalDocTextOverride] = useState<boolean | null>(null);
  const [localPdfPageIndex, setLocalPdfPageIndex] = useState<number>(0);
  const [localSourceMode, setLocalSourceMode] = useState<boolean>(false);

  // Reset per-pane state when item switches
  useEffect(() => {
    setLocalPdfPageIndex(0);
    setLocalSourceMode(false);
  }, [item.id]);

  // Reset local overrides whenever global synced toggle changes (1:1 macOS)
  useEffect(() => {
    setLocalImageZoomOverride(null);
  }, [globalImageZoom]);

  useEffect(() => {
    setLocalDocTextOverride(null);
  }, [globalDocTextMode]);

  const effectiveImageZoom = localImageZoomOverride ?? globalImageZoom;
  const effectiveDocTextMode = localDocTextOverride ?? globalDocTextMode;
  const extraMeta = formatPaneExtraMeta(payload, lang);

  const pdfPageCount =
    payload?.type === "document" && payload.isPdf && payload.pageCount && payload.pageCount > 0
      ? payload.pageCount
      : null;
  const effectivePdfPageIndex = syncPdfPage ? sharedPdfPageIndex : localPdfPageIndex;
  const clampedPdfPage1Based =
    pdfPageCount !== null
      ? Math.min(pdfPageCount, Math.max(1, effectivePdfPageIndex + 1))
      : Math.max(1, effectivePdfPageIndex + 1);

  const isNonPdfTextDoc =
    (payload?.type === "document" && !payload.isPdf && Boolean(payload.snippet)) ||
    (payload?.type === "richText" && Boolean(payload.plainTextSnippet));

  const isSourceToggleable =
    payload?.type === "markdown" ||
    payload?.type === "html" ||
    payload?.type === "plainText";

  const sourceLines =
    payload?.type === "markdown"
      ? payload.sourceLines
      : payload?.type === "html"
        ? payload.sourceLines
        : payload?.type === "plainText"
          ? payload.lines
          : null;

  const docSnippet =
    payload?.type === "document"
      ? payload.snippet
      : payload?.type === "richText"
        ? payload.plainTextSnippet
        : null;

  return (
    <div
      onMouseDown={onFocus}
      onContextMenu={onContextMenu}
      className="w-full h-full flex flex-col overflow-hidden relative"
      style={{ background: "var(--ck-surface-container)" }}
    >
      {/* Top Focus / Unkept Hairline */}
      {isFocused ? (
        <div
          className="h-[2px] w-full shrink-0"
          style={{ background: "var(--ck-accent)" }}
        />
      ) : !isKept ? (
        <div
          className="h-[1.5px] w-full shrink-0"
          style={{
            background: "color-mix(in srgb, var(--ck-danger) 35%, transparent)",
          }}
        />
      ) : (
        <div className="h-[1.5px] w-full shrink-0" />
      )}

      {/* 3-Row Calm Pane Header (Checkbox is explicit — never whole-card click-to-toggle!) */}
      <div
        className="px-3.5 py-2.5 flex flex-col gap-1 shrink-0"
        style={{
          background: "var(--ck-surface-container)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        {/* Row 1: Checkbox + Filename + Recommended Pill + Per-Pane Toggle + Reveal + Expand */}
        <div className="flex items-center gap-1.5 min-w-0">
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              onFocus();
              onToggleKeep();
            }}
            title={isKept ? t("action.keep", lang) : t("action.trash", lang)}
            className="shrink-0 cursor-pointer transition-transform active:scale-95"
            style={{
              color: isKept ? "var(--ck-success)" : "var(--ck-danger)",
            }}
          >
            {isKept ? <CheckSquare size={15.5} /> : <Square size={15.5} />}
          </button>

          <button
            type="button"
            onClick={onFocus}
            title={item.name}
            className="flex-1 min-w-0 text-left text-[13px] font-semibold truncate cursor-pointer"
            style={{
              color: isKept ? "var(--ck-on-surface)" : "var(--ck-on-surface-muted)",
            }}
          >
            {item.name}
          </button>

          {isRecommended && (
            <span
              title={t(recommendationHintKey(groupKind), lang)}
              className="font-mono-ck text-[10px] font-semibold px-1.5 py-0.5 rounded-full shrink-0"
              style={{
                background: "var(--ck-success-container)",
                color: "var(--ck-on-success-container)",
              }}
            >
              {t("compare.recommended", lang)}
            </span>
          )}

          {!syncPdfPage && pdfPageCount !== null && pdfPageCount > 1 && (
            <div
              className="inline-flex items-center gap-0.5 px-1 py-0.5 rounded-[5px] shrink-0"
              style={{
                background: "var(--ck-surface)",
                border: "1px solid var(--ck-outline-variant)",
              }}
              onClick={(e) => e.stopPropagation()}
            >
              <button
                type="button"
                onClick={() => setLocalPdfPageIndex((p) => Math.max(0, p - 1))}
                className="w-4 h-4 flex items-center justify-center cursor-pointer"
                style={{ color: "var(--ck-on-surface-variant)" }}
              >
                <ChevronLeft size={10} />
              </button>
              <span
                className="font-mono-ck text-[10px] px-0.5"
                style={{ color: "var(--ck-on-surface)" }}
              >
                {clampedPdfPage1Based}/{pdfPageCount}
              </span>
              <button
                type="button"
                onClick={() => setLocalPdfPageIndex((p) => Math.min(pdfPageCount - 1, p + 1))}
                className="w-4 h-4 flex items-center justify-center cursor-pointer"
                style={{ color: "var(--ck-on-surface-variant)" }}
              >
                <ChevronRight size={10} />
              </button>
            </div>
          )}

          {isNonPdfTextDoc && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                setLocalDocTextOverride(!effectiveDocTextMode);
              }}
              className="font-mono-ck text-[10px] px-1.5 py-0.5 rounded-[5px] shrink-0 cursor-pointer"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-surface-variant)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {effectiveDocTextMode
                ? t("compare.doc_visual_mode", lang)
                : t("compare.doc_text_mode", lang)}
            </button>
          )}

          {isSourceToggleable && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                setLocalSourceMode((v) => !v);
              }}
              className="font-mono-ck text-[10px] px-1.5 py-0.5 rounded-[5px] shrink-0 cursor-pointer"
              style={{
                background: localSourceMode
                  ? "var(--ck-accent-container)"
                  : "var(--ck-surface)",
                color: localSourceMode
                  ? "var(--ck-on-accent-container)"
                  : "var(--ck-on-surface-variant)",
                border: localSourceMode
                  ? "1px solid var(--ck-accent-border)"
                  : "1px solid var(--ck-outline-variant)",
              }}
            >
              {localSourceMode
                ? t("preview.reading_mode", lang)
                : t("preview.source", lang)}
            </button>
          )}

          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              onReveal();
            }}
            title={t("action.reveal_finder", lang)}
            className="w-6 h-6 rounded-[6px] flex items-center justify-center shrink-0 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            <FolderOpen size={12} />
          </button>

          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              onExpandLightbox();
            }}
            title={t("compare.expand_lightbox", lang)}
            className="w-6 h-6 rounded-[6px] flex items-center justify-center shrink-0 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            <Maximize2 size={11.5} />
          </button>
        </div>

        {/* Row 2: Relative Directory Breadcrumb */}
        <div
          className="pl-[21px] flex items-center gap-1 min-w-0"
          title={item.parentPath}
        >
          <Folder
            size={10.5}
            className="shrink-0"
            style={{ color: "var(--ck-on-surface-muted)" }}
          />
          <span
            className="text-[11px] truncate"
            style={{ color: "var(--ck-on-surface-variant)" }}
          >
            {item.relativeBreadcrumb || item.parentPath}
          </span>
        </div>

        {/* Row 3: Smart Diff-Only Highlighted Metadata (Size · Timestamp · Format Badge) */}
        <div className="pl-[21px] flex items-center gap-1.5 min-w-0 font-mono-ck text-[11px]">
          <span
            className={isLargest ? "px-1.5 py-0.5 rounded-[4px] font-semibold" : "font-medium"}
            style={{
              background: isLargest ? "var(--ck-accent-container)" : "transparent",
              color: isLargest
                ? "var(--ck-on-accent-container)"
                : "var(--ck-on-surface-variant)",
            }}
          >
            {formatBytes(item.sizeBytes)}
          </span>

          <span style={{ color: "var(--ck-outline)" }}>·</span>

          <span
            className="shrink-0"
            style={{
              color: isNewest ? "var(--ck-success)" : "var(--ck-on-surface-muted)",
              fontWeight: isNewest ? 600 : 400,
            }}
          >
            {formatTimestamp(item.modifiedAt)}
          </span>

          {extraMeta && (
            <>
              <span style={{ color: "var(--ck-outline)" }}>·</span>
              <span
                className="truncate"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                {extraMeta}
              </span>
            </>
          )}
        </div>
      </div>

      {/* Embedded Multi-Format Preview Body */}
      <div
        className="flex-1 min-h-0 overflow-hidden pb-16 transition-opacity"
        style={{ opacity: isKept ? 1 : 0.66 }}
      >
        {payload?.type === "image" ? (
          <div
            onClick={() => setLocalImageZoomOverride(!effectiveImageZoom)}
            title={
              effectiveImageZoom
                ? t("preview.fit", lang)
                : t("preview.actual_size", lang)
            }
            className={`w-full h-full ${
              effectiveImageZoom
                ? "overflow-auto p-3 cursor-zoom-out"
                : "flex items-center justify-center p-3 overflow-hidden cursor-zoom-in"
            }`}
            style={{ background: "var(--ck-surface-container)" }}
          >
            <img
              src={
                payload.embeddedPreviewDataUrl ||
                payload.shellThumbnailDataUrl ||
                toAssetUrl(payload.path)
              }
              alt={item.name}
              draggable={false}
              className={
                effectiveImageZoom
                  ? "max-w-none block rounded-[4px]"
                  : "max-w-full max-h-full object-contain rounded-[4px]"
              }
            />
          </div>
        ) : effectiveDocTextMode && docSnippet ? (
          <div
            className="w-full h-full overflow-y-auto p-4 text-[13px] leading-relaxed whitespace-pre-wrap select-text"
            style={{
              background: "var(--ck-surface-container)",
              color: "var(--ck-on-surface)",
            }}
          >
            {docSnippet}
          </div>
        ) : localSourceMode && sourceLines ? (
          <div
            className="w-full h-full overflow-auto p-3 font-mono-ck text-[12px] leading-relaxed select-text"
            style={{
              background: "var(--ck-surface-container)",
              color: "var(--ck-on-surface)",
            }}
          >
            {sourceLines.slice(0, MAX_COMPARISON_SOURCE_LINES).map((line, i) => (
              <div key={i} className="flex gap-3 whitespace-pre">
                <span
                  className="w-8 text-right shrink-0 select-none opacity-45"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  {i + 1}
                </span>
                <span>{line}</span>
              </div>
            ))}
            {sourceLines.length > MAX_COMPARISON_SOURCE_LINES && (
              <div
                className="mt-2 pt-2 text-[11px] font-mono-ck"
                style={{
                  color: "var(--ck-on-surface-muted)",
                  borderTop: "1px solid var(--ck-outline-variant)",
                }}
              >
                … {(sourceLines.length - MAX_COMPARISON_SOURCE_LINES).toLocaleString()} more lines
              </div>
            )}
          </div>
        ) : (
          <PeekSortErrorBoundary resetKey={item.id} compact>
            <PreviewStageRouter
              item={item}
              payload={payload}
              loading={!payload}
              compact={true}
              controlledPage={
                payload?.type === "document" && payload.isPdf
                  ? clampedPdfPage1Based
                  : undefined
              }
            />
          </PeekSortErrorBoundary>
        )}
      </div>
    </div>
  );
};
