import React, { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useShallow } from "zustand/react/shallow";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  ArrowDownUp,
  Camera,
  Check,
  CheckCircle2,
  ChevronRight,
  ChevronsUpDown,
  Cloud,
  CloudOff,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  Filter,
  Folder,
  FolderInput,
  FolderOpen,
  FolderPlus,
  Globe,
  HardDrive,
  HelpCircle,
  Image as ImageIcon,
  Layers,
  LayoutGrid,
  Lightbulb,
  Link2,
  Loader2,
  Lock,
  PanelLeft,
  PanelRight,
  Pencil,
  RefreshCw,
  RotateCcw,
  Search,
  Settings,
  SlidersHorizontal,
  StopCircle,
  Tag,
  Trash2,
  X,
} from "lucide-react";
import {
  buildSliceTabs,
  getActiveComparisonGroups,
  getAvailableExtensionFacets,
  getVisibleQueueItems,
  useWorkbenchStore,
} from "../store/workbenchStore";
import {
  COLOR_TAG_PRESETS,
  type AppLanguage,
  type ComparisonGroup,
  type ComparisonGroupKind,
  type FileItem,
  type SortOrder,
} from "../types/peeksort";
import {
  FileFormatIconBadge,
  PhysicalKeycap,
  type KeycapVariant,
} from "../components/DesignPrimitives";
import { LiquidSpaceTank } from "../components/LiquidSpaceTank";
import { FileScanStage } from "../components/FileScanStage";
import { PeekSortErrorBoundary } from "../components/ErrorBoundary";
import {
  BrandAppMenu,
  handleWindowDragMouseDown,
  TitleBarScanPill,
} from "../components/WindowTitleBar";
import { SimilarComparisonStageView } from "./SimilarComparisonStageView";
import { PreviewStageRouter } from "./previews/PreviewStageRouter";
import { getDisplayKey } from "../keyboard/router";
import { isTauriRuntime, toAssetUrl } from "../services/tauriBridge";
import {
  dormantDays,
  formatBytes,
  formatDormantDescription,
  formatDuration,
  t,
  tf,
} from "../i18n";

const MIN_CENTER_SAFE_WIDTH = 460;
const DEFAULT_LEFT_WIDTH = 276;
const DEFAULT_RIGHT_WIDTH = 340;

function computeAnchoredPopoverStyle(
  anchor: HTMLElement | null,
  popoverW: number,
  align: "left" | "right",
  gap = 6
): React.CSSProperties {
  const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
  const vh = typeof window !== "undefined" ? window.innerHeight : 720;
  if (!anchor) {
    return { left: 16, top: 64, maxHeight: Math.min(vh * 0.72, vh - 80) };
  }
  const rect = anchor.getBoundingClientRect();
  const rawLeft = align === "right" ? rect.right - popoverW : rect.left;
  const left = Math.max(12, Math.min(rawLeft, vw - popoverW - 12));
  const top = Math.max(12, Math.min(rect.bottom + gap, vh - 120));
  const maxHeight = Math.max(160, Math.min(vh * 0.72, vh - top - 16));
  return { left, top, maxHeight };
}

const SORT_OPTIONS: Array<{ value: SortOrder; labelKey: string }> = [
  { value: "sizeDesc", labelKey: "sort.size_desc" },
  { value: "folderSizeDesc", labelKey: "sort.folder_size_desc" },
  { value: "dormantDesc", labelKey: "sort.dormant_desc" },
  { value: "nameAsc", labelKey: "sort.name_asc" },
  { value: "folderAsc", labelKey: "sort.folder_asc" },
  { value: "sizeAsc", labelKey: "sort.size_asc" },
  { value: "dateDesc", labelKey: "sort.date_desc" },
  { value: "dateAsc", labelKey: "sort.date_asc" },
];

const MiniToggleSwitch: React.FC<{
  checked: boolean;
  onChange: (next: boolean) => void;
}> = ({ checked, onChange }) => (
  <button
    type="button"
    role="switch"
    aria-checked={checked}
    onClick={() => onChange(!checked)}
    className="relative w-[28px] h-[16px] rounded-full shrink-0 cursor-pointer transition-colors"
    style={{
      background: checked ? "var(--ck-accent)" : "var(--ck-outline)",
    }}
  >
    <span
      className="absolute top-[2px] left-[2px] w-[12px] h-[12px] rounded-full bg-white shadow-sm transition-transform"
      style={{
        transform: checked ? "translateX(12px)" : "translateX(0)",
      }}
    />
  </button>
);

interface ContextMenuState {
  x: number;
  y: number;
  kind: "file" | "group";
  item?: FileItem;
  group?: ComparisonGroup;
}

const DockKeyButton: React.FC<{
  keyLabel: string;
  label: string;
  variant: KeycapVariant;
  hoverBg: string;
  textColor?: string;
  isPressed?: boolean;
  hideLabel?: boolean;
  compact?: boolean;
  title?: string;
  onClick: () => void;
}> = ({
  keyLabel,
  label,
  variant,
  hoverBg,
  textColor = "var(--ck-on-surface)",
  isPressed = false,
  hideLabel = false,
  compact = false,
  title,
  onClick,
}) => {
  const [hovered, setHovered] = useState(false);
  return (
    <button
      type="button"
      onClick={onClick}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      title={title ?? label}
      aria-label={label}
      className={`ck-pressable inline-flex items-center rounded-full text-[12px] font-medium cursor-pointer transition-colors ${
        hideLabel ? "px-1 py-1" : compact ? "gap-1 px-1.5 py-1" : "gap-1.5 px-2 py-1"
      }`}
      style={{
        background: hovered ? hoverBg : "transparent",
        color: textColor,
      }}
    >
      <PhysicalKeycap label={keyLabel} variant={variant} size="sm" isPressed={isPressed} />
      {!hideLabel && <span className="whitespace-nowrap">{label}</span>}
    </button>
  );
};

/** Isolated scan progress components so 15fps scan ticks never re-render MainWorkbenchView. */
const LiveScopeScanningSubtitle: React.FC<{ lang: AppLanguage }> = ({ lang }) => {
  const scanProgress = useWorkbenchStore((s) => s.scanProgress);
  if (scanProgress && scanProgress.scannedItems > 0) {
    return (
      <>
        {tf("common.items_count", [scanProgress.scannedItems], lang)} ·{" "}
        {formatBytes(scanProgress.scannedBytes)}
      </>
    );
  }
  return <>{t("preview.loading", lang)}</>;
};

const LiveFileScanStage: React.FC<{
  sourceTitle: string;
  isFullDiskMode: boolean;
  isOverlay?: boolean;
  language: AppLanguage;
  onCancel: () => void;
}> = ({ sourceTitle, isFullDiskMode, isOverlay = false, language, onCancel }) => {
  const scanProgress = useWorkbenchStore((s) => s.scanProgress);
  return (
    <FileScanStage
      sourceTitle={sourceTitle}
      progress={scanProgress}
      isFullDiskMode={isFullDiskMode}
      isOverlay={isOverlay}
      language={language}
      onCancel={onCancel}
    />
  );
};

/** Virtualized comparison groups directory so 1,000+ duplicate groups scroll at 60fps. */
const ComparisonGroupsVirtualList: React.FC<{
  groups: ComparisonGroup[];
  pendingById: Map<string, FileItem>;
  activeComparisonGroupId: string | null;
  activeItemId: string | null;
  hiddenItemIds: string[];
  focusedItemId: string | null;
  lang: AppLanguage;
  onSelectGroup: (groupId: string) => void;
  onGroupContextMenu: (e: React.MouseEvent, group: ComparisonGroup) => void;
  onToggleVisibility: (groupId: string, itemId: string, isActiveGroup: boolean) => void;
  onFocusMember: (groupId: string, itemId: string, isActiveGroup: boolean) => void;
}> = ({
  groups,
  pendingById,
  activeComparisonGroupId,
  activeItemId,
  hiddenItemIds,
  focusedItemId,
  lang,
  onSelectGroup,
  onGroupContextMenu,
  onToggleVisibility,
  onFocusMember,
}) => {
  const scrollParentRef = useRef<HTMLDivElement | null>(null);
  const hiddenSet = useMemo(() => new Set(hiddenItemIds), [hiddenItemIds]);

  const groupVirtualizer = useVirtualizer({
    count: groups.length,
    getScrollElement: () => scrollParentRef.current,
    estimateSize: (index) => {
      const g = groups[index];
      const count = g ? g.itemIds.length : 2;
      return 44 + count * 24;
    },
    overscan: 6,
  });

  useEffect(() => {
    if (!activeComparisonGroupId) return;
    const idx = groups.findIndex((g) => g.id === activeComparisonGroupId);
    if (idx >= 0) {
      groupVirtualizer.scrollToIndex(idx, { align: "auto" });
    }
  }, [activeComparisonGroupId, groupVirtualizer]); // eslint-disable-line react-hooks/exhaustive-deps

  return (
    <div ref={scrollParentRef} className="flex-1 min-h-0 overflow-y-auto pb-20">
      <div
        style={{
          height: `${groupVirtualizer.getTotalSize()}px`,
          width: "100%",
          position: "relative",
        }}
      >
        {groupVirtualizer.getVirtualItems().map((vRow) => {
          const group = groups[vRow.index];
          if (!group) return null;
          const isActiveGroup = group.id === activeComparisonGroupId;
          const members: FileItem[] = [];
          for (let i = 0; i < group.itemIds.length; i++) {
            const m = pendingById.get(group.itemIds[i]);
            if (m) members.push(m);
          }
          const badgeColors =
            group.kind === "exactDuplicate"
              ? {
                  bg: "var(--ck-danger-container)",
                  fg: "var(--ck-on-danger-container)",
                  label: t("queue.dup_badge", lang),
                }
              : group.kind === "versionSeries"
                ? {
                    bg: "var(--ck-accent-container)",
                    fg: "var(--ck-on-accent-container)",
                    label: t("queue.ver_badge", lang),
                  }
                : {
                    bg: "var(--ck-success-container)",
                    fg: "var(--ck-on-success-container)",
                    label: t("queue.sim_badge", lang),
                  };

          return (
            <div
              key={group.id}
              data-index={vRow.index}
              ref={groupVirtualizer.measureElement}
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                width: "100%",
                transform: `translateY(${vRow.start}px)`,
              }}
            >
              <div
                onClick={() => onSelectGroup(group.id)}
                onContextMenu={(e) => onGroupContextMenu(e, group)}
                className="relative pl-3.5 pr-4 py-2.5 cursor-pointer transition-colors"
                style={{
                  background: isActiveGroup
                    ? "color-mix(in srgb, var(--ck-accent-container) 45%, transparent)"
                    : "transparent",
                  borderBottom: "1px solid var(--ck-outline-variant)",
                }}
              >
                {isActiveGroup && (
                  <span
                    className="absolute left-0 inset-y-0 w-[2.5px]"
                    style={{ background: "var(--ck-accent)" }}
                  />
                )}

                <div className="flex items-center justify-between gap-2 mb-1">
                  <span
                    className="text-[13px] truncate"
                    style={{
                      fontWeight: isActiveGroup ? 600 : 500,
                      color: isActiveGroup
                        ? "var(--ck-on-accent-container)"
                        : "var(--ck-on-surface)",
                    }}
                  >
                    {group.title}
                  </span>
                  <span
                    className="font-mono-ck text-[10px] font-semibold px-1.5 py-[1px] rounded-full shrink-0 tabular-nums"
                    style={{ background: badgeColors.bg, color: badgeColors.fg }}
                  >
                    {badgeColors.label} · {members.length}
                  </span>
                </div>

                <div className="flex flex-col gap-0.5">
                  {members.map((member) => {
                    const isHidden = isActiveGroup && hiddenSet.has(member.id);
                    const isFocused =
                      isActiveGroup && (focusedItemId ?? activeItemId) === member.id;
                    return (
                      <div
                        key={member.id}
                        className="flex items-center gap-1.5 py-0.5"
                        style={{ opacity: isHidden ? 0.6 : 1 }}
                      >
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            onToggleVisibility(group.id, member.id, isActiveGroup);
                          }}
                          title={t("compare.hide_pane", lang)}
                          className="w-[18px] h-[18px] flex items-center justify-center cursor-pointer shrink-0"
                          style={{
                            color: isHidden
                              ? "var(--ck-on-surface-muted)"
                              : isActiveGroup
                                ? "var(--ck-accent)"
                                : "var(--ck-on-surface-variant)",
                          }}
                        >
                          {isHidden ? <EyeOff size={12} /> : <Eye size={12} />}
                        </button>
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            onFocusMember(group.id, member.id, isActiveGroup);
                          }}
                          className="flex-1 flex items-center justify-between gap-2 min-w-0 text-left cursor-pointer"
                        >
                          <span
                            className="text-[12px] truncate"
                            style={{
                              fontWeight: isFocused && !isHidden ? 500 : 400,
                              color: isHidden
                                ? "var(--ck-on-surface-muted)"
                                : "var(--ck-on-surface-variant)",
                            }}
                          >
                            {group.kind === "exactDuplicate"
                              ? member.relativeBreadcrumb || member.parentName
                              : member.name}
                          </span>
                          <span
                            className="font-mono-ck text-[10px] tabular-nums shrink-0"
                            style={{ color: "var(--ck-on-surface-muted)" }}
                          >
                            {formatBytes(member.sizeBytes)}
                          </span>
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
};

/** 1:1 macOS ImageOnlyThumbRow (148px height visual photo stream when on Images slice) */
const ImageOnlyThumbRow: React.FC<{
  item: FileItem;
  isSelected: boolean;
  isMultiSelected: boolean;
  onClick: (e: React.MouseEvent) => void;
  onContextMenu: (e: React.MouseEvent) => void;
}> = React.memo(({ item, isSelected, isMultiSelected, onClick, onContextMenu }) => {
  const [failed, setFailed] = useState(false);
  const [hovered, setHovered] = useState(false);
  const src = useMemo(() => toAssetUrl(item.path), [item.path]);
  const highlighted = isSelected || isMultiSelected;

  useEffect(() => {
    setFailed(false);
  }, [item.path]);

  return (
    <button
      type="button"
      onClick={onClick}
      onContextMenu={onContextMenu}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      className="relative w-full h-[148px] rounded-[12px] overflow-hidden cursor-pointer text-left block"
      style={{
        background: "var(--ck-surface-container-high)",
        border: highlighted
          ? "2px solid var(--ck-accent)"
          : hovered
            ? "1px solid var(--ck-outline)"
            : "1px solid var(--ck-outline-variant)",
        boxShadow: highlighted
          ? "0 0 0 3px color-mix(in srgb, var(--ck-accent) 16%, transparent), 0 6px 16px rgba(0, 0, 0, 0.10)"
          : hovered
            ? "0 4px 12px rgba(0, 0, 0, 0.08)"
            : "0 1px 3px rgba(0, 0, 0, 0.04)",
        transition:
          "border-color 140ms cubic-bezier(0.22, 1, 0.36, 1), box-shadow 140ms cubic-bezier(0.22, 1, 0.36, 1)",
      }}
    >
      {!failed && src ? (
        <img
          src={src}
          alt={item.name}
          loading="lazy"
          decoding="async"
          onError={() => setFailed(true)}
          className="w-full h-full object-cover pointer-events-none select-none"
        />
      ) : (
        <div
          className="w-full h-full flex items-center justify-center"
          style={{ color: "var(--ck-on-surface-muted)" }}
        >
          <ImageIcon size={24} />
        </div>
      )}

      {/* Subtle inner hairline so pure-white GIFs/screenshots keep clean edge definition */}
      <span
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 rounded-[10px]"
        style={{ boxShadow: "inset 0 0 0 1px rgba(24, 24, 27, 0.06)" }}
      />

      {isMultiSelected && (
        <span
          className="absolute top-2 left-2 w-[20px] h-[20px] rounded-full flex items-center justify-center bg-white shadow"
          style={{ color: "var(--ck-accent)" }}
        >
          <CheckCircle2 size={18} />
        </span>
      )}

      <div
        className="absolute inset-x-0 bottom-0 px-2.5 pt-5 pb-1.5 flex items-center justify-between gap-2 font-mono-ck text-[11px] text-white pointer-events-none"
        style={{
          background:
            "linear-gradient(180deg, transparent 0%, rgba(0, 0, 0, 0.24) 52%, rgba(0, 0, 0, 0.68) 100%)",
        }}
      >
        <span className="truncate font-medium">{item.name}</span>
        <span className="shrink-0 tabular-nums opacity-95">{formatBytes(item.sizeBytes)}</span>
      </div>
    </button>
  );
});

export const MainWorkbenchView: React.FC<{ isDark: boolean }> = ({ isDark }) => {
  const {
    environment,
    settings,
    items,
    groups,
    history,
    totalScannedBytes,
    lastScanDurationMs,
    unreadableRoots,
    isScanning,
    isAnalyzingComparisons,
    scanSourceTitle,
    activePool,
    isSimilarClusterEnabled,
    similarKindFilter,
    activeItemId,
    selectedIds,
    searchQuery,
    extensionFilters,
    screenshotOnlyFilter,
    tagFilter,
    isSearchFocused,
    searchFocusSeq,
    searchBlurSeq,
    previewLoadingPath,
    stageFlyState,
    activeDockPressKey,
    isPerformingBatchDiskAction,
    activeComparisonGroupId,
    comparisonKeepIds,
    comparisonState,
    freedBytes,
    tankSurgeSeq,
    lastFreedDeltaBytes,
    isScopePopoverOpen,
    isTypeFilterPopoverOpen,
    isRenamingInline,
    updateSettings,
    setActivePool,
    toggleSimilarCluster,
    setSimilarKindFilter,
    selectItem,
    selectAllVisible,
    clearMultiSelection,
    setSearchQuery,
    toggleExtensionFilter,
    clearExtensionFilters,
    clearAllRightFilters,
    toggleScreenshotOnly,
    setTagFilter,
    setSearchFocused,
    trashSelectedOrCurrent,
    setArchivePopoverOpen,
    repeatLastArchive,
    undoLast,
    restoreTrashedItem,
    setEmptyTrashSheetOpen,
    setRenamingInline,
    renameActiveItem,
    evictActiveCloudFile,
    toggleActiveFileTag,
    copySelectedPaths,
    openActiveInDefaultApp,
    revealActiveInExplorer,
    revealPathInExplorer,
    triggerScan,
    triggerFullDiskScan,
    cancelScan,
    pickCustomFolders,
    addScanRootsFromDrop,
    excludeParentFolder,
    setSettingsOpen,
    setHelpOverlayOpen,
    setScopePopoverOpen,
    setTypeFilterPopoverOpen,
    setActiveComparisonGroup,
    setFocusedComparisonItem,
    toggleComparisonItemVisibility,
    keepAllInComparisonGroup,
    restoreRecommendedKeep,
    commitComparisonGroupSplit,
    trashAllExactDuplicatesKeepRecommended,
    refreshEnvironment,
    registerLocalOverlay,
    closeLocalOverlaysToken,
  } = useWorkbenchStore(
    useShallow((s) => ({
      environment: s.environment,
      settings: s.settings,
      items: s.items,
      groups: s.groups,
      history: s.history,
      totalScannedBytes: s.totalScannedBytes,
      lastScanDurationMs: s.lastScanDurationMs,
      unreadableRoots: s.unreadableRoots,
      isScanning: s.isScanning,
      isAnalyzingComparisons: s.isAnalyzingComparisons,
      scanSourceTitle: s.scanSourceTitle,
      activePool: s.activePool,
      isSimilarClusterEnabled: s.isSimilarClusterEnabled,
      similarKindFilter: s.similarKindFilter,
      activeItemId: s.activeItemId,
      selectedIds: s.selectedIds,
      searchQuery: s.searchQuery,
      extensionFilters: s.extensionFilters,
      screenshotOnlyFilter: s.screenshotOnlyFilter,
      tagFilter: s.tagFilter,
      isSearchFocused: s.isSearchFocused,
      searchFocusSeq: s.searchFocusSeq,
      searchBlurSeq: s.searchBlurSeq,
      previewLoadingPath: s.previewLoadingPath,
      stageFlyState: s.stageFlyState,
      activeDockPressKey: s.activeDockPressKey,
      isPerformingBatchDiskAction: s.isPerformingBatchDiskAction,
      activeComparisonGroupId: s.activeComparisonGroupId,
      comparisonKeepIds: s.comparisonKeepIds,
      comparisonState: s.comparisonState,
      freedBytes: s.freedBytes,
      tankSurgeSeq: s.tankSurgeSeq,
      lastFreedDeltaBytes: s.lastFreedDeltaBytes,
      isScopePopoverOpen: s.isScopePopoverOpen,
      isTypeFilterPopoverOpen: s.isTypeFilterPopoverOpen,
      isRenamingInline: s.isRenamingInline,
      updateSettings: s.updateSettings,
      setActivePool: s.setActivePool,
      toggleSimilarCluster: s.toggleSimilarCluster,
      setSimilarKindFilter: s.setSimilarKindFilter,
      selectItem: s.selectItem,
      selectAllVisible: s.selectAllVisible,
      clearMultiSelection: s.clearMultiSelection,
      setSearchQuery: s.setSearchQuery,
      toggleExtensionFilter: s.toggleExtensionFilter,
      clearExtensionFilters: s.clearExtensionFilters,
      clearAllRightFilters: s.clearAllRightFilters,
      toggleScreenshotOnly: s.toggleScreenshotOnly,
      setTagFilter: s.setTagFilter,
      setSearchFocused: s.setSearchFocused,
      trashSelectedOrCurrent: s.trashSelectedOrCurrent,
      setArchivePopoverOpen: s.setArchivePopoverOpen,
      repeatLastArchive: s.repeatLastArchive,
      undoLast: s.undoLast,
      restoreTrashedItem: s.restoreTrashedItem,
      setEmptyTrashSheetOpen: s.setEmptyTrashSheetOpen,
      setRenamingInline: s.setRenamingInline,
      renameActiveItem: s.renameActiveItem,
      evictActiveCloudFile: s.evictActiveCloudFile,
      toggleActiveFileTag: s.toggleActiveFileTag,
      copySelectedPaths: s.copySelectedPaths,
      openActiveInDefaultApp: s.openActiveInDefaultApp,
      revealActiveInExplorer: s.revealActiveInExplorer,
      revealPathInExplorer: s.revealPathInExplorer,
      triggerScan: s.triggerScan,
      triggerFullDiskScan: s.triggerFullDiskScan,
      cancelScan: s.cancelScan,
      pickCustomFolders: s.pickCustomFolders,
      addScanRootsFromDrop: s.addScanRootsFromDrop,
      excludeParentFolder: s.excludeParentFolder,
      setSettingsOpen: s.setSettingsOpen,
      setHelpOverlayOpen: s.setHelpOverlayOpen,
      setScopePopoverOpen: s.setScopePopoverOpen,
      setTypeFilterPopoverOpen: s.setTypeFilterPopoverOpen,
      setActiveComparisonGroup: s.setActiveComparisonGroup,
      setFocusedComparisonItem: s.setFocusedComparisonItem,
      toggleComparisonItemVisibility: s.toggleComparisonItemVisibility,
      keepAllInComparisonGroup: s.keepAllInComparisonGroup,
      restoreRecommendedKeep: s.restoreRecommendedKeep,
      commitComparisonGroupSplit: s.commitComparisonGroupSplit,
      trashAllExactDuplicatesKeepRecommended: s.trashAllExactDuplicatesKeepRecommended,
      refreshEnvironment: s.refreshEnvironment,
      registerLocalOverlay: s.registerLocalOverlay,
      closeLocalOverlaysToken: s.closeLocalOverlaysToken,
    }))
  );

  const lang = settings.languageCode;
  const tagLabel = (tagId: string) => t(`tag.${tagId.toLowerCase()}`, lang);
  const queueInput = useMemo(
    () => ({
      items,
      groups,
      activePool,
      similarKindFilter,
      settings,
      searchQuery,
      extensionFilters,
      screenshotOnlyFilter,
      tagFilter,
    }),
    [
      items,
      groups,
      activePool,
      similarKindFilter,
      settings,
      searchQuery,
      extensionFilters,
      screenshotOnlyFilter,
      tagFilter,
    ]
  );

  const sliceTabs = useMemo(() => buildSliceTabs(items, settings), [items, settings]);
  const visibleItems = useMemo(() => getVisibleQueueItems(queueInput), [queueInput]);
  const extensionFacets = useMemo(() => getAvailableExtensionFacets(queueInput), [queueInput]);
  const activeComparisonGroups = useMemo(
    () => getActiveComparisonGroups(queueInput),
    [queueInput]
  );

  const pendingById = useMemo(() => {
    const map = new Map<string, FileItem>();
    for (let i = 0; i < items.length; i++) {
      if (items[i].status === "pending") map.set(items[i].id, items[i]);
    }
    return map;
  }, [items]);

  const selectedIdSet = useMemo(() => new Set(selectedIds), [selectedIds]);

  const allLiveComparisonGroups = useMemo(
    () =>
      getActiveComparisonGroups({
        items,
        groups,
        activePool: { kind: "comparison", filter: "all" },
        similarKindFilter: "all",
      }),
    [items, groups]
  );

  const exactDuplicateGroups = useMemo(
    () => allLiveComparisonGroups.filter((g) => g.kind === "exactDuplicate"),
    [allLiveComparisonGroups]
  );
  const versionSeriesGroups = useMemo(
    () => allLiveComparisonGroups.filter((g) => g.kind === "versionSeries"),
    [allLiveComparisonGroups]
  );
  const similarImageGroups = useMemo(
    () => allLiveComparisonGroups.filter((g) => g.kind === "similarImage"),
    [allLiveComparisonGroups]
  );

  const activeItem: FileItem | null = useMemo(
    () => visibleItems.find((i) => i.id === activeItemId) ?? visibleItems[0] ?? null,
    [visibleItems, activeItemId]
  );

  const trashedItems = useMemo(() => items.filter((i) => i.status === "trashed"), [items]);
  const undoCount = useMemo(() => history.filter((h) => !h.isReverted).length, [history]);
  const screenshotPendingCount = useMemo(
    () => items.filter((i) => i.status === "pending" && i.isScreenshot).length,
    [items]
  );
  const hasTaggedItems = useMemo(() => items.some((i) => i.tags.length > 0), [items]);

  const activeSliceTab = useMemo(() => {
    if (activePool.kind !== "slice") return null;
    return sliceTabs.find((tb) => tb.index === activePool.sliceIndex) ?? sliceTabs[0] ?? null;
  }, [activePool, sliceTabs]);

  const isComparisonView = isSimilarClusterEnabled || activePool.kind === "comparison";
  const isTrashView = activePool.kind === "trash";
  const isImageOnlyListMode =
    !isComparisonView && !isTrashView && activeSliceTab?.fileType === "images";

  const hasActiveRightFilters = Boolean(
    searchQuery.trim() || extensionFilters.length > 0 || screenshotOnlyFilter || tagFilter
  );

  const multiSelectedItems = useMemo(() => {
    if (selectedIds.length <= 1) return [];
    return visibleItems.filter((i) => selectedIdSet.has(i.id));
  }, [visibleItems, selectedIds.length, selectedIdSet]);
  const isBatchMode = multiSelectedItems.length > 1 && !isComparisonView && !isTrashView;
  const multiSelectedBytes = useMemo(
    () => multiSelectedItems.reduce((s, i) => s + i.sizeBytes, 0),
    [multiSelectedItems]
  );

  const folderPendingBytes = useMemo(() => {
    if (settings.sortOrder !== "folderSizeDesc") return null;
    const map = new Map<string, number>();
    for (const it of visibleItems) {
      map.set(it.parentPath, (map.get(it.parentPath) ?? 0) + it.sizeBytes);
    }
    return map;
  }, [visibleItems, settings.sortOrder]);

  // Local smooth drag-resize widths (commits updateSettings ONLY on mouseup!)
  const containerRef = useRef<HTMLDivElement | null>(null);
  const scopeAnchorRef = useRef<HTMLButtonElement | null>(null);
  const unreadableAnchorRef = useRef<HTMLButtonElement | null>(null);
  const typeFilterAnchorRef = useRef<HTMLButtonElement | null>(null);
  const [dragLeftWidth, setDragLeftWidth] = useState<number | null>(null);
  const [dragRightWidth, setDragRightWidth] = useState<number | null>(null);
  const [isDraggingLeft, setIsDraggingLeft] = useState(false);
  const [isDraggingRight, setIsDraggingRight] = useState(false);
  const [windowWidth, setWindowWidth] = useState<number>(() =>
    typeof window !== "undefined" ? window.innerWidth : 1280
  );

  useEffect(() => {
    const onResize = () => setWindowWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  const rawLeftWidth = settings.isLeftSidebarCollapsed
    ? 0
    : (dragLeftWidth ?? settings.leftSidebarWidth);
  const rawRightWidth = settings.isRightListCollapsed
    ? 0
    : (dragRightWidth ?? settings.rightListWidth);

  const { effectiveLeftWidth, effectiveRightWidth } = useMemo(() => {
    const maxCombined = Math.max(0, windowWidth - MIN_CENTER_SAFE_WIDTH);
    let left = rawLeftWidth;
    let right = rawRightWidth;
    if (left + right > maxCombined) {
      let overflow = left + right - maxCombined;
      if (right > 0) {
        const rightCanGive = Math.max(0, right - 260);
        const take = Math.min(overflow, rightCanGive);
        right -= take;
        overflow -= take;
      }
      if (overflow > 0 && left > 0) {
        const leftCanGive = Math.max(0, left - 220);
        const take = Math.min(overflow, leftCanGive);
        left -= take;
        overflow -= take;
      }
      if (overflow > 0 && left + right > 0) {
        const ratio = maxCombined / (left + right);
        left = Math.floor(left * ratio);
        right = Math.floor(right * ratio);
      }
    }
    return { effectiveLeftWidth: left, effectiveRightWidth: right };
  }, [windowWidth, rawLeftWidth, rawRightWidth]);

  const activeResizeCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => {
    return () => {
      activeResizeCleanupRef.current?.();
      activeResizeCleanupRef.current = null;
    };
  }, []);

  const startResizeLeft = (e: React.MouseEvent) => {
    e.preventDefault();
    activeResizeCleanupRef.current?.();
    const startX = e.clientX;
    const startW = settings.leftSidebarWidth;
    const totalW = containerRef.current?.clientWidth ?? window.innerWidth;
    const rightW = settings.isRightListCollapsed ? 0 : settings.rightListWidth;
    const maxW = Math.max(220, Math.min(360, totalW - MIN_CENTER_SAFE_WIDTH - rightW));
    let latest = startW;
    setIsDraggingLeft(true);

    const onMove = (ev: MouseEvent) => {
      latest = Math.round(Math.max(220, Math.min(maxW, startW + (ev.clientX - startX))));
      setDragLeftWidth(latest);
    };
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      window.removeEventListener("blur", cleanup);
      if (activeResizeCleanupRef.current === cleanup) {
        activeResizeCleanupRef.current = null;
      }
      setIsDraggingLeft(false);
      setDragLeftWidth(null);
      if (latest !== settings.leftSidebarWidth) {
        void updateSettings({ leftSidebarWidth: latest });
      }
    };
    activeResizeCleanupRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
    window.addEventListener("blur", cleanup);
  };

  const startResizeRight = (e: React.MouseEvent) => {
    e.preventDefault();
    activeResizeCleanupRef.current?.();
    const startX = e.clientX;
    const startW = settings.rightListWidth;
    const totalW = containerRef.current?.clientWidth ?? window.innerWidth;
    const leftW = settings.isLeftSidebarCollapsed ? 0 : settings.leftSidebarWidth;
    const maxW = Math.max(260, Math.min(460, totalW - MIN_CENTER_SAFE_WIDTH - leftW));
    let latest = startW;
    setIsDraggingRight(true);

    const onMove = (ev: MouseEvent) => {
      latest = Math.round(Math.max(260, Math.min(maxW, startW - (ev.clientX - startX))));
      setDragRightWidth(latest);
    };
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      window.removeEventListener("blur", cleanup);
      if (activeResizeCleanupRef.current === cleanup) {
        activeResizeCleanupRef.current = null;
      }
      setIsDraggingRight(false);
      setDragRightWidth(null);
      if (latest !== settings.rightListWidth) {
        void updateSettings({ rightListWidth: latest });
      }
    };
    activeResizeCleanupRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
    window.addEventListener("blur", cleanup);
  };

  // Virtualized Right Queue (adapts row height for Image-Only Thumbnail Stream vs Compact Rows)
  const queueParentRef = useRef<HTMLDivElement | null>(null);
  const visibleItemsRef = useRef<FileItem[]>(visibleItems);
  visibleItemsRef.current = visibleItems;
  const rowVirtualizer = useVirtualizer({
    count: visibleItems.length,
    getScrollElement: () => queueParentRef.current,
    estimateSize: () => (isImageOnlyListMode ? 158 : 64),
    overscan: 8,
  });

  useEffect(() => {
    rowVirtualizer.measure();
  }, [isImageOnlyListMode, rowVirtualizer]);

  useEffect(() => {
    if (!activeItemId || isComparisonView) return;
    const idx = visibleItemsRef.current.findIndex((i) => i.id === activeItemId);
    if (idx >= 0) {
      rowVirtualizer.scrollToIndex(idx, { align: "auto" });
    }
  }, [activeItemId, activePool, settings.sortOrder, isComparisonView, rowVirtualizer]);

  // Search focus & blur triggers (/, Esc)
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    if (searchFocusSeq > 0) {
      searchInputRef.current?.focus();
    }
  }, [searchFocusSeq]);
  useEffect(() => {
    if (searchBlurSeq > 0) {
      searchInputRef.current?.blur();
    }
  }, [searchBlurSeq]);

  // Inline rename input state (auto-select base filename without extension, 1:1 macOS Finder)
  const [renameDraft, setRenameDraft] = useState("");
  const renameInputRef = useRef<HTMLInputElement | null>(null);
  const [isUnreadablePopoverOpen, setIsUnreadablePopoverOpen] = useState(false);
  const [isSortMenuOpen, setIsSortMenuOpen] = useState(false);
  const [isTagFilterOpen, setIsTagFilterOpen] = useState(false);

  // Measure center stage width for responsive floating dock compaction (<600px compact, <500px keycap-only)
  const centerStageRef = useRef<HTMLElement | null>(null);
  const [centerWidth, setCenterWidth] = useState(800);
  useEffect(() => {
    const el = centerStageRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      const w = entries[0]?.contentRect.width;
      if (typeof w === "number" && w > 0) setCenterWidth(Math.round(w));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const isDockCompact = centerWidth < 600;
  const isDockUltraCompact = centerWidth < 500;

  const activeItemNameRef = useRef(activeItem?.name ?? "");
  activeItemNameRef.current = activeItem?.name ?? "";

  useEffect(() => {
    if (isRenamingInline && activeItem?.id) {
      const initialName = activeItemNameRef.current;
      setRenameDraft(initialName);
      const timer = window.setTimeout(() => {
        const input = renameInputRef.current;
        if (!input) return;
        input.focus();
        const dotIdx = initialName.lastIndexOf(".");
        if (dotIdx > 0) {
          input.setSelectionRange(0, dotIdx);
        } else {
          input.select();
        }
      }, 20);
      return () => window.clearTimeout(timer);
    }
  }, [isRenamingInline, activeItem?.id]);

  // Type filter search text
  const [typeFilterSearch, setTypeFilterSearch] = useState("");
  useEffect(() => {
    if (!isTypeFilterPopoverOpen) setTypeFilterSearch("");
  }, [isTypeFilterPopoverOpen]);

  // Context menu state (Escape handled via shared closeLocalOverlaysToken)
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);
  useEffect(() => {
    if (!contextMenu) return;
    const close = () => setContextMenu(null);
    window.addEventListener("mousedown", close);
    return () => {
      window.removeEventListener("mousedown", close);
    };
  }, [contextMenu]);

  // Drag-and-drop folder onto window (Tauri native + HTML5 fallback with depth counter)
  const [isDropTargeted, setIsDropTargeted] = useState(false);
  const dragDepthRef = useRef(0);

  // Register local overlays with central Escape dispatcher
  const hasLocalOverlayOpen =
    isUnreadablePopoverOpen ||
    isSortMenuOpen ||
    isTagFilterOpen ||
    Boolean(contextMenu) ||
    isDropTargeted;

  useEffect(() => {
    if (!hasLocalOverlayOpen) return;
    return registerLocalOverlay();
  }, [hasLocalOverlayOpen, registerLocalOverlay]);

  const lastCloseOverlaysTokenRef = useRef(closeLocalOverlaysToken);
  useEffect(() => {
    if (closeLocalOverlaysToken === lastCloseOverlaysTokenRef.current) return;
    lastCloseOverlaysTokenRef.current = closeLocalOverlaysToken;
    setIsUnreadablePopoverOpen(false);
    setIsSortMenuOpen(false);
    setIsTagFilterOpen(false);
    setContextMenu(null);
    setIsDropTargeted(false);
    dragDepthRef.current = 0;
  }, [closeLocalOverlaysToken]);

  useEffect(() => {
    const resetDrag = () => {
      dragDepthRef.current = 0;
      setIsDropTargeted(false);
    };
    window.addEventListener("dragend", resetDrag);
    window.addEventListener("blur", resetDrag);
    return () => {
      window.removeEventListener("dragend", resetDrag);
      window.removeEventListener("blur", resetDrag);
    };
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void getCurrentWindow()
      .onDragDropEvent((event) => {
        if (disposed) return;
        if (event.payload.type === "enter" || event.payload.type === "over") {
          setIsDropTargeted(true);
        } else if (event.payload.type === "leave") {
          dragDepthRef.current = 0;
          setIsDropTargeted(false);
        } else if (event.payload.type === "drop") {
          dragDepthRef.current = 0;
          setIsDropTargeted(false);
          if (event.payload.paths && event.payload.paths.length > 0) {
            void addScanRootsFromDrop(event.payload.paths);
          }
        }
      })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {});

    return () => {
      disposed = true;
      if (unlisten) unlisten();
    };
  }, [addScanRootsFromDrop]);

  const handleHtmlDragEnter = (e: React.DragEvent) => {
    e.preventDefault();
    dragDepthRef.current += 1;
    if (!isDropTargeted) setIsDropTargeted(true);
  };
  const handleHtmlDragOver = (e: React.DragEvent) => {
    e.preventDefault();
    if (!isDropTargeted) setIsDropTargeted(true);
  };
  const handleHtmlDragLeave = (e: React.DragEvent) => {
    e.preventDefault();
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current <= 0) {
      dragDepthRef.current = 0;
      setIsDropTargeted(false);
    }
  };
  const handleHtmlDrop = (e: React.DragEvent) => {
    e.preventDefault();
    dragDepthRef.current = 0;
    setIsDropTargeted(false);
    const files = Array.from(e.dataTransfer.files) as Array<File & { path?: string }>;
    const paths = files.map((f) => f.path).filter((p): p is string => Boolean(p));
    if (paths.length > 0) {
      void addScanRootsFromDrop(paths);
    }
  };

  const dKey = getDisplayKey(settings.keyBindings, "trashCurrent");
  const mKey = getDisplayKey(settings.keyBindings, "openArchivePicker");
  const zKey = getDisplayKey(settings.keyBindings, "undoAtomic");

  // Subscribe ONLY to the active file's preview payload so background N+1..N+4 prefetches
  // never re-render MainWorkbenchView!
  const activeItemPath = activeItem?.path ?? null;
  const activePayload = useWorkbenchStore((s) =>
    activeItemPath ? s.previewCache[activeItemPath] : undefined
  );
  const lastArchivePath = settings.recentArchivePaths[0] ?? settings.pinnedArchivePaths[0] ?? null;
  const lastArchiveName = lastArchivePath
    ? lastArchivePath.split(/[\\/]/).filter(Boolean).pop() ?? lastArchivePath
    : null;

  // Format metadata summary for center header (1:1 macOS headerFormatMeta across all 22 payload types)
  const headerFormatMeta = useMemo((): { text: string; isWarning: boolean } | null => {
    if (!activeItem) return null;
    const ext = activeItem.extension.toUpperCase();
    if (!activePayload) return ext ? { text: ext, isWarning: false } : null;

    switch (activePayload.type) {
      case "document": {
        const parts: string[] = [];
        if (ext) parts.push(ext);
        if (activePayload.pageCount && activePayload.pageCount > 0) {
          parts.push(tf("preview.pages_count", [activePayload.pageCount], lang));
        }
        return parts.length > 0 ? { text: parts.join(" · "), isWarning: false } : null;
      }
      case "image": {
        const parts: string[] = [];
        if (ext) parts.push(ext);
        if (activePayload.pixelWidth && activePayload.pixelHeight) {
          parts.push(`${activePayload.pixelWidth}×${activePayload.pixelHeight}`);
        }
        if (activePayload.isAnimated) {
          parts.push(t("preview.animated", lang));
        } else if (activePayload.exif?.cameraModel) {
          parts.push(activePayload.exif.cameraModel);
        } else if (activePayload.colorModel) {
          parts.push(activePayload.colorModel);
        }
        return parts.length > 0 ? { text: parts.join(" · "), isWarning: false } : null;
      }
      case "svg": {
        const parts = [t("preview.svg_vector", lang)];
        if (activePayload.sourceLines.length > 0) {
          parts.push(
            tf("preview.lines_chars", [activePayload.sourceLines.length, activePayload.sourceLines.join("\n").length], lang)
          );
        }
        return { text: parts.join(" · "), isWarning: false };
      }
      case "richText":
        return { text: ext || "RTF", isWarning: false };
      case "video": {
        const parts: string[] = [];
        if (ext) parts.push(ext);
        if (activePayload.width && activePayload.height) {
          parts.push(`${activePayload.width}×${activePayload.height}`);
        }
        if (activePayload.durationSeconds > 0) {
          parts.push(formatDuration(activePayload.durationSeconds));
        }
        return parts.length > 0 ? { text: parts.join(" · "), isWarning: false } : null;
      }
      case "audio": {
        const parts: string[] = [];
        if (ext) parts.push(ext);
        if (activePayload.durationSeconds > 0) {
          parts.push(formatDuration(activePayload.durationSeconds));
        }
        if (activePayload.leadingSilenceSeconds >= 2.0) {
          parts.push(
            tf("preview.leading_silence", [activePayload.leadingSilenceSeconds.toFixed(1)], lang)
          );
        }
        return parts.length > 0
          ? { text: parts.join(" · "), isWarning: activePayload.leadingSilenceSeconds >= 2.0 }
          : null;
      }
      case "spreadsheet": {
        const parts: string[] = [];
        if (ext) parts.push(ext);
        if (activePayload.sheets.length > 0) {
          const first = activePayload.sheets[0];
          parts.push(
            tf("preview.rows_cols", [first.totalEstimatedRows || first.rows.length, first.headers.length], lang)
          );
        }
        return parts.length > 0 ? { text: parts.join(" · "), isWarning: false } : null;
      }
      case "archive": {
        if (activePayload.isEncrypted) {
          return {
            text: ext ? `${ext} · ${t("preview.encrypted", lang)}` : t("preview.encrypted", lang),
            isWarning: true,
          };
        }
        const fileCount = activePayload.entries.filter((e) => !e.isDirectory).length;
        const parts: string[] = [];
        if (ext) parts.push(ext);
        if (fileCount > 0) parts.push(tf("common.items_count", [fileCount], lang));
        if (activePayload.totalUncompressedBytes > 0) {
          parts.push(formatBytes(activePayload.totalUncompressedBytes));
        }
        return parts.length > 0 ? { text: parts.join(" · "), isWarning: false } : null;
      }
      case "design": {
        const parts: string[] = [activePayload.format || ext].filter(Boolean);
        if (activePayload.pixelWidth && activePayload.pixelHeight) {
          parts.push(`${activePayload.pixelWidth}×${activePayload.pixelHeight}`);
        }
        return parts.length > 0 ? { text: parts.join(" · "), isWarning: false } : null;
      }
      case "html": {
        const parts = [ext || t("preview.html_document", lang)];
        if (activePayload.encodingName) parts.push(activePayload.encodingName);
        if (activePayload.title && activePayload.title !== activeItem.name) {
          parts.push(activePayload.title.slice(0, 24));
        }
        return { text: parts.join(" · "), isWarning: false };
      }
      case "markdown": {
        const parts = [ext || "MD"];
        if (activePayload.encodingName) parts.push(activePayload.encodingName);
        if (activePayload.sourceLines.length > 0) {
          parts.push(
            tf("preview.lines_chars", [activePayload.sourceLines.length, activePayload.sourceLines.join("\n").length], lang)
          );
        }
        return { text: parts.join(" · "), isWarning: false };
      }
      case "plainText": {
        const parts: string[] = [];
        if (ext) parts.push(ext);
        if (activePayload.encodingName) parts.push(activePayload.encodingName);
        parts.push(
          tf("preview.lines_chars", [activePayload.lines.length, activePayload.characterCount], lang)
        );
        return { text: parts.join(" · "), isWarning: false };
      }
      case "structuredData":
        return {
          text: `${activePayload.result.formatLabel} · ${tf("preview.nodes_count", [activePayload.result.totalNodeCount], lang)}`,
          isWarning: false,
        };
      case "subtitle":
        return {
          text: `${ext || "SUB"} · ${tf("preview.cues_count", [activePayload.cues.length], lang)}`,
          isWarning: false,
        };
      case "epub": {
        const parts = [t("preview.epub_badge", lang)];
        if (activePayload.book.author) parts.push(activePayload.book.author.slice(0, 16));
        if (activePayload.book.chapters.length > 0) {
          parts.push(tf("preview.chapters_count", [activePayload.book.chapters.length], lang));
        }
        return { text: parts.join(" · "), isWarning: false };
      }
      case "xmind": {
        const parts = [ext || "XMIND"];
        if (activePayload.mindMap.totalNodes > 0) {
          parts.push(tf("preview.nodes_count", [activePayload.mindMap.totalNodes], lang));
        }
        return { text: parts.join(" · "), isWarning: false };
      }
      case "email": {
        const parts = [ext || "EML"];
        if (activePayload.message.attachments.length > 0) {
          parts.push(tf("common.items_count", [activePayload.message.attachments.length], lang));
        }
        return { text: parts.join(" · "), isWarning: false };
      }
      case "font": {
        const parts = [activePayload.format || ext, activePayload.familyName].filter(Boolean);
        return parts.length > 0 ? { text: parts.join(" · "), isWarning: false } : null;
      }
      case "model3D": {
        const parts = [tf("preview.model_3d", [activePayload.format || ext || "3D"], lang)];
        if (activePayload.vertexCount && activePayload.faceCount) {
          parts.push(
            tf("preview.vertices_faces", [activePayload.vertexCount, activePayload.faceCount], lang)
          );
        }
        return { text: parts.join(" · "), isWarning: false };
      }
      case "infoCard":
        return { text: activePayload.card.badge || ext || "INFO", isWarning: false };
      case "cloudPlaceholder":
        return {
          text: activePayload.cloudProvider || t("folder.cloud_drives", lang),
          isWarning: false,
        };
      case "metadataFallback":
      default:
        return ext ? { text: ext, isWarning: false } : null;
    }
  }, [activeItem, activePayload, lang]);

  // Split filename into base (18px semibold) + muted .ext (15px regular) — 1:1 macOS headerFileTitle
  const renderFileTitle = (item: FileItem) => {
    const ext = item.extension;
    if (ext && item.name.length > ext.length + 1 && item.name.toLowerCase().endsWith(`.${ext.toLowerCase()}`)) {
      const base = item.name.slice(0, -(ext.length + 1));
      const suffix = item.name.slice(-(ext.length + 1));
      if (base) {
        return (
          <span className="text-[18px] font-semibold tracking-[-0.02em] truncate" title={item.name}>
            <span style={{ color: "var(--ck-on-surface)" }}>{base}</span>
            <span
              className="text-[15px] font-normal"
              style={{ color: "color-mix(in srgb, var(--ck-on-surface-muted) 85%, transparent)" }}
            >
              {suffix}
            </span>
          </span>
        );
      }
    }
    return (
      <span
        className="text-[18px] font-semibold tracking-[-0.02em] truncate"
        style={{ color: "var(--ck-on-surface)" }}
        title={item.name}
      >
        {item.name}
      </span>
    );
  };

  // Scope identity card subtitle (idle text; live scanning counter is isolated in LiveScopeScanningSubtitle)
  const scopeCardIdleSubtitle = useMemo(() => {
    const dur = `${(lastScanDurationMs / 1000).toFixed(2)}s`;
    if (settings.scanMode === "fullDisk") {
      const parts = [t("folder.home", lang)];
      if (settings.fullScanIncludeIm && (environment?.imApps.length ?? 0) > 0) {
        parts.push(t("folder.im_attachments", lang));
      }
      if (settings.fullScanIncludeExternalVolumes && (environment?.externalVolumes.length ?? 0) > 0) {
        parts.push(tf("folder.external_count", [environment!.externalVolumes.length], lang));
      }
      return `${parts.join(" · ")} · ${dur}`;
    }
    if (settings.scanMode === "allPresets") {
      return `${tf("common.folders_count", [environment?.presets.length ?? 0], lang)} · ${dur}`;
    }
    if (settings.scanMode === "customFolder") {
      return `${t("scope.custom_folder", lang)} · ${dur}`;
    }
    return `${t("scope.preset_folders", lang)} · ${dur}`;
  }, [lastScanDurationMs, settings, environment, lang]);

  // Right Queue header title & index
  const activeItemIndex = activeItem ? visibleItems.findIndex((i) => i.id === activeItem.id) : -1;
  const queueHeaderTitle = isComparisonView
    ? t("queue.duplicates_similar", lang)
    : isTrashView
      ? t("action.trash", lang)
      : activeSliceTab
        ? t(activeSliceTab.labelKey, lang)
        : t("slice.all", lang);

  const activeGroupIdx = activeComparisonGroups.findIndex((g) => g.id === activeComparisonGroupId);

  // Stage fly CSS class
  const stageFlyClass =
    stageFlyState === "flyingToArchive"
      ? "ck-stage-fly-archive"
      : stageFlyState === "poppingIn"
        ? "ck-stage-pop-in"
        : "ck-stage-fly";

  // Extension strip facets (selected first, max 14 shown + overflow button)
  const displayFacets = useMemo(() => {
    const selSet = new Set(extensionFilters);
    const selected = extensionFacets.filter((f) => selSet.has(f.ext));
    const unselected = extensionFacets.filter((f) => !selSet.has(f.ext));
    return [...selected, ...unselected].slice(0, 14);
  }, [extensionFacets, extensionFilters]);

  const filteredPopoverFacets = useMemo(() => {
    const q = typeFilterSearch.trim().toLowerCase().replace(/^\./, "");
    if (!q) return extensionFacets;
    return extensionFacets.filter((f) => f.ext.includes(q));
  }, [extensionFacets, typeFilterSearch]);

  const openFileContextMenu = (e: React.MouseEvent, item: FileItem) => {
    e.preventDefault();
    e.stopPropagation();
    const x = Math.max(8, Math.min(e.clientX, window.innerWidth - 248));
    const y = Math.max(8, Math.min(e.clientY, window.innerHeight - 400));
    setContextMenu({ x, y, kind: "file", item });
  };

  const openGroupContextMenu = (e: React.MouseEvent, group: ComparisonGroup) => {
    e.preventDefault();
    e.stopPropagation();
    const x = Math.min(e.clientX, window.innerWidth - 260);
    const y = Math.min(e.clientY, window.innerHeight - 160);
    setContextMenu({ x: Math.max(8, x), y: Math.max(8, y), kind: "group", group });
  };

  const isFullLikeScope = settings.scanMode === "fullDisk" || settings.scanMode === "allPresets";
  const exactTotalWasted = useMemo(
    () => exactDuplicateGroups.reduce((s, g) => s + g.reclaimableBytes, 0),
    [exactDuplicateGroups]
  );

  return (
    <div
      ref={containerRef}
      onDragEnter={handleHtmlDragEnter}
      onDragOver={handleHtmlDragOver}
      onDragLeave={handleHtmlDragLeave}
      onDrop={handleHtmlDrop}
      className="flex-1 flex min-h-0 overflow-hidden relative"
    >
      {/* ==================== 1. LEFT NAVIGATION SIDEBAR ==================== */}
      {!settings.isLeftSidebarCollapsed && (
        <>
          <aside
            className="shrink-0 h-full flex flex-col justify-between px-4 pt-2 pb-3.5 overflow-hidden relative"
            style={{
              width: effectiveLeftWidth,
              background: "var(--ck-surface)",
              borderRight: "1px solid var(--ck-outline-variant)",
            }}
          >
            <div className="flex flex-col gap-3.5 min-h-0 flex-1 overflow-hidden">
              {/* Integrated Full-Bleed Sidebar Top Row (1:1 macOS leftSidebar header: Brand + Free pill + ? / Settings / Collapse) */}
              <div
                data-tauri-drag-region
                onMouseDown={handleWindowDragMouseDown}
                className="h-[32px] flex items-center justify-between gap-1.5 shrink-0 select-none"
              >
                <BrandAppMenu isDark={isDark} />

                <div className="flex items-center gap-0.5 shrink-0">
                  <button
                    type="button"
                    onClick={() => setHelpOverlayOpen(true)}
                    title={`${t("win.shortcut_cheatsheet_title", lang)} (?)`}
                    aria-label={t("win.shortcut_cheatsheet_title", lang)}
                    className="ck-pressable ck-titlebar-icon-btn w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer"
                  >
                    <HelpCircle size={14.5} strokeWidth={1.6} />
                  </button>
                  <button
                    type="button"
                    onClick={() => setSettingsOpen(true)}
                    title={t("titlebar.settings", lang)}
                    aria-label={t("titlebar.settings", lang)}
                    className="ck-pressable ck-titlebar-icon-btn w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer"
                  >
                    <Settings size={14.5} strokeWidth={1.6} />
                  </button>
                  <button
                    type="button"
                    onClick={() => void updateSettings({ isLeftSidebarCollapsed: true })}
                    title={t("titlebar.toggle_sidebar", lang)}
                    aria-label={t("titlebar.toggle_sidebar", lang)}
                    className="ck-pressable ck-titlebar-icon-btn w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer"
                  >
                    <PanelLeft size={14.5} strokeWidth={1.6} />
                  </button>
                </div>
              </div>

              {/* Unified Scan Scope Identity Card (1:1 macOS Option A: full-width scope top + attached rescan footer + optional warning footer, zero card-in-card) */}
              <div className="relative shrink-0">
                <div
                  className="w-full rounded-[12px] overflow-hidden"
                  style={{
                    background: "var(--ck-surface-container)",
                    border: isScopePopoverOpen
                      ? "1.25px solid var(--ck-accent)"
                      : "1px solid var(--ck-outline-variant)",
                    boxShadow: isScopePopoverOpen
                      ? "0 2px 10px color-mix(in srgb, var(--ck-accent) 16%, transparent)"
                      : "0 1px 3px rgba(0,0,0,0.03)",
                    transition:
                      "border-color 140ms cubic-bezier(0.22, 1, 0.36, 1), box-shadow 140ms cubic-bezier(0.22, 1, 0.36, 1)",
                  }}
                >
                  <button
                    ref={scopeAnchorRef}
                    type="button"
                    onClick={() => {
                      if (!isScopePopoverOpen) void refreshEnvironment();
                      setScopePopoverOpen(!isScopePopoverOpen);
                    }}
                    title={`${scanSourceTitle} (Ctrl+O)`}
                    className="w-full min-w-0 px-2.5 py-[9px] flex items-center gap-2.5 text-left cursor-pointer hover:bg-[var(--ck-hover-fill)] transition-colors"
                  >
                    <div
                      className="w-[30px] h-[30px] rounded-[8px] flex items-center justify-center shrink-0"
                      style={{
                        background: isFullLikeScope
                          ? "var(--ck-accent-container)"
                          : "var(--ck-surface)",
                        border: isFullLikeScope
                          ? "1px solid var(--ck-accent-border)"
                          : "1px solid var(--ck-outline-variant)",
                        color: isFullLikeScope ? "var(--ck-accent)" : "var(--ck-on-surface)",
                      }}
                    >
                      {isScanning ? (
                        <Loader2 size={14} strokeWidth={1.6} className="animate-spin" />
                      ) : settings.scanMode === "fullDisk" ? (
                        <HardDrive size={14} strokeWidth={1.6} />
                      ) : settings.scanMode === "allPresets" ? (
                        <LayoutGrid size={14} strokeWidth={1.6} />
                      ) : (
                        <FolderOpen size={14} strokeWidth={1.6} />
                      )}
                    </div>

                    <div className="min-w-0 flex-1">
                      <div
                        className="text-[13px] font-semibold truncate leading-[18px]"
                        style={{ color: "var(--ck-on-surface)" }}
                      >
                        {scanSourceTitle}
                      </div>
                      <div
                        className="text-[11px] truncate tabular-nums leading-[16px]"
                        style={{ color: "var(--ck-on-surface-muted)" }}
                      >
                        {isScanning ? (
                          <LiveScopeScanningSubtitle lang={lang} />
                        ) : (
                          scopeCardIdleSubtitle
                        )}
                      </div>
                    </div>

                    <ChevronsUpDown
                      size={12}
                      className="shrink-0 opacity-75"
                      style={{ color: "var(--ck-on-surface-muted)" }}
                    />
                  </button>

                  {/* Seamless Attached Full-Width Rescan / Cancel Action Footer (1:1 macOS Option A) */}
                  <button
                    type="button"
                    onClick={() => (isScanning ? void cancelScan() : void triggerScan())}
                    title={
                      isScanning
                        ? `${t("win.cancel_scan", lang)} (Esc)`
                        : `${t("menu.rescan", lang)} (Ctrl+R)`
                    }
                    aria-label={isScanning ? t("win.cancel_scan", lang) : t("workbench.rescan_short", lang)}
                    className={
                      isScanning
                        ? "group w-full h-[33px] px-2.5 flex items-center justify-between gap-2 cursor-pointer transition-colors bg-[color-mix(in_srgb,var(--ck-warning-container)_82%,transparent)] hover:bg-[var(--ck-warning-container)] text-[var(--ck-on-warning-container)]"
                        : "group w-full h-[33px] px-2.5 flex items-center justify-between gap-2 cursor-pointer transition-colors bg-[color-mix(in_srgb,var(--ck-surface)_68%,transparent)] hover:bg-[var(--ck-accent-container)] text-[var(--ck-on-surface-variant)] hover:text-[var(--ck-on-accent-container)]"
                    }
                    style={{
                      borderTop: isScanning
                        ? "1px solid color-mix(in srgb, var(--ck-warning) 24%, transparent)"
                        : "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    <span className="flex items-center gap-[7px] min-w-0">
                      <span
                        className={
                          isScanning
                            ? "shrink-0 text-[var(--ck-warning)]"
                            : "shrink-0 text-[var(--ck-on-surface-variant)] group-hover:text-[var(--ck-accent)] transition-colors"
                        }
                      >
                        {isScanning ? (
                          <StopCircle size={13} strokeWidth={1.6} />
                        ) : (
                          <RefreshCw size={13} strokeWidth={1.6} />
                        )}
                      </span>
                      <span className="text-[12px] font-medium leading-[16px] truncate">
                        {isScanning
                          ? t("win.cancel_scan", lang)
                          : t("workbench.rescan_short", lang)}
                      </span>
                    </span>
                    <span
                      className={
                        isScanning
                          ? "shrink-0 font-mono-ck text-[10px] font-medium leading-none px-[5px] py-[2.5px] rounded-[5px] bg-[var(--ck-surface-container)] text-[var(--ck-on-warning-container)] border border-[color-mix(in_srgb,var(--ck-warning)_32%,transparent)]"
                          : "shrink-0 font-mono-ck text-[10px] font-medium leading-none px-[5px] py-[2.5px] rounded-[5px] bg-[var(--ck-surface-container)] text-[var(--ck-on-surface-muted)] group-hover:text-[var(--ck-on-accent-container)] border border-[var(--ck-outline-variant)] group-hover:border-[var(--ck-accent-border)] transition-colors"
                      }
                    >
                      {isScanning ? "Esc" : "Ctrl+R"}
                    </span>
                  </button>

                  {/* Seamless attached unreadable-roots warning footer inside the same card */}
                  {unreadableRoots.length > 0 && !isScanning && (
                    <div
                      className="relative"
                      style={{
                        borderTop:
                          "1px solid color-mix(in srgb, var(--ck-warning) 22%, transparent)",
                      }}
                    >
                      <button
                        ref={unreadableAnchorRef}
                        type="button"
                        onClick={() => setIsUnreadablePopoverOpen((v) => !v)}
                        title={unreadableRoots.join("\n")}
                        className="w-full px-2.5 py-1.5 flex items-center justify-between gap-1.5 text-[12px] cursor-pointer transition-colors"
                        style={{
                          background:
                            "color-mix(in srgb, var(--ck-warning-container) 88%, transparent)",
                          color: "var(--ck-on-warning-container)",
                        }}
                      >
                        <span className="flex items-center gap-1.5 min-w-0">
                          <Lock
                            size={12}
                            style={{ color: "var(--ck-warning)" }}
                            className="shrink-0"
                          />
                          <span className="truncate tabular-nums">
                            {tf("common.folders_count", [unreadableRoots.length], lang)}
                          </span>
                        </span>
                        <span
                          className="font-semibold shrink-0"
                          style={{ color: "var(--ck-warning)" }}
                        >
                          {t("common.show", lang)}
                        </span>
                      </button>

                      {isUnreadablePopoverOpen &&
                        createPortal(
                          <>
                            <div
                              className="fixed inset-0 z-[89]"
                              onMouseDown={() => setIsUnreadablePopoverOpen(false)}
                            />
                            <div
                              className="ck-floating-glass fixed z-[90] w-[264px] rounded-[12px] p-2.5 flex flex-col gap-1.5 overflow-y-auto"
                              style={computeAnchoredPopoverStyle(
                                unreadableAnchorRef.current,
                                264,
                                "left",
                                4
                              )}
                            >
                              <div className="flex items-center justify-between px-1">
                                <span
                                  className="text-[12px] font-semibold"
                                  style={{ color: "var(--ck-on-surface)" }}
                                >
                                  {tf("common.folders_count", [unreadableRoots.length], lang)}
                                </span>
                                <button
                                  type="button"
                                  onClick={() => setIsUnreadablePopoverOpen(false)}
                                  aria-label={t("common.close", lang)}
                                  className="cursor-pointer p-0.5"
                                  style={{ color: "var(--ck-on-surface-muted)" }}
                                >
                                  <X size={12} />
                                </button>
                              </div>
                              {unreadableRoots.map((rootPath) => (
                                <button
                                  key={rootPath}
                                  type="button"
                                  onClick={() => {
                                    setIsUnreadablePopoverOpen(false);
                                    void revealPathInExplorer(rootPath);
                                  }}
                                  title={rootPath}
                                  className="w-full px-2 py-1 rounded-[7px] flex items-center gap-1.5 text-[11px] font-mono-ck hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                                  style={{ color: "var(--ck-on-surface-variant)" }}
                                >
                                  <FolderOpen size={12} className="shrink-0" />
                                  <span className="truncate">{rootPath}</span>
                                </button>
                              ))}
                            </div>
                          </>,
                          document.body
                        )}
                    </div>
                  )}
                </div>

                {/* ScanScopePopover (Portaled to document.body to prevent sidebar overflow-hidden clipping) */}
                {isScopePopoverOpen &&
                  createPortal(
                    <>
                      <div
                        className="fixed inset-0 z-[89]"
                        onMouseDown={() => setScopePopoverOpen(false)}
                      />
                      <div
                        className="ck-floating-glass fixed z-[90] w-[276px] rounded-[14px] p-2.5 flex flex-col gap-1 overflow-y-auto"
                        style={computeAnchoredPopoverStyle(scopeAnchorRef.current, 276, "left", 6)}
                      >
                      <div
                        className="text-[11px] font-semibold px-2 pt-0.5 pb-0.5"
                        style={{ color: "var(--ck-on-surface-muted)" }}
                      >
                        {t("settings.scan_mode", lang)}
                      </div>

                      {/* Full Disk */}
                      <button
                        type="button"
                        onClick={() => {
                          setScopePopoverOpen(false);
                          void triggerFullDiskScan();
                        }}
                        className="w-full px-2.5 py-1.5 rounded-[8px] flex items-center gap-2 text-[12px] cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                        style={{
                          background:
                            settings.scanMode === "fullDisk"
                              ? "var(--ck-accent-container)"
                              : undefined,
                          color:
                            settings.scanMode === "fullDisk"
                              ? "var(--ck-on-accent-container)"
                              : "var(--ck-on-surface)",
                          fontWeight: settings.scanMode === "fullDisk" ? 600 : 400,
                        }}
                      >
                        <HardDrive size={13} style={{ color: "var(--ck-accent)" }} />
                        <span className="flex-1 text-left truncate">
                          {t("scope.full_disk", lang)}
                        </span>
                        <span
                          className="font-mono-ck text-[10px] shrink-0 opacity-75"
                          style={{
                            color:
                              settings.scanMode === "fullDisk"
                                ? "var(--ck-on-accent-container)"
                                : "var(--ck-on-surface-muted)",
                          }}
                        >
                          Ctrl+Shift+A
                        </span>
                        {settings.scanMode === "fullDisk" && (
                          <Check size={12} style={{ color: "var(--ck-accent)" }} />
                        )}
                      </button>

                      {/* Live Full-Disk Sub-Toggles (IM / External / Cloud — PeekSort styled switches) */}
                      {(environment?.imApps.length ?? 0) > 0 && (
                        <div
                          className="flex items-center justify-between gap-2 px-2.5 py-1 text-[12px] select-none"
                          style={{ color: "var(--ck-on-surface-variant)" }}
                        >
                          <span className="truncate">
                            {tf("scope.include_im", [environment!.imApps.length], lang)}
                          </span>
                          <MiniToggleSwitch
                            checked={settings.fullScanIncludeIm}
                            onChange={(checked) =>
                              void updateSettings(
                                { fullScanIncludeIm: checked },
                                settings.scanMode === "fullDisk"
                              )
                            }
                          />
                        </div>
                      )}

                      <div
                        className="flex items-center justify-between gap-2 px-2.5 py-1 text-[12px] select-none"
                        style={{ color: "var(--ck-on-surface-variant)" }}
                      >
                        <span className="truncate">
                          {tf(
                            "scope.include_external",
                            [environment?.externalVolumes.length ?? 0],
                            lang
                          )}
                        </span>
                        <MiniToggleSwitch
                          checked={settings.fullScanIncludeExternalVolumes}
                          onChange={(checked) =>
                            void updateSettings(
                              { fullScanIncludeExternalVolumes: checked },
                              settings.scanMode === "fullDisk"
                            )
                          }
                        />
                      </div>

                      {(environment?.cloudDrives.length ?? 0) > 0 && (
                        <div
                          className="flex items-center justify-between gap-2 px-2.5 py-1 text-[12px] select-none"
                          style={{ color: "var(--ck-on-surface-variant)" }}
                        >
                          <span className="truncate">
                            {tf("scope.include_cloud", [environment!.cloudDrives.length], lang)}
                          </span>
                          <MiniToggleSwitch
                            checked={settings.fullScanIncludeCloudDrives}
                            onChange={(checked) =>
                              void updateSettings(
                                { fullScanIncludeCloudDrives: checked },
                                settings.scanMode === "fullDisk"
                              )
                            }
                          />
                        </div>
                      )}

                      {/* All Presets */}
                      <button
                        type="button"
                        onClick={() => {
                          setScopePopoverOpen(false);
                          void updateSettings({ scanMode: "allPresets" }, true);
                        }}
                        className="w-full px-2.5 py-1.5 rounded-[8px] flex items-center gap-2 text-[12px] cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                        style={{
                          background:
                            settings.scanMode === "allPresets"
                              ? "var(--ck-accent-container)"
                              : undefined,
                          color:
                            settings.scanMode === "allPresets"
                              ? "var(--ck-on-accent-container)"
                              : "var(--ck-on-surface)",
                          fontWeight: settings.scanMode === "allPresets" ? 600 : 400,
                        }}
                      >
                        <LayoutGrid size={13} style={{ color: "var(--ck-on-surface-variant)" }} />
                        <span className="flex-1 text-left truncate">
                          {t("scope.all_presets", lang)}
                        </span>
                        {settings.scanMode === "allPresets" && (
                          <Check size={12} style={{ color: "var(--ck-accent)" }} />
                        )}
                      </button>

                      {/* Preset Folders */}
                      {(environment?.presets.length ?? 0) > 0 && (
                        <>
                          <div
                            className="h-[1px] my-1 mx-1"
                            style={{ background: "var(--ck-outline-variant)" }}
                          />
                          <div
                            className="text-[11px] font-semibold px-2 pt-0.5"
                            style={{ color: "var(--ck-on-surface-muted)" }}
                          >
                            {t("scope.preset_folders", lang)}
                          </div>
                          {environment!.presets.map((preset) => {
                            const selected =
                              settings.scanMode === "preset" &&
                              settings.enabledHotSpotIds.length === 1 &&
                              settings.enabledHotSpotIds[0] === preset.id;
                            return (
                              <button
                                key={preset.id}
                                type="button"
                                onClick={() => {
                                  setScopePopoverOpen(false);
                                  void updateSettings(
                                    { scanMode: "preset", enabledHotSpotIds: [preset.id] },
                                    true
                                  );
                                }}
                                className="w-full px-2.5 py-1.5 rounded-[8px] flex items-center gap-2 text-[12px] cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                                style={{
                                  background: selected ? "var(--ck-accent-container)" : undefined,
                                  color: selected
                                    ? "var(--ck-on-accent-container)"
                                    : "var(--ck-on-surface)",
                                  fontWeight: selected ? 600 : 400,
                                }}
                              >
                                <Folder
                                  size={12.5}
                                  style={{
                                    color: selected
                                      ? "var(--ck-accent)"
                                      : "var(--ck-on-surface-variant)",
                                  }}
                                />
                                <span className="flex-1 text-left truncate">
                                  {t(preset.titleKey, lang)}
                                </span>
                                {selected && (
                                  <Check size={12} style={{ color: "var(--ck-accent)" }} />
                                )}
                              </button>
                            );
                          })}
                        </>
                      )}

                      {/* Recent Custom Folders (up to 4) */}
                      {settings.customScanRootPaths.length > 0 && (
                        <>
                          <div
                            className="h-[1px] my-1 mx-1"
                            style={{ background: "var(--ck-outline-variant)" }}
                          />
                          <div
                            className="text-[11px] font-semibold px-2 pt-0.5"
                            style={{ color: "var(--ck-on-surface-muted)" }}
                          >
                            {t("scope.recent_folders", lang)}
                          </div>
                          {settings.customScanRootPaths.slice(0, 4).map((folderPath) => {
                            const name =
                              folderPath.split(/[\\/]/).filter(Boolean).pop() ?? folderPath;
                            const selected =
                              settings.scanMode === "customFolder" &&
                              settings.activeCustomFolderPaths.length === 1 &&
                              settings.activeCustomFolderPaths[0] === folderPath;
                            return (
                              <button
                                key={folderPath}
                                type="button"
                                onClick={() => {
                                  setScopePopoverOpen(false);
                                  void updateSettings(
                                    {
                                      scanMode: "customFolder",
                                      activeCustomFolderPaths: [folderPath],
                                    },
                                    true
                                  );
                                }}
                                title={folderPath}
                                className="w-full px-2.5 py-1.5 rounded-[8px] flex items-center gap-2 text-[12px] cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                                style={{
                                  background: selected ? "var(--ck-accent-container)" : undefined,
                                  color: selected
                                    ? "var(--ck-on-accent-container)"
                                    : "var(--ck-on-surface)",
                                  fontWeight: selected ? 600 : 400,
                                }}
                              >
                                <FolderOpen
                                  size={12.5}
                                  style={{
                                    color: selected
                                      ? "var(--ck-accent)"
                                      : "var(--ck-on-surface-variant)",
                                  }}
                                />
                                <span className="flex-1 text-left truncate">{name}</span>
                                {selected && (
                                  <Check size={12} style={{ color: "var(--ck-accent)" }} />
                                )}
                              </button>
                            );
                          })}
                        </>
                      )}

                      <div
                        className="h-[1px] my-1 mx-1"
                        style={{ background: "var(--ck-outline-variant)" }}
                      />

                      {/* Choose Other Folder... (Ctrl+O) */}
                      <button
                        type="button"
                        onClick={() => {
                          setScopePopoverOpen(false);
                          void pickCustomFolders();
                        }}
                        className="w-full px-2.5 py-1.5 rounded-[8px] flex items-center gap-2 text-[12px] font-semibold cursor-pointer hover:bg-[var(--ck-accent-container)] transition-colors"
                        style={{ color: "var(--ck-accent)" }}
                      >
                        <FolderPlus size={13} />
                        <span className="flex-1 text-left truncate">
                          {t("scope.choose_other", lang)}
                        </span>
                        <span
                          className="font-mono-ck text-[10px] font-medium px-1.5 py-0.5 rounded-[5px]"
                          style={{
                            background: "var(--ck-surface)",
                            color: "var(--ck-on-surface-variant)",
                            border: "1px solid var(--ck-outline-variant)",
                          }}
                        >
                          Ctrl+O
                        </span>
                      </button>
                    </div>
                  </>,
                  document.body
                )}
              </div>

              {/* 0–9 Dynamic Category Slices */}
              <div className="flex flex-col gap-1.5 min-h-0 flex-1 overflow-hidden">
                <div className="flex items-center justify-between px-2 shrink-0">
                  <span
                    className="text-[12px] font-medium"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {t("settings.tab.fileTypes", lang)}
                  </span>
                  <button
                    type="button"
                    onClick={() => setSettingsOpen(true, "types")}
                    className="ck-pressable inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full text-[12px] hover:bg-[var(--ck-hover-fill)] cursor-pointer"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    <SlidersHorizontal size={11.5} strokeWidth={1.6} />
                    <span>{t("common.manage", lang)}</span>
                  </button>
                </div>

                <div className="ck-quiet-scroll flex flex-col gap-1 overflow-y-auto pr-0.5">
                  {sliceTabs.map((tab) => {
                    const active =
                      !isComparisonView &&
                      !isTrashView &&
                      activePool.kind === "slice" &&
                      activePool.sliceIndex === tab.index;
                    return (
                      <button
                        key={tab.id}
                        type="button"
                        onClick={() => setActivePool({ kind: "slice", sliceIndex: tab.index })}
                        className="w-full px-2.5 py-[7px] rounded-[12px] flex items-center gap-2.5 text-left cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                        style={{
                          background: active ? "var(--ck-accent-container)" : undefined,
                          color: active ? "var(--ck-on-accent-container)" : "var(--ck-on-surface)",
                          border: active
                            ? "1px solid color-mix(in srgb, var(--ck-accent-border) 70%, transparent)"
                            : "1px solid transparent",
                        }}
                      >
                        <PhysicalKeycap
                          label={String(tab.index)}
                          variant={active ? "accent" : "surface"}
                          size="md"
                        />
                        <span
                          className="text-[13px] truncate flex-1"
                          style={{ fontWeight: active ? 600 : 400 }}
                        >
                          {t(tab.labelKey, lang)}
                        </span>
                        <span
                          className="font-mono-ck text-[11px] font-medium tabular-nums shrink-0"
                          style={{
                            color: active
                              ? "var(--ck-on-accent-container)"
                              : "var(--ck-on-surface-variant)",
                          }}
                        >
                          {tab.bytes > 0 ? formatBytes(tab.bytes) : "0 MB"}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>
            </div>

            {/* Bottom Anchor Stack: Liquid Space Tank (rescan lives in top scope card) */}
            <div className="pt-3 flex flex-col gap-2 shrink-0">
              {/* Bottom Dynamic Liquid Space Tank (jumps to / toggles Trash view) */}
              <LiquidSpaceTank
                freedBytes={freedBytes}
                totalBytes={totalScannedBytes}
                trashedCount={trashedItems.length}
                totalItemCount={items.length}
                isTrashActive={isTrashView}
                surgeSeq={tankSurgeSeq}
                lastDeltaBytes={lastFreedDeltaBytes}
                language={lang}
                onClick={() => {
                  if (isTrashView) {
                    setActivePool({ kind: "slice", sliceIndex: 0 });
                  } else {
                    setActivePool({ kind: "trash" });
                    if (settings.isRightListCollapsed) {
                      void updateSettings({ isRightListCollapsed: false });
                    }
                  }
                }}
              />
            </div>
          </aside>

          {/* Left Drag Resizer (subtle graphite hover highlight, double-click resets to 276px) */}
          <div
            onMouseDown={startResizeLeft}
            onDoubleClick={() => void updateSettings({ leftSidebarWidth: DEFAULT_LEFT_WIDTH })}
            title={t("compare.reset_sizes", lang)}
            className="w-[6px] -ml-[3px] shrink-0 cursor-col-resize z-20 flex items-center justify-center group"
          >
            <div
              className={`w-[2px] h-full transition-opacity ${
                isDraggingLeft ? "opacity-30" : "opacity-0 group-hover:opacity-15"
              }`}
              style={{ background: "var(--ck-primary)" }}
            />
          </div>
        </>
      )}

      {/* ==================== 2. CENTER PREVIEW STAGE ==================== */}
      <main
        ref={centerStageRef}
        className="flex-1 min-w-0 h-full relative flex flex-col overflow-hidden"
        style={{ background: "var(--ck-surface-container)" }}
      >
        {isScanning && items.length === 0 ? (
          <>
            <div
              data-tauri-drag-region
              onMouseDown={handleWindowDragMouseDown}
              className={`h-[44px] px-5 flex items-center justify-between gap-2 shrink-0 select-none ${
                settings.isRightListCollapsed ? "pr-[134px]" : ""
              }`}
            >
              <div className="flex items-center gap-1.5 min-w-0">
                {settings.isLeftSidebarCollapsed && (
                  <>
                    <button
                      type="button"
                      onClick={() => void updateSettings({ isLeftSidebarCollapsed: false })}
                      title={t("titlebar.toggle_sidebar", lang)}
                      aria-label={t("titlebar.toggle_sidebar", lang)}
                      className="ck-pressable ck-titlebar-icon-btn w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer shrink-0"
                    >
                      <PanelLeft size={14.5} strokeWidth={1.6} />
                    </button>
                    <BrandAppMenu isDark={isDark} compact />
                  </>
                )}
              </div>
              {settings.isRightListCollapsed && (
                <button
                  type="button"
                  onClick={() => void updateSettings({ isRightListCollapsed: false })}
                  title={t("titlebar.toggle_queue", lang)}
                  aria-label={t("titlebar.toggle_queue", lang)}
                  className="ck-pressable ck-titlebar-icon-btn w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer shrink-0"
                >
                  <PanelRight size={14.5} strokeWidth={1.6} />
                </button>
              )}
            </div>
            <LiveFileScanStage
              sourceTitle={scanSourceTitle}
              isFullDiskMode={settings.scanMode === "fullDisk"}
              language={lang}
              onCancel={() => void cancelScan()}
            />
          </>
        ) : isComparisonView ? (
          <PeekSortErrorBoundary resetKey={activeComparisonGroupId} compact>
            <SimilarComparisonStageView isDark={isDark} />
          </PeekSortErrorBoundary>
        ) : !activeItem ? (
          <div className="flex-1 flex flex-col overflow-hidden">
            <div
              data-tauri-drag-region
              onMouseDown={handleWindowDragMouseDown}
              className={`h-[44px] px-5 flex items-center justify-between gap-2 shrink-0 select-none ${
                settings.isRightListCollapsed ? "pr-[134px]" : ""
              }`}
            >
              <div className="flex items-center gap-1.5 min-w-0">
                {settings.isLeftSidebarCollapsed && (
                  <>
                    <button
                      type="button"
                      onClick={() => void updateSettings({ isLeftSidebarCollapsed: false })}
                      title={t("titlebar.toggle_sidebar", lang)}
                      aria-label={t("titlebar.toggle_sidebar", lang)}
                      className="ck-pressable ck-titlebar-icon-btn w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer shrink-0"
                    >
                      <PanelLeft size={14.5} strokeWidth={1.6} />
                    </button>
                    <BrandAppMenu isDark={isDark} compact />
                  </>
                )}
              </div>
              {settings.isRightListCollapsed && (
                <button
                  type="button"
                  onClick={() => void updateSettings({ isRightListCollapsed: false })}
                  title={t("titlebar.toggle_queue", lang)}
                  aria-label={t("titlebar.toggle_queue", lang)}
                  className="ck-pressable ck-titlebar-icon-btn w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer shrink-0"
                >
                  <PanelRight size={14.5} strokeWidth={1.6} />
                </button>
              )}
            </div>
            <div className="flex-1 flex flex-col items-center justify-center gap-3.5 p-8 text-center">
              <div
                className="w-16 h-16 rounded-full flex items-center justify-center"
                style={{ background: "var(--ck-success-container)", color: "var(--ck-success)" }}
              >
                <Check size={28} strokeWidth={2.2} />
              </div>
              <div className="text-[18px] font-semibold" style={{ color: "var(--ck-on-surface)" }}>
                {isTrashView ? t("queue.trash_empty_title", lang) : t("queue.clear_title", lang)}
              </div>
              <div className="flex items-center gap-2.5 mt-1 flex-wrap justify-center">
                {hasActiveRightFilters && (
                  <button
                    type="button"
                    onClick={() => clearAllRightFilters()}
                    className="ck-pressable px-3.5 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer"
                    style={{ background: "var(--ck-accent)", color: "var(--ck-on-accent)" }}
                  >
                    {t("common.clear", lang)}
                  </button>
                )}
                {isTrashView && (
                  <button
                    type="button"
                    onClick={() => setActivePool({ kind: "slice", sliceIndex: 0 })}
                    className="ck-pressable px-3.5 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer"
                    style={{ background: "var(--ck-accent)", color: "var(--ck-on-accent)" }}
                  >
                    {t("common.back_to_all", lang)}
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => void triggerScan()}
                  className="ck-pressable px-3.5 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
                  style={{
                    background: "var(--ck-surface)",
                    color: "var(--ck-on-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {t("menu.rescan", lang)} (Ctrl+R)
                </button>
              </div>
            </div>
          </div>
        ) : (
          <>
            {/* Top File Metadata & Action Header (Seamless Full-Bleed y=0, 1:1 macOS 2-row structure) */}
            <div
              data-tauri-drag-region
              onMouseDown={handleWindowDragMouseDown}
              className={`pl-7 pt-2.5 pb-2.5 flex flex-col gap-1.5 shrink-0 select-none ${
                settings.isRightListCollapsed ? "pr-4" : "pr-6"
              }`}
              style={{
                background: "var(--ck-surface-container)",
                borderBottom:
                  "1px solid color-mix(in srgb, var(--ck-outline-variant) 72%, transparent)",
              }}
            >
              {/* Row 1: 18px Filename (muted .ext) + Quick File Utilities (aligned horizontally with Left Sidebar Brand row) */}
              <div
                data-tauri-drag-region
                className={`flex items-center justify-between gap-3 min-h-[28px] ${
                  settings.isRightListCollapsed ? "pr-[126px]" : ""
                }`}
              >
                <div
                  data-tauri-drag-region
                  className="flex items-center gap-2 min-w-0 flex-1"
                >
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

                  {isRenamingInline ? (
                    <div className="flex items-center gap-2 min-w-0 flex-1 max-w-[520px]">
                      <input
                        ref={renameInputRef}
                        type="text"
                        value={renameDraft}
                        onChange={(e) => setRenameDraft(e.target.value)}
                        onBlur={() => setRenamingInline(false)}
                        onKeyDown={(e) => {
                          if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                          if (e.key === "Enter") void renameActiveItem(renameDraft);
                          if (e.key === "Escape") setRenamingInline(false);
                        }}
                        className="flex-1 text-[15px] font-semibold px-2.5 py-1 rounded-[8px] outline-none min-w-0"
                        style={{
                          background: "var(--ck-surface)",
                          color: "var(--ck-on-surface)",
                          border: "1.5px solid var(--ck-accent)",
                        }}
                      />
                      <button
                        type="button"
                        onMouseDown={(e) => e.preventDefault()}
                        onClick={() => void renameActiveItem(renameDraft)}
                        className="ck-pressable px-3 py-1 rounded-full text-[11px] font-semibold cursor-pointer shrink-0"
                        style={{ background: "var(--ck-accent)", color: "var(--ck-on-accent)" }}
                      >
                        {t("common.save", lang)}
                      </button>
                      <button
                        type="button"
                        onMouseDown={(e) => e.preventDefault()}
                        onClick={() => setRenamingInline(false)}
                        className="ck-pressable px-2.5 py-1 rounded-full text-[11px] font-medium cursor-pointer shrink-0"
                        style={{
                          background: "var(--ck-surface)",
                          color: "var(--ck-on-surface-variant)",
                          border: "1px solid var(--ck-outline-variant)",
                        }}
                      >
                        {t("common.cancel", lang)}
                      </button>
                    </div>
                  ) : (
                    <>
                      {renderFileTitle(activeItem)}
                      {activeItem.tags.map((tagId) => {
                        const preset = COLOR_TAG_PRESETS.find((p) => p.id === tagId);
                        return preset ? (
                          <span
                            key={tagId}
                            className="w-2.5 h-2.5 rounded-full shrink-0"
                            style={{ background: preset.color }}
                            title={tagLabel(tagId)}
                          />
                        ) : null;
                      })}
                      {isScanning && settings.isLeftSidebarCollapsed && (
                        <TitleBarScanPill
                          scanSourceTitle={scanSourceTitle}
                          lang={lang}
                          onCancel={() => void cancelScan()}
                        />
                      )}
                    </>
                  )}
                </div>

                {/* Right Quick Utilities (1:1 macOS restrained 3-icon toolbar, strokeWidth 1.6) */}
                <div className="flex items-center gap-0.5 shrink-0 relative">
                  {!isTrashView && (
                    <button
                      type="button"
                      onClick={() => setRenamingInline(true)}
                      title={`${t("action.rename", lang)} (F2 / Ctrl+E)`}
                      aria-label={t("action.rename", lang)}
                      className="ck-pressable w-7 h-7 rounded-[7px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] cursor-pointer"
                      style={{
                        background: isRenamingInline ? "var(--ck-accent-container)" : undefined,
                        color: isRenamingInline
                          ? "var(--ck-accent)"
                          : "var(--ck-on-surface-variant)",
                      }}
                    >
                      <Pencil size={14} strokeWidth={1.6} />
                    </button>
                  )}

                  <button
                    type="button"
                    onClick={() => void revealActiveInExplorer()}
                    title={t("action.reveal_finder", lang)}
                    aria-label={t("action.reveal_finder", lang)}
                    className="ck-pressable w-7 h-7 rounded-[7px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] cursor-pointer"
                    style={{ color: "var(--ck-on-surface-variant)" }}
                  >
                    <FolderOpen size={14.5} strokeWidth={1.6} />
                  </button>

                  <button
                    type="button"
                    onClick={() => void openActiveInDefaultApp()}
                    title={t("action.open_default", lang)}
                    aria-label={t("action.open_default", lang)}
                    className="ck-pressable w-7 h-7 rounded-[7px] flex items-center justify-center hover:bg-[var(--ck-hover-fill)] cursor-pointer"
                    style={{ color: "var(--ck-on-surface-variant)" }}
                  >
                    <ExternalLink size={14} strokeWidth={1.6} />
                  </button>

                  {activeItem.cloudStatus === "synced" && (
                    <button
                      type="button"
                      onClick={() => void evictActiveCloudFile()}
                      title={`${t("action.evict_cloud", lang)} (Ctrl+Shift+E)`}
                      className="ck-pressable px-2 py-1 rounded-[7px] text-[11px] font-medium flex items-center gap-1 hover:bg-[var(--ck-hover-fill)] cursor-pointer"
                      style={{ color: "var(--ck-accent)" }}
                    >
                      <CloudOff size={13.5} strokeWidth={1.6} />
                      <span>{t("action.free_local_short", lang)}</span>
                    </button>
                  )}

                  {settings.isRightListCollapsed && (
                    <>
                      <span
                        aria-hidden="true"
                        className="w-[1px] h-3.5 mx-1 shrink-0"
                        style={{ background: "var(--ck-outline-variant)" }}
                      />
                      <button
                        type="button"
                        onClick={() => void updateSettings({ isRightListCollapsed: false })}
                        title={t("titlebar.toggle_queue", lang)}
                        aria-label={t("titlebar.toggle_queue", lang)}
                        className="ck-pressable ck-titlebar-icon-btn w-7 h-7 rounded-[7px] flex items-center justify-center cursor-pointer"
                      >
                        <PanelRight size={14.5} strokeWidth={1.6} />
                      </button>
                    </>
                  )}
                </div>
              </div>

              {/* Row 2: Size · Dormant · Format Meta | Clickable Breadcrumb | Download Origin | Cloud Provider */}
              <div className="flex items-center gap-1.5 text-[12px] min-w-0 flex-wrap">
                <span
                  className="font-semibold tabular-nums shrink-0"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  {formatBytes(activeItem.sizeBytes)}
                </span>
                <span style={{ color: "var(--ck-outline)" }}>·</span>
                <span
                  className="tabular-nums shrink-0"
                  style={{
                    color:
                      dormantDays(activeItem.modifiedAt, activeItem.lastOpenedAt) >=
                      settings.dormantThresholdDays
                        ? "var(--ck-warning)"
                        : "var(--ck-on-surface-variant)",
                    fontWeight:
                      dormantDays(activeItem.modifiedAt, activeItem.lastOpenedAt) >=
                      settings.dormantThresholdDays
                        ? 500
                        : 400,
                  }}
                >
                  {formatDormantDescription(activeItem.modifiedAt, activeItem.lastOpenedAt, lang)}
                </span>

                {headerFormatMeta && (
                  <>
                    <span style={{ color: "var(--ck-outline)" }}>·</span>
                    <span
                      className="tabular-nums truncate max-w-[260px]"
                      style={{
                        color: headerFormatMeta.isWarning
                          ? "var(--ck-warning)"
                          : "var(--ck-on-surface-muted)",
                        fontWeight: headerFormatMeta.isWarning ? 500 : 400,
                      }}
                    >
                      {headerFormatMeta.text}
                    </span>
                  </>
                )}

                <span
                  className="w-[1px] h-[11px] mx-1 shrink-0"
                  style={{ background: "var(--ck-outline-variant)" }}
                />

                <button
                  type="button"
                  onClick={() => void revealActiveInExplorer()}
                  title={`${t("action.reveal_finder", lang)}: ${activeItem.parentPath}`}
                  className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-[6px] hover:bg-[var(--ck-hover-fill)] cursor-pointer min-w-0 max-w-[280px] transition-colors"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  <Folder size={11} className="shrink-0" />
                  <span className="truncate">
                    {activeItem.relativeBreadcrumb || activeItem.parentName || activeItem.parentPath}
                  </span>
                </button>

                {activeItem.downloadOrigin && (
                  <span
                    className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[11px] shrink-0"
                    style={{
                      background: "var(--ck-surface)",
                      color: "var(--ck-on-surface-variant)",
                      border: "0.75px solid var(--ck-outline-variant)",
                    }}
                  >
                    <Globe size={10} />
                    <span>{tf("meta.downloaded_from", [activeItem.downloadOrigin], lang)}</span>
                  </span>
                )}

                {activeItem.cloudProvider && (
                  <span
                    className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[11px] font-medium shrink-0"
                    style={{
                      background: "color-mix(in srgb, var(--ck-accent-container) 75%, transparent)",
                      color: "var(--ck-on-accent-container)",
                    }}
                  >
                    <Cloud size={10} />
                    <span>{activeItem.cloudProvider}</span>
                  </span>
                )}
              </div>
            </div>

            {/* Lineage Hint Sub-Bar (38px full-width, localized + Show in Explorer button — 1:1 macOS) */}
            {activeItem.lineageHint && (() => {
              const hint = activeItem.lineageHint;
              const isSafeToDelete =
                hint.kind === "extractedArchive" ||
                hint.kind === "alreadyInstalled" ||
                hint.kind === "rawJpgPair";
              const badge =
                hint.kind === "extractedArchive"
                  ? t("lineage.extracted_badge", lang)
                  : hint.kind === "exportedPDF"
                    ? t("lineage.source_doc_badge", lang)
                    : hint.kind === "rawJpgPair"
                      ? t("lineage.raw_jpg_badge", lang)
                      : t("win.installer_installed_badge", lang);
              const desc =
                hint.kind === "extractedArchive"
                  ? tf("lineage.extracted_desc", [hint.relatedName], lang)
                  : hint.kind === "exportedPDF"
                    ? tf("lineage.source_doc_desc", [hint.relatedName], lang)
                    : hint.kind === "rawJpgPair"
                      ? tf("lineage.raw_jpg_desc", [hint.relatedName], lang)
                      : tf("win.installer_installed_desc", [hint.relatedName], lang);

              return (
                <div
                  className="px-7 min-h-[38px] flex items-center gap-2.5 text-[12px] shrink-0"
                  style={{
                    background: isSafeToDelete
                      ? "color-mix(in srgb, var(--ck-warning-container) 65%, transparent)"
                      : "color-mix(in srgb, var(--ck-accent-container) 65%, transparent)",
                    borderBottom: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {isSafeToDelete ? (
                    <Lightbulb
                      size={13}
                      style={{ color: "var(--ck-warning)" }}
                      className="shrink-0"
                    />
                  ) : (
                    <Link2 size={13} style={{ color: "var(--ck-accent)" }} className="shrink-0" />
                  )}
                  <span
                    className="font-semibold shrink-0"
                    style={{
                      color: isSafeToDelete
                        ? "var(--ck-on-warning-container)"
                        : "var(--ck-on-accent-container)",
                    }}
                  >
                    {badge}
                  </span>
                  <span className="truncate flex-1" style={{ color: "var(--ck-on-surface)" }}>
                    {desc}
                  </span>
                  <button
                    type="button"
                    onClick={() => void revealPathInExplorer(hint.relatedPath ?? activeItem.path)}
                    className="ck-pressable px-2 py-0.5 rounded-full text-[11px] font-medium hover:bg-[var(--ck-hover-fill)] cursor-pointer shrink-0"
                    style={{
                      color: isSafeToDelete
                        ? "var(--ck-on-warning-container)"
                        : "var(--ck-on-accent-container)",
                    }}
                  >
                    {t("action.reveal_finder", lang)}
                  </button>
                </div>
              );
            })()}

            {/* Main 22-Type Preview Canvas with Stage Fly-Out / Pop-In Transitions */}
            <div className={`flex-1 min-h-0 relative overflow-hidden ${stageFlyClass}`}>
              <PeekSortErrorBoundary resetKey={activeItem.id} compact>
                <PreviewStageRouter
                  item={activeItem}
                  payload={activePayload}
                  loading={previewLoadingPath === activeItem.path && !activePayload}
                />
              </PeekSortErrorBoundary>
            </div>

            {/* Bottom Cushion Scrim behind Floating Liquid Glass Dock (1:1 macOS) */}
            <div
              aria-hidden="true"
              className="ck-dock-scrim pointer-events-none absolute inset-x-0 bottom-0 h-[74px] z-10"
            />

            {/* Bottom Unified Single Floating Liquid Glass Dock (1:1 macOS floatingLiquidGlassDock) */}
            <div className="pointer-events-none absolute bottom-[18px] inset-x-0 flex justify-center z-20 px-3">
              {isTrashView ? (
                <div className="pointer-events-auto ck-floating-glass rounded-full px-3 py-[7px] flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => void undoLast()}
                    className="ck-pressable inline-flex items-center gap-2 px-3 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer"
                    style={{
                      background: "var(--ck-success-container)",
                      color: "var(--ck-on-success-container)",
                    }}
                  >
                    <RotateCcw size={13} />
                    <span>{t("action.undo", lang)}</span>
                    <PhysicalKeycap label={zKey} variant="success" size="xs" />
                  </button>
                  <button
                    type="button"
                    disabled={trashedItems.length === 0}
                    onClick={() => setEmptyTrashSheetOpen(true)}
                    className="ck-pressable inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer disabled:opacity-40 tabular-nums"
                    style={{ background: "var(--ck-danger)", color: "var(--ck-on-danger)" }}
                  >
                    <Trash2 size={13} />
                    <span>
                      {t("win.empty_trash_btn", lang)} ({trashedItems.length})
                    </span>
                  </button>
                </div>
              ) : (
                <div
                  className={`pointer-events-auto ck-floating-glass rounded-full py-[7px] flex items-center ${
                    isDockCompact ? "px-2.5 gap-1" : "px-3.5 gap-1.5"
                  }`}
                >
                  {isBatchMode && !isDockUltraCompact && (
                    <span
                      className="text-[11px] font-semibold px-2.5 py-1 rounded-full tabular-nums mr-0.5"
                      style={{
                        background: "var(--ck-accent-container)",
                        color: "var(--ck-on-accent-container)",
                      }}
                    >
                      {tf("common.selected_count", [multiSelectedItems.length], lang)}
                    </span>
                  )}

                  <DockKeyButton
                    keyLabel={dKey}
                    label={
                      isBatchMode
                        ? `${t("keyshort.trash", lang)} (${multiSelectedItems.length})`
                        : isDockCompact
                          ? t("keyshort.trash", lang)
                          : t("action.trash", lang)
                    }
                    variant="danger"
                    hoverBg="var(--ck-danger-container)"
                    isPressed={activeDockPressKey === dKey}
                    compact={isDockCompact}
                    hideLabel={isDockUltraCompact}
                    onClick={() => void trashSelectedOrCurrent()}
                  />

                  <DockKeyButton
                    keyLabel={mKey}
                    label={
                      isBatchMode && !isDockCompact
                        ? tf("action.archive_batch", [multiSelectedItems.length], lang)
                        : isDockCompact
                          ? t("keyshort.archive", lang)
                          : t("action.archive", lang)
                    }
                    variant="accent"
                    hoverBg="var(--ck-accent-container)"
                    isPressed={activeDockPressKey === mKey}
                    compact={isDockCompact}
                    hideLabel={isDockUltraCompact}
                    onClick={() => setArchivePopoverOpen(true)}
                  />

                  <DockKeyButton
                    keyLabel={zKey}
                    label={
                      undoCount > 0
                        ? `${t("action.undo", lang)} (${undoCount})`
                        : t("action.undo", lang)
                    }
                    variant="surface"
                    hoverBg="var(--ck-hover-fill)"
                    isPressed={activeDockPressKey === zKey}
                    compact={isDockCompact}
                    hideLabel={isDockUltraCompact}
                    onClick={() => void undoLast()}
                  />

                  {/* Unified Right Segment: 1px vertical hairline + Cancel Multi-Select OR Repeat Last Archive */}
                  {(isBatchMode || (lastArchiveName && !isDockUltraCompact)) && (
                    <>
                      <span
                        aria-hidden="true"
                        className="w-[1px] h-[18px] mx-0.5 shrink-0"
                        style={{ background: "var(--ck-outline-variant)" }}
                      />

                      {isBatchMode ? (
                        <DockKeyButton
                          keyLabel="Esc"
                          label={
                            isDockCompact ? t("common.cancel", lang) : t("action.cancel_multi", lang)
                          }
                          variant="surface"
                          hoverBg="var(--ck-hover-fill)"
                          compact={isDockCompact}
                          hideLabel={isDockUltraCompact}
                          onClick={() => clearMultiSelection()}
                        />
                      ) : (
                        lastArchiveName && (
                          <DockKeyButton
                            keyLabel={`⇧${mKey}`}
                            label={
                              isDockCompact
                                ? lastArchiveName.length > 5
                                  ? `${lastArchiveName.slice(0, 5)}…`
                                  : lastArchiveName
                                : lastArchiveName.length > 8
                                  ? `${lastArchiveName.slice(0, 8)}…`
                                  : lastArchiveName
                            }
                            variant="accentSoft"
                            textColor="var(--ck-on-accent-container)"
                            hoverBg="var(--ck-accent-container)"
                            isPressed={
                              activeDockPressKey === `Shift+${mKey}` ||
                              activeDockPressKey === `⇧${mKey}`
                            }
                            compact={isDockCompact}
                            title={
                              lastArchivePath
                                ? `${tf("action.repeat_archive", [lastArchiveName], lang)} · ${lastArchivePath}`
                                : undefined
                            }
                            onClick={() => void repeatLastArchive()}
                          />
                        )
                      )}
                    </>
                  )}
                </div>
              )}
            </div>
          </>
        )}

        {/* Rescan Floating Glass Overlay */}
        {isScanning && items.length > 0 && (
          <div className="absolute inset-0 z-30">
            <LiveFileScanStage
              sourceTitle={scanSourceTitle}
              isFullDiskMode={settings.scanMode === "fullDisk"}
              isOverlay
              language={lang}
              onCancel={() => void cancelScan()}
            />
          </div>
        )}
      </main>

      {/* ==================== 3. RIGHT VIRTUALIZED FILE QUEUE ==================== */}
      {!settings.isRightListCollapsed && (
        <>
          {/* Right Drag Resizer (subtle graphite hover highlight, double-click resets to 340px) */}
          <div
            onMouseDown={startResizeRight}
            onDoubleClick={() => void updateSettings({ rightListWidth: DEFAULT_RIGHT_WIDTH })}
            title={t("compare.reset_sizes", lang)}
            className="w-[6px] -mr-[3px] shrink-0 cursor-col-resize z-20 flex items-center justify-center group"
          >
            <div
              className={`w-[2px] h-full transition-opacity ${
                isDraggingRight ? "opacity-30" : "opacity-0 group-hover:opacity-15"
              }`}
              style={{ background: "var(--ck-primary)" }}
            />
          </div>

          <aside
            className="shrink-0 h-full flex flex-col overflow-hidden"
            style={{
              width: effectiveRightWidth,
              background: "var(--ck-surface-queue)",
              borderLeft: "1px solid var(--ck-outline-variant)",
            }}
          >
            {/* Seamless Borderless Top Window Strip (Right Queue bleeds to y=0; hosts subtle collapse toggle next to flush Win11 captions) */}
            <div
              data-tauri-drag-region
              onMouseDown={handleWindowDragMouseDown}
              className="h-[32px] pl-3 pr-[130px] flex items-center justify-end shrink-0 select-none"
            >
              <button
                type="button"
                onClick={() => void updateSettings({ isRightListCollapsed: true })}
                title={t("titlebar.toggle_queue", lang)}
                aria-label={t("titlebar.toggle_queue", lang)}
                className="ck-pressable ck-titlebar-icon-btn w-7 h-[26px] rounded-[6px] flex items-center justify-center cursor-pointer"
              >
                <PanelRight size={14} strokeWidth={1.6} />
              </button>
            </div>

            {/* Row 1: Clean Queue Header + Calm Duplicates/Similar Toggle (1:1 macOS — zero loud orange badge) */}
            <div className="px-4 pt-0 pb-2 flex items-center justify-between gap-2 shrink-0">
              <div className="flex items-baseline gap-1.5 min-w-0">
                <span
                  className="text-[13px] font-semibold truncate"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  {queueHeaderTitle}
                </span>
                {isComparisonView ? (
                  <span
                    className="font-mono-ck text-[11px] font-medium tabular-nums shrink-0"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {activeComparisonGroups.length > 0
                      ? `${Math.max(1, activeGroupIdx + 1)} / ${activeComparisonGroups.length}`
                      : "0"}
                  </span>
                ) : visibleItems.length > 0 ? (
                  <span
                    className="font-mono-ck text-[11px] font-medium tabular-nums shrink-0"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {Math.max(1, activeItemIndex + 1)} / {visibleItems.length.toLocaleString()}
                  </span>
                ) : null}
              </div>

              <button
                type="button"
                onClick={() => toggleSimilarCluster()}
                title={
                  isAnalyzingComparisons
                    ? t("comparison.analyzing", lang)
                    : allLiveComparisonGroups.length > 0
                      ? `${t("queue.duplicates_similar", lang)} (${allLiveComparisonGroups.length.toLocaleString()})`
                      : t("queue.duplicates_similar", lang)
                }
                className="ck-pressable inline-flex items-center gap-1.5 px-2 h-[26px] rounded-[7px] text-[12px] cursor-pointer shrink-0 transition-colors hover:bg-[var(--ck-hover-fill)]"
                style={{
                  background: isComparisonView ? "var(--ck-accent-container)" : undefined,
                  color: isComparisonView
                    ? "var(--ck-on-accent-container)"
                    : "var(--ck-on-surface-variant)",
                  fontWeight: isComparisonView ? 600 : 400,
                }}
              >
                {isAnalyzingComparisons ? (
                  <Loader2 size={12.5} strokeWidth={1.6} className="animate-spin" />
                ) : isComparisonView ? (
                  <X size={12.5} strokeWidth={1.6} />
                ) : (
                  <Layers size={12.5} strokeWidth={1.6} />
                )}
                <span>
                  {isComparisonView ? t("common.close", lang) : t("queue.duplicates_similar", lang)}
                </span>
                {!isComparisonView && !isAnalyzingComparisons && allLiveComparisonGroups.length > 0 && (
                  <span
                    className="font-mono-ck text-[11px] tabular-nums"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {allLiveComparisonGroups.length.toLocaleString()}
                  </span>
                )}
              </button>
            </div>

            {/* Row 2: Crisp White Integrated Search Input + Multi-Select Extension Filter Popover (1:1 macOS) */}
            <div className="px-4 pb-2 shrink-0 relative">
              <div
                className="flex items-center gap-1.5 pl-2.5 pr-1.5 py-[6px] rounded-[8px]"
                style={{
                  background: "var(--ck-surface-container)",
                  border:
                    searchQuery || isSearchFocused
                      ? "1px solid color-mix(in srgb, var(--ck-accent) 75%, transparent)"
                      : "1px solid var(--ck-outline-variant)",
                  boxShadow: isSearchFocused
                    ? "0 0 0 3px color-mix(in srgb, var(--ck-accent) 11%, transparent)"
                    : "0 1px 2px rgba(0,0,0,0.02)",
                  transition:
                    "border-color 120ms ease-out, box-shadow 120ms ease-out",
                }}
              >
                <Search
                  size={12.5}
                  strokeWidth={1.6}
                  style={{
                    color:
                      searchQuery || isSearchFocused
                        ? "var(--ck-accent)"
                        : "var(--ck-on-surface-muted)",
                  }}
                  className="shrink-0"
                />
                <input
                  ref={searchInputRef}
                  data-peeksort-search-input="true"
                  type="text"
                  value={searchQuery}
                  onFocus={() => setSearchFocused(true)}
                  onBlur={() => setSearchFocused(false)}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  onKeyDown={(e) => {
                    if (
                      e.key === "Enter" &&
                      !e.nativeEvent.isComposing &&
                      e.keyCode !== 229 &&
                      e.nativeEvent.keyCode !== 229
                    ) {
                      e.preventDefault();
                      e.currentTarget.blur();
                    }
                  }}
                  placeholder={`${t("action.search", lang)}…`}
                  className="flex-1 bg-transparent outline-none text-[12px] min-w-0"
                  style={{ color: "var(--ck-on-surface)" }}
                />
                {searchQuery ? (
                  <button
                    type="button"
                    onClick={() => setSearchQuery("")}
                    aria-label={t("common.clear", lang)}
                    className="cursor-pointer p-0.5"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    <X size={12} />
                  </button>
                ) : isSearchFocused ? (
                  <button
                    type="button"
                    tabIndex={-1}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      searchInputRef.current?.blur();
                      setSearchFocused(false);
                    }}
                    title={t("common.cancel", lang)}
                    aria-label={t("common.cancel", lang)}
                    className="ck-pressable font-mono-ck text-[10px] font-semibold leading-none px-1.5 py-[3px] rounded-[5px] cursor-pointer shrink-0 transition-colors hover:bg-[var(--ck-hover-fill)]"
                    style={{
                      background: "var(--ck-surface)",
                      color: "var(--ck-on-surface-variant)",
                      border: "1px solid var(--ck-outline)",
                      boxShadow: "0 1px 0 var(--ck-outline)",
                    }}
                  >
                    Esc
                  </button>
                ) : (
                  <span
                    className="font-mono-ck text-[10px] px-1 opacity-60 shrink-0"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    /
                  </span>
                )}

                {!isComparisonView && (
                  <>
                    <div
                      className="w-[1px] h-3.5 shrink-0"
                      style={{ background: "var(--ck-outline-variant)" }}
                    />
                    <button
                      ref={typeFilterAnchorRef}
                      type="button"
                      onClick={() => setTypeFilterPopoverOpen(!isTypeFilterPopoverOpen)}
                      title={t("queue.filter_types", lang)}
                      aria-label={t("queue.filter_types", lang)}
                      className="ck-pressable inline-flex items-center gap-1 px-1.5 py-0.5 rounded-[6px] text-[11px] font-semibold cursor-pointer shrink-0 hover:bg-[var(--ck-hover-fill)]"
                      style={{
                        background:
                          extensionFilters.length > 0 ? "var(--ck-accent-container)" : undefined,
                        color:
                          extensionFilters.length > 0
                            ? "var(--ck-accent)"
                            : "var(--ck-on-surface-variant)",
                      }}
                    >
                      <Filter size={11.5} strokeWidth={1.6} />
                      {extensionFilters.length > 0 && (
                        <span className="font-mono-ck tabular-nums">
                          {extensionFilters.length}
                        </span>
                      )}
                    </button>
                  </>
                )}
              </div>

              {/* FileTypeFilterPopover (Portaled to document.body to prevent sidebar overflow-hidden clipping) */}
              {isTypeFilterPopoverOpen &&
                !isComparisonView &&
                createPortal(
                  <>
                    <div
                      className="fixed inset-0 z-[89]"
                      onMouseDown={() => setTypeFilterPopoverOpen(false)}
                    />
                    <div
                      className="ck-floating-glass fixed z-[90] w-[248px] rounded-[14px] p-3 flex flex-col gap-2 overflow-y-auto"
                      style={computeAnchoredPopoverStyle(
                        typeFilterAnchorRef.current,
                        248,
                        "right",
                        6
                      )}
                    >
                    <div className="flex items-center justify-between">
                      <span
                        className="text-[13px] font-semibold"
                        style={{ color: "var(--ck-on-surface)" }}
                      >
                        {t("queue.filter_types", lang)}
                      </span>
                      {extensionFilters.length > 0 && (
                        <button
                          type="button"
                          onClick={() => clearExtensionFilters()}
                          className="text-[11px] font-semibold cursor-pointer hover:underline tabular-nums"
                          style={{ color: "var(--ck-accent)" }}
                        >
                          {t("common.clear", lang)} ({extensionFilters.length})
                        </button>
                      )}
                    </div>

                    {extensionFacets.length > 6 && (
                      <div
                        className="flex items-center gap-1.5 px-2 py-1 rounded-[8px]"
                        style={{
                          background: "color-mix(in srgb, var(--ck-surface) 70%, transparent)",
                          border: "1px solid var(--ck-outline-variant)",
                        }}
                      >
                        <Search size={11} style={{ color: "var(--ck-on-surface-muted)" }} />
                        <input
                          type="text"
                          value={typeFilterSearch}
                          onChange={(e) => setTypeFilterSearch(e.target.value)}
                          placeholder={t("action.search", lang)}
                          className="flex-1 bg-transparent outline-none text-[12px] min-w-0"
                          style={{ color: "var(--ck-on-surface)" }}
                        />
                        {typeFilterSearch && (
                          <button
                            type="button"
                            onClick={() => setTypeFilterSearch("")}
                            className="cursor-pointer"
                            style={{ color: "var(--ck-on-surface-muted)" }}
                          >
                            <X size={11} />
                          </button>
                        )}
                      </div>
                    )}

                    <div className="max-h-[250px] overflow-y-auto flex flex-col gap-0.5">
                      <button
                        type="button"
                        onClick={() => clearExtensionFilters()}
                        className="w-full px-2 py-1.5 rounded-[8px] flex items-center justify-between text-[12px] cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                        style={{
                          background:
                            extensionFilters.length === 0
                              ? "var(--ck-accent-container)"
                              : undefined,
                          color:
                            extensionFilters.length === 0
                              ? "var(--ck-on-accent-container)"
                              : "var(--ck-on-surface)",
                          fontWeight: extensionFilters.length === 0 ? 600 : 400,
                        }}
                      >
                        <span>{t("queue.all_types", lang)}</span>
                        <span className="flex items-center gap-1.5">
                          <span
                            className="font-mono-ck text-[10px] tabular-nums"
                            style={{ color: "var(--ck-on-surface-muted)" }}
                          >
                            {extensionFacets.reduce((s, f) => s + f.count, 0)}
                          </span>
                          {extensionFilters.length === 0 && (
                            <Check size={11} style={{ color: "var(--ck-accent)" }} />
                          )}
                        </span>
                      </button>

                      <div
                        className="h-[1px] my-1"
                        style={{ background: "var(--ck-outline-variant)" }}
                      />

                      {filteredPopoverFacets.map((facet) => {
                        const checked = extensionFilters.includes(facet.ext);
                        return (
                          <button
                            key={facet.ext || "__no_ext"}
                            type="button"
                            onClick={() => toggleExtensionFilter(facet.ext)}
                            className="w-full px-2 py-1.5 rounded-[8px] flex items-center gap-2 text-left cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                            style={{
                              background: checked ? "var(--ck-accent-container)" : undefined,
                            }}
                          >
                            <span
                              className="font-mono-ck text-[11px] font-semibold min-w-[44px] uppercase"
                              style={{
                                color: checked
                                  ? "var(--ck-on-accent-container)"
                                  : "var(--ck-on-surface)",
                              }}
                            >
                              {facet.ext || t("queue.no_ext", lang)}
                            </span>
                            <span
                              className="text-[11px] flex-1 truncate"
                              style={{ color: "var(--ck-on-surface-muted)" }}
                            >
                              {facet.ext ? `.${facet.ext}` : t("queue.no_ext", lang)}
                            </span>
                            <span
                              className="font-mono-ck text-[10px] tabular-nums"
                              style={{
                                color: checked
                                  ? "var(--ck-on-accent-container)"
                                  : "var(--ck-on-surface-muted)",
                              }}
                            >
                              {facet.count}
                            </span>
                            <span
                              className="w-3.5 h-3.5 rounded-full flex items-center justify-center shrink-0"
                              style={{
                                background: checked ? "var(--ck-accent)" : "transparent",
                                border: checked ? "none" : "1px solid var(--ck-outline)",
                                color: "#FFFFFF",
                              }}
                            >
                              {checked && <Check size={9} strokeWidth={3} />}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                </>,
                document.body
              )}
            </div>

            {/* Row 3: Weightless Underline Extension Strip (1:1 macOS + trailing fade mask) + Tag + Sort */}
            {!isComparisonView && (
              <div className="px-4 pb-2 flex items-center gap-1.5 shrink-0 relative">
                <div className="ck-ext-strip-mask ck-no-scrollbar flex-1 flex items-center gap-0.5 overflow-x-auto min-w-0 pr-4">
                  {(() => {
                    const isAllActive =
                      extensionFilters.length === 0 && !screenshotOnlyFilter && !tagFilter;
                    return (
                      <button
                        type="button"
                        onClick={() => {
                          clearExtensionFilters();
                          if (screenshotOnlyFilter) toggleScreenshotOnly();
                          if (tagFilter) setTagFilter(null);
                        }}
                        className="relative px-2 py-1 rounded-[6px] text-[12px] shrink-0 cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                        style={{
                          color: isAllActive
                            ? "var(--ck-accent)"
                            : "var(--ck-on-surface-variant)",
                          fontWeight: isAllActive ? 600 : 400,
                        }}
                      >
                        {t("common.all", lang)}
                        {isAllActive && (
                          <span
                            aria-hidden="true"
                            className="absolute bottom-0 left-1.5 right-1.5 h-[2px] rounded-full"
                            style={{ background: "var(--ck-accent)" }}
                          />
                        )}
                      </button>
                    );
                  })()}

                  {screenshotPendingCount > 0 && !isTrashView && (
                    <button
                      type="button"
                      onClick={toggleScreenshotOnly}
                      className="relative inline-flex items-center gap-1 px-2 py-1 rounded-[6px] text-[12px] shrink-0 cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                      style={{
                        color: screenshotOnlyFilter
                          ? "var(--ck-accent)"
                          : "var(--ck-on-surface-variant)",
                        fontWeight: screenshotOnlyFilter ? 600 : 400,
                      }}
                    >
                      <Camera size={11} />
                      <span>{t("filter.screenshots", lang)}</span>
                      <span
                        className="font-mono-ck text-[11px] tabular-nums"
                        style={{
                          color: screenshotOnlyFilter
                            ? "color-mix(in srgb, var(--ck-accent) 80%, transparent)"
                            : "var(--ck-on-surface-muted)",
                        }}
                      >
                        {screenshotPendingCount}
                      </span>
                      {screenshotOnlyFilter && (
                        <span
                          aria-hidden="true"
                          className="absolute bottom-0 left-1.5 right-1.5 h-[2px] rounded-full"
                          style={{ background: "var(--ck-accent)" }}
                        />
                      )}
                    </button>
                  )}

                  {displayFacets.map((facet) => {
                    const active = extensionFilters.includes(facet.ext);
                    return (
                      <button
                        key={facet.ext || "__no_ext"}
                        type="button"
                        onClick={() => toggleExtensionFilter(facet.ext)}
                        className="relative font-mono-ck inline-flex items-center gap-1 px-1.5 py-1 rounded-[6px] text-[11px] shrink-0 cursor-pointer uppercase transition-colors hover:bg-[var(--ck-hover-fill)]"
                        style={{
                          color: active ? "var(--ck-accent)" : "var(--ck-on-surface-variant)",
                          fontWeight: active ? 600 : 500,
                        }}
                      >
                        <span>{facet.ext || t("queue.no_ext", lang)}</span>
                        <span
                          className="tabular-nums font-normal"
                          style={{
                            color: active
                              ? "color-mix(in srgb, var(--ck-accent) 80%, transparent)"
                              : "var(--ck-on-surface-muted)",
                          }}
                        >
                          {facet.count}
                        </span>
                        {active && (
                          <span
                            aria-hidden="true"
                            className="absolute bottom-0 left-1.5 right-1.5 h-[2px] rounded-full"
                            style={{ background: "var(--ck-accent)" }}
                          />
                        )}
                      </button>
                    );
                  })}

                  {extensionFacets.length > displayFacets.length && (
                    <button
                      type="button"
                      onClick={() => setTypeFilterPopoverOpen(true)}
                      className="font-mono-ck px-1.5 py-1 rounded-[6px] text-[11px] shrink-0 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                      style={{ color: "var(--ck-on-surface-muted)" }}
                    >
                      +{extensionFacets.length - displayFacets.length}
                    </button>
                  )}
                </div>

                <div
                  className="w-[1px] h-3.5 shrink-0"
                  style={{ background: "var(--ck-outline-variant)" }}
                />

                {/* Color Tag Filter Popover Button (shown only when workspace has tagged files or an active tag filter, keeping the strip airy like macOS) */}
                {(hasTaggedItems || tagFilter) && (
                <div className="relative shrink-0">
                  <button
                    type="button"
                    onClick={() => {
                      setIsSortMenuOpen(false);
                      setIsTagFilterOpen((v) => !v);
                    }}
                    title={t("action.finder_tags", lang)}
                    aria-label={t("action.finder_tags", lang)}
                    className="ck-pressable inline-flex items-center gap-1 px-1.5 py-1 rounded-[6px] text-[11px] cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                    style={{
                      background: tagFilter ? "var(--ck-accent-container)" : undefined,
                      color: tagFilter
                        ? "var(--ck-on-accent-container)"
                        : "var(--ck-on-surface-variant)",
                    }}
                  >
                    {tagFilter ? (
                      <span
                        className="w-2.5 h-2.5 rounded-full shrink-0"
                        style={{
                          background:
                            COLOR_TAG_PRESETS.find((p) => p.id === tagFilter)?.color ??
                            "var(--ck-accent)",
                        }}
                      />
                    ) : (
                      <Tag size={11.5} strokeWidth={1.6} />
                    )}
                  </button>

                  {isTagFilterOpen && (
                    <>
                      <div
                        className="fixed inset-0 z-30"
                        onMouseDown={() => setIsTagFilterOpen(false)}
                      />
                      <div className="ck-floating-glass absolute right-0 top-full mt-1 w-[164px] rounded-[12px] p-1.5 z-40 flex flex-col gap-0.5 text-[12px]">
                        <button
                          type="button"
                          onClick={() => {
                            setTagFilter(null);
                            setIsTagFilterOpen(false);
                          }}
                          className="w-full px-2 py-1.5 rounded-[7px] flex items-center justify-between hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                          style={{
                            background: !tagFilter ? "var(--ck-accent-container)" : undefined,
                            color: !tagFilter
                              ? "var(--ck-on-accent-container)"
                              : "var(--ck-on-surface)",
                            fontWeight: !tagFilter ? 600 : 400,
                          }}
                        >
                          <span>{t("filter.all_tags", lang)}</span>
                          {!tagFilter && <Check size={11} style={{ color: "var(--ck-accent)" }} />}
                        </button>
                        <div
                          className="h-[1px] my-0.5"
                          style={{ background: "var(--ck-outline-variant)" }}
                        />
                        {COLOR_TAG_PRESETS.map((preset) => {
                          const active = tagFilter === preset.id;
                          return (
                            <button
                              key={preset.id}
                              type="button"
                              onClick={() => {
                                setTagFilter(active ? null : preset.id);
                                setIsTagFilterOpen(false);
                              }}
                              className="w-full px-2 py-1.5 rounded-[7px] flex items-center justify-between gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                              style={{
                                background: active ? "var(--ck-accent-container)" : undefined,
                                color: active
                                  ? "var(--ck-on-accent-container)"
                                  : "var(--ck-on-surface)",
                                fontWeight: active ? 600 : 400,
                              }}
                            >
                              <span className="flex items-center gap-2">
                                <span
                                  className="w-2.5 h-2.5 rounded-full shrink-0"
                                  style={{ background: preset.color }}
                                />
                                <span>{tagLabel(preset.id)}</span>
                              </span>
                              {active && <Check size={11} style={{ color: "var(--ck-accent)" }} />}
                            </button>
                          );
                        })}
                      </div>
                    </>
                  )}
                </div>
                )}

                {/* Custom PeekSort Sort Popover Menu (replaces native <select>) */}
                <div className="relative shrink-0">
                  <button
                    type="button"
                    onClick={() => {
                      setIsTagFilterOpen(false);
                      setIsSortMenuOpen((v) => !v);
                    }}
                    className="ck-pressable inline-flex items-center gap-1 px-1.5 py-1 rounded-[6px] text-[11px] font-medium cursor-pointer hover:bg-[var(--ck-hover-fill)] max-w-[116px]"
                    style={{ color: "var(--ck-on-surface-variant)" }}
                  >
                    <ArrowDownUp size={10.5} style={{ color: "var(--ck-on-surface-muted)" }} className="shrink-0" />
                    <span className="truncate">
                      {t(
                        SORT_OPTIONS.find((o) => o.value === settings.sortOrder)?.labelKey ??
                          "sort.size_desc",
                        lang
                      )}
                    </span>
                  </button>

                  {isSortMenuOpen && (
                    <>
                      <div
                        className="fixed inset-0 z-30"
                        onMouseDown={() => setIsSortMenuOpen(false)}
                      />
                      <div className="ck-floating-glass absolute right-0 top-full mt-1 w-[196px] rounded-[12px] p-1.5 z-40 flex flex-col gap-0.5 text-[12px]">
                        {SORT_OPTIONS.map((opt) => {
                          const active = settings.sortOrder === opt.value;
                          return (
                            <button
                              key={opt.value}
                              type="button"
                              onClick={() => {
                                setIsSortMenuOpen(false);
                                void updateSettings({ sortOrder: opt.value });
                              }}
                              className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center justify-between gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                              style={{
                                background: active ? "var(--ck-accent-container)" : undefined,
                                color: active
                                  ? "var(--ck-on-accent-container)"
                                  : "var(--ck-on-surface)",
                                fontWeight: active ? 600 : 400,
                              }}
                            >
                              <span className="truncate">{t(opt.labelKey, lang)}</span>
                              {active && (
                                <Check size={11.5} style={{ color: "var(--ck-accent)" }} className="shrink-0" />
                              )}
                            </button>
                          );
                        })}
                      </div>
                    </>
                  )}
                </div>
              </div>
            )}

            {/* Multi-Select Batch Bar (1:1 macOS) */}
            {isBatchMode && (
              <div
                className="mx-4 mb-2 px-3 py-1.5 rounded-[8px] flex items-center gap-2 shrink-0"
                style={{
                  background: "color-mix(in srgb, var(--ck-accent-container) 75%, transparent)",
                  border: "1px solid var(--ck-accent-border)",
                }}
              >
                <span
                  className="font-mono-ck text-[11px] font-semibold truncate flex-1 tabular-nums"
                  style={{ color: "var(--ck-on-accent-container)" }}
                >
                  {tf(
                    "queue.batch_selected",
                    [multiSelectedItems.length, formatBytes(multiSelectedBytes)],
                    lang
                  )}
                </span>
                <button
                  type="button"
                  onClick={() => selectAllVisible()}
                  className="text-[11px] font-medium cursor-pointer hover:underline shrink-0"
                  style={{ color: "var(--ck-on-accent-container)" }}
                >
                  {t("common.select_all", lang)}
                </button>
                <button
                  type="button"
                  onClick={() => clearMultiSelection()}
                  className="text-[11px] font-medium px-2 py-0.5 rounded-full cursor-pointer shrink-0"
                  style={{
                    background: "var(--ck-surface-container)",
                    color: "var(--ck-on-surface-variant)",
                  }}
                >
                  {t("common.cancel", lang)}
                </button>
              </div>
            )}

            {/* Trash Context Action Bar (1:1 macOS) */}
            {isTrashView && (
              <div className="px-4 pb-2.5 flex items-center justify-between gap-2 shrink-0">
                <span
                  className="font-mono-ck text-[11px] tabular-nums"
                  style={{ color: "var(--ck-on-surface-variant)" }}
                >
                  {tf("queue.trash_header_count", [trashedItems.length], lang)}
                </span>
                <button
                  type="button"
                  disabled={trashedItems.length === 0}
                  onClick={() => setEmptyTrashSheetOpen(true)}
                  className="ck-pressable px-2.5 py-1 rounded-full text-[11px] font-semibold cursor-pointer disabled:opacity-40"
                  style={{ background: "var(--ck-danger)", color: "var(--ck-on-danger)" }}
                >
                  {t("win.empty_trash_btn", lang)}
                </button>
              </div>
            )}

            <div
              className="h-[1px] shrink-0"
              style={{ background: "color-mix(in srgb, var(--ck-outline-variant) 55%, transparent)" }}
            />

            {/* List Body: Comparison Groups Directory OR Image-Only Thumb Stream OR Compact Rows */}
            {isComparisonView ? (
              <div className="flex-1 min-h-0 flex flex-col overflow-hidden">
                {/* Kind Filter Pills */}
                <div className="ck-no-scrollbar px-4 py-2.5 flex items-center gap-1.5 overflow-x-auto shrink-0">
                  {(
                    [
                      {
                        kind: "all" as const,
                        label: t("common.all", lang),
                        count: allLiveComparisonGroups.length,
                      },
                      {
                        kind: "exactDuplicate" as const,
                        label: t("group.exact_duplicate", lang),
                        count: exactDuplicateGroups.length,
                      },
                      {
                        kind: "versionSeries" as const,
                        label: t("group.version_series", lang),
                        count: versionSeriesGroups.length,
                      },
                      {
                        kind: "similarImage" as const,
                        label: t("group.similar_image", lang),
                        count: similarImageGroups.length,
                      },
                    ] as Array<{
                      kind: "all" | ComparisonGroupKind;
                      label: string;
                      count: number;
                    }>
                  )
                    .filter((c) => c.kind === "all" || c.count > 0 || similarKindFilter === c.kind)
                    .map((chip) => {
                      const active = similarKindFilter === chip.kind;
                      return (
                        <button
                          key={chip.kind}
                          type="button"
                          onClick={() => setSimilarKindFilter(chip.kind)}
                          className="inline-flex items-center gap-1 px-2 py-1 rounded-full text-[11px] shrink-0 cursor-pointer"
                          style={{
                            background: active
                              ? "var(--ck-accent-container)"
                              : "var(--ck-surface-container)",
                            color: active
                              ? "var(--ck-on-accent-container)"
                              : "var(--ck-on-surface-variant)",
                            border: active
                              ? "1px solid var(--ck-accent-border)"
                              : "1px solid var(--ck-outline-variant)",
                            fontWeight: active ? 600 : 500,
                          }}
                        >
                          <span>{chip.label}</span>
                          <span className="font-mono-ck text-[10px] opacity-80 tabular-nums">
                            {chip.count}
                          </span>
                        </button>
                      );
                    })}
                </div>

                {/* Single-row Clean All Exact Duplicates Bar */}
                {exactDuplicateGroups.length > 0 &&
                  (similarKindFilter === "all" || similarKindFilter === "exactDuplicate") && (
                    <div className="px-4 pb-2.5 shrink-0">
                      <button
                        type="button"
                        disabled={isPerformingBatchDiskAction}
                        onClick={() => void trashAllExactDuplicatesKeepRecommended()}
                        className="ck-pressable w-full h-[34px] px-2.5 rounded-[8px] flex items-center gap-1.5 cursor-pointer disabled:opacity-50"
                        style={{
                          background:
                            "color-mix(in srgb, var(--ck-danger-container) 58%, transparent)",
                          border:
                            "1px solid color-mix(in srgb, var(--ck-danger) 24%, transparent)",
                        }}
                      >
                        <Copy size={11.5} style={{ color: "var(--ck-danger)" }} className="shrink-0" />
                        <span
                          className="text-[11px] font-semibold truncate flex-1 text-left"
                          style={{ color: "var(--ck-on-danger-container)" }}
                        >
                          {t("action.clean_all_duplicates", lang)} ({exactDuplicateGroups.length})
                        </span>
                        <span
                          className="font-mono-ck text-[10px] font-semibold tabular-nums shrink-0"
                          style={{ color: "var(--ck-danger)" }}
                        >
                          {formatBytes(exactTotalWasted)}
                        </span>
                        <ChevronRight size={11} style={{ color: "var(--ck-danger)" }} />
                      </button>
                    </div>
                  )}

                <div
                  className="h-[1px] shrink-0"
                  style={{ background: "var(--ck-outline-variant)" }}
                />

                {isAnalyzingComparisons && activeComparisonGroups.length === 0 ? (
                  <div className="px-4 py-10 text-center flex flex-col items-center gap-2.5">
                    <Loader2
                      size={20}
                      className="animate-spin"
                      style={{ color: "var(--ck-accent)" }}
                    />
                    <span
                      className="text-[12px]"
                      style={{ color: "var(--ck-on-surface-muted)" }}
                    >
                      {t("comparison.analyzing", lang)}
                    </span>
                  </div>
                ) : activeComparisonGroups.length === 0 ? (
                  <div className="px-4 py-10 text-center flex flex-col items-center gap-2">
                    <Layers size={22} style={{ color: "var(--ck-on-surface-muted)" }} />
                    <span
                      className="text-[12px]"
                      style={{ color: "var(--ck-on-surface-muted)" }}
                    >
                      {t("compare.empty_title", lang)}
                    </span>
                  </div>
                ) : (
                  <div className="flex-1 min-h-0 flex flex-col overflow-hidden">
                    {isAnalyzingComparisons && (
                      <div
                        className="px-4 py-2 flex items-center gap-2 text-[11px] shrink-0"
                        style={{
                          color: "var(--ck-on-surface-muted)",
                          borderBottom: "1px solid var(--ck-outline-variant)",
                        }}
                      >
                        <Loader2
                          size={12}
                          className="animate-spin shrink-0"
                          style={{ color: "var(--ck-accent)" }}
                        />
                        <span className="truncate">{t("comparison.analyzing", lang)}</span>
                      </div>
                    )}
                    <ComparisonGroupsVirtualList
                      groups={activeComparisonGroups}
                      pendingById={pendingById}
                      activeComparisonGroupId={activeComparisonGroupId}
                      activeItemId={activeItemId}
                      hiddenItemIds={comparisonState.hiddenItemIds}
                      focusedItemId={comparisonState.focusedItemId}
                      lang={lang}
                      onSelectGroup={setActiveComparisonGroup}
                      onGroupContextMenu={openGroupContextMenu}
                      onToggleVisibility={(groupId, memberId, isActiveGroup) => {
                        if (!isActiveGroup) setActiveComparisonGroup(groupId);
                        toggleComparisonItemVisibility(memberId);
                      }}
                      onFocusMember={(groupId, memberId, isActiveGroup) => {
                        if (!isActiveGroup) setActiveComparisonGroup(groupId);
                        setFocusedComparisonItem(memberId);
                      }}
                    />
                  </div>
                )}
              </div>
            ) : (
              /* Virtualized Queue List (Image-Only Thumb Stream OR Hairline Compact Two-Line Rows) */
              <div
                ref={queueParentRef}
                className={`ck-quiet-scroll flex-1 overflow-y-auto ${isImageOnlyListMode ? "px-3.5 py-2.5" : ""}`}
              >
                <div
                  style={{
                    height: `${rowVirtualizer.getTotalSize() + 88}px`,
                    width: "100%",
                    position: "relative",
                  }}
                >
                  {rowVirtualizer.getVirtualItems().map((vRow) => {
                    const item = visibleItems[vRow.index];
                    if (!item) return null;
                    const isActive = item.id === activeItem?.id;
                    const isMultiSelected = selectedIds.length > 1 && selectedIdSet.has(item.id);
                    const isHighlighted = isActive || isMultiSelected;
                    const dDays = dormantDays(item.modifiedAt, item.lastOpenedAt);
                    const isDormant = dDays >= settings.dormantThresholdDays;

                    const subtitleText =
                      folderPendingBytes !== null
                        ? `${item.relativeBreadcrumb || item.parentName} · ${formatBytes(folderPendingBytes.get(item.parentPath) ?? item.sizeBytes)}`
                        : formatDormantDescription(item.modifiedAt, item.lastOpenedAt, lang);

                    if (isImageOnlyListMode) {
                      return (
                        <div
                          key={item.id}
                          style={{
                            position: "absolute",
                            top: 0,
                            left: 0,
                            width: "100%",
                            height: `${vRow.size}px`,
                            transform: `translateY(${vRow.start}px)`,
                            paddingBottom: "10px",
                          }}
                        >
                          <ImageOnlyThumbRow
                            item={item}
                            isSelected={isActive}
                            isMultiSelected={isMultiSelected}
                            onClick={(e) =>
                              selectItem(item.id, e.shiftKey, e.ctrlKey || e.metaKey)
                            }
                            onContextMenu={(e) => openFileContextMenu(e, item)}
                          />
                        </div>
                      );
                    }

                    return (
                      <div
                        key={item.id}
                        style={{
                          position: "absolute",
                          top: 0,
                          left: 0,
                          width: "100%",
                          height: `${vRow.size}px`,
                          transform: `translateY(${vRow.start}px)`,
                          borderBottom:
                            "1px solid color-mix(in srgb, var(--ck-outline-variant) 42%, transparent)",
                        }}
                      >
                        <div
                          role="button"
                          tabIndex={0}
                          onClick={(e) => selectItem(item.id, e.shiftKey, e.ctrlKey || e.metaKey)}
                          onKeyDown={(e) => {
                            if (e.key === " ") return;
                            if (e.key === "Enter") {
                              e.preventDefault();
                              selectItem(item.id, e.shiftKey, e.ctrlKey || e.metaKey);
                            }
                          }}
                          onContextMenu={(e) => openFileContextMenu(e, item)}
                          className="relative w-full h-full px-3.5 py-2.5 flex items-center gap-2.5 text-left cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                          style={{
                            background: isActive
                              ? "color-mix(in srgb, var(--ck-accent-container) 82%, transparent)"
                              : isMultiSelected
                                ? "color-mix(in srgb, var(--ck-accent-container) 48%, transparent)"
                                : undefined,
                          }}
                        >
                          {/* 1:1 macOS left 2.5px vertical cobalt active indicator pill */}
                          {isActive && (
                            <span
                              aria-hidden="true"
                              className="absolute left-0 top-2 bottom-2 w-[2.5px] rounded-r-full"
                              style={{ background: "var(--ck-accent)" }}
                            />
                          )}

                          {isMultiSelected && (
                            <CheckCircle2
                              size={14}
                              style={{ color: "var(--ck-accent)" }}
                              className="shrink-0"
                            />
                          )}

                          <FileFormatIconBadge
                            extension={item.extension}
                            category={item.category}
                            size="md"
                            isSelected={isHighlighted}
                          />

                          {isTrashView ? (
                            <>
                              <div className="min-w-0 flex-1">
                                <div
                                  className="text-[13px] truncate"
                                  style={{
                                    color: "var(--ck-on-surface)",
                                    fontWeight: isHighlighted ? 600 : 400,
                                  }}
                                >
                                  {item.name}
                                </div>
                                <div className="flex items-center gap-1.5 text-[11px] font-mono-ck mt-0.5 tabular-nums">
                                  <span
                                    className="font-semibold"
                                    style={{
                                      color: isHighlighted
                                        ? "var(--ck-on-accent-container)"
                                        : "var(--ck-on-surface-variant)",
                                    }}
                                  >
                                    {formatBytes(item.sizeBytes)}
                                  </span>
                                  <span style={{ color: "var(--ck-outline)" }}>·</span>
                                  <span
                                    className="truncate"
                                    style={{ color: "var(--ck-on-surface-muted)" }}
                                  >
                                    {formatDormantDescription(
                                      item.modifiedAt,
                                      item.lastOpenedAt,
                                      lang
                                    )}
                                  </span>
                                </div>
                              </div>

                              <button
                                type="button"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  void restoreTrashedItem(item.id);
                                }}
                                className="ck-pressable px-2.5 py-1 rounded-full text-[11px] font-semibold cursor-pointer shrink-0"
                                style={{
                                  background: "var(--ck-success-container)",
                                  color: "var(--ck-on-success-container)",
                                  border:
                                    "0.75px solid color-mix(in srgb, var(--ck-success) 32%, transparent)",
                                }}
                              >
                                {t("common.restore", lang)}
                              </button>
                            </>
                          ) : (
                            <div className="min-w-0 flex-1">
                              <div className="flex items-baseline justify-between gap-2">
                                <span
                                  className="text-[13px] truncate"
                                  style={{
                                    color: "var(--ck-on-surface)",
                                    fontWeight: isHighlighted ? 600 : 400,
                                  }}
                                >
                                  {item.name}
                                </span>
                                <span
                                  className="font-mono-ck text-[13px] font-semibold shrink-0 tabular-nums"
                                  style={{
                                    color: isHighlighted
                                      ? "var(--ck-on-accent-container)"
                                      : "var(--ck-on-surface)",
                                  }}
                                >
                                  {formatBytes(item.sizeBytes)}
                                </span>
                              </div>

                              {/* 1:1 macOS V2CompactFileRow serene single subtitle line — zero rainbow pill clutter */}
                              <div className="flex items-center justify-between gap-2 mt-0.5">
                                <span
                                  className="font-mono-ck text-[11px] truncate tabular-nums"
                                  style={{
                                    color: isHighlighted
                                      ? "color-mix(in srgb, var(--ck-on-accent-container) 85%, transparent)"
                                      : isDormant
                                        ? "var(--ck-warning)"
                                        : "var(--ck-on-surface-muted)",
                                  }}
                                >
                                  {subtitleText}
                                </span>
                                {item.groupId && (
                                  <span
                                    className="text-[11px] shrink-0"
                                    style={{
                                      color: isHighlighted
                                        ? "var(--ck-on-accent-container)"
                                        : "var(--ck-on-surface-muted)",
                                    }}
                                  >
                                    {t("queue.dup_badge", lang)}
                                  </span>
                                )}
                              </div>
                            </div>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}
          </aside>
        </>
      )}

      {/* ==================== RIGHT-CLICK CONTEXT MENU ==================== */}
      {contextMenu &&
        createPortal(
          <div
            onMouseDown={(e) => e.stopPropagation()}
            className="fixed z-[95] w-[236px] max-h-[calc(100vh-16px)] overflow-y-auto rounded-[12px] p-1.5 flex flex-col gap-0.5 text-[12px]"
            style={{
              left: contextMenu.x,
              top: contextMenu.y,
              background: "var(--ck-surface-container)",
              border: "1px solid var(--ck-outline)",
              boxShadow: "0 14px 34px rgba(0,0,0,0.18)",
            }}
          >
          {contextMenu.kind === "file" && contextMenu.item && (() => {
            const item = contextMenu.item!;
            const isPartOfMulti = selectedIds.length > 1 && selectedIds.includes(item.id);
            const batchTag = isPartOfMulti ? ` (${selectedIds.length})` : "";
            const ensureTarget = () => {
              if (!isPartOfMulti && activeItemId !== item.id) {
                selectItem(item.id, false, false);
              }
            };

            if (isTrashView) {
              return (
                <>
                  <button
                    type="button"
                    onClick={() => {
                      setContextMenu(null);
                      void restoreTrashedItem(item.id);
                    }}
                    className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                    style={{ color: "var(--ck-success)" }}
                  >
                    <RotateCcw size={13} />
                    <span className="font-medium">{t("common.restore", lang)}</span>
                  </button>
                  <div
                    className="h-[1px] my-0.5"
                    style={{ background: "var(--ck-outline-variant)" }}
                  />
                  <button
                    type="button"
                    onClick={() => {
                      setContextMenu(null);
                      void revealActiveInExplorer(item.path);
                    }}
                    className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                    style={{ color: "var(--ck-on-surface)" }}
                  >
                    <FolderOpen size={13} />
                    <span>{t("action.reveal_finder", lang)}</span>
                  </button>
                </>
              );
            }

            return (
              <>
                <button
                  type="button"
                  onClick={() => {
                    ensureTarget();
                    setContextMenu(null);
                    void trashSelectedOrCurrent();
                  }}
                  className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-danger-container)] cursor-pointer text-left font-medium"
                  style={{ color: "var(--ck-danger)" }}
                >
                  <Trash2 size={13} />
                  <span>
                    {t("action.trash", lang)}
                    {batchTag}
                  </span>
                </button>

                <button
                  type="button"
                  onClick={() => {
                    ensureTarget();
                    setContextMenu(null);
                    setArchivePopoverOpen(true);
                  }}
                  className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  <FolderInput size={13} style={{ color: "var(--ck-accent)" }} />
                  <span>
                    {t("action.archive", lang)}…{batchTag}
                  </span>
                </button>

                {lastArchiveName && (
                  <button
                    type="button"
                    onClick={() => {
                      ensureTarget();
                      setContextMenu(null);
                      void repeatLastArchive();
                    }}
                    className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                    style={{ color: "var(--ck-on-surface)" }}
                  >
                    <FolderInput size={13} style={{ color: "var(--ck-on-surface-variant)" }} />
                    <span className="truncate">
                      {tf("action.repeat_archive", [lastArchiveName], lang)}
                      {batchTag}
                    </span>
                  </button>
                )}

                {item.cloudStatus === "synced" && (
                  <button
                    type="button"
                    onClick={() => {
                      ensureTarget();
                      setContextMenu(null);
                      void evictActiveCloudFile();
                    }}
                    className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                    style={{ color: "var(--ck-accent)" }}
                  >
                    <CloudOff size={13} />
                    <span>{t("action.evict_cloud", lang)}</span>
                  </button>
                )}

                {!isPartOfMulti && (
                  <>
                    <div
                      className="h-[1px] my-0.5"
                      style={{ background: "var(--ck-outline-variant)" }}
                    />
                    <button
                      type="button"
                      onClick={() => {
                        ensureTarget();
                        setContextMenu(null);
                        setRenamingInline(true);
                      }}
                      className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      <Pencil size={13} />
                      <span>{t("action.rename", lang)}</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setContextMenu(null);
                        void openActiveInDefaultApp(item.path);
                      }}
                      className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      <ExternalLink size={13} />
                      <span>{t("action.open_default", lang)}</span>
                    </button>
                  </>
                )}

                <div
                  className="h-[1px] my-0.5"
                  style={{ background: "var(--ck-outline-variant)" }}
                />

                <button
                  type="button"
                  onClick={() => {
                    ensureTarget();
                    setContextMenu(null);
                    void copySelectedPaths();
                  }}
                  className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  <Copy size={13} />
                  <span>
                    {t("action.copy_files", lang)}
                    {batchTag}
                  </span>
                </button>

                <button
                  type="button"
                  onClick={() => {
                    setContextMenu(null);
                    void revealActiveInExplorer(item.path);
                  }}
                  className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  <FolderOpen size={13} />
                  <span>{t("action.reveal_finder", lang)}</span>
                </button>

                <div
                  className="h-[1px] my-0.5"
                  style={{ background: "var(--ck-outline-variant)" }}
                />

                <button
                  type="button"
                  onClick={() => {
                    setContextMenu(null);
                    void excludeParentFolder(item.parentPath);
                  }}
                  className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                  style={{ color: "var(--ck-on-surface-variant)" }}
                >
                  <EyeOff size={13} />
                  <span className="truncate">
                    {t("action.exclude_folder", lang)} ({item.parentName})
                  </span>
                </button>
              </>
            );
          })()}

          {contextMenu.kind === "group" && contextMenu.group && (() => {
            const g = contextMenu.group!;
            const kept = new Set(comparisonKeepIds[g.id] ?? [g.recommendedKeepId]);
            const toTrash = items.filter(
              (i) => i.status === "pending" && g.itemIds.includes(i.id) && !kept.has(i.id)
            );
            const trashBytes = toTrash.reduce((s, i) => s + i.sizeBytes, 0);
            return (
              <>
                {toTrash.length > 0 && (
                  <>
                    <button
                      type="button"
                      onClick={() => {
                        setContextMenu(null);
                        void commitComparisonGroupSplit(g.id);
                      }}
                      className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-danger-container)] cursor-pointer text-left font-medium"
                      style={{ color: "var(--ck-danger)" }}
                    >
                      <Trash2 size={13} />
                      <span className="truncate">
                        {tf("compare.clean_btn", [toTrash.length, formatBytes(trashBytes)], lang)}
                      </span>
                    </button>
                    <div
                      className="h-[1px] my-0.5"
                      style={{ background: "var(--ck-outline-variant)" }}
                    />
                  </>
                )}
                <button
                  type="button"
                  onClick={() => {
                    setContextMenu(null);
                    keepAllInComparisonGroup(g.id);
                  }}
                  className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  <CheckCircle2 size={13} />
                  <span>{t("compare.keep_all", lang)}</span>
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setContextMenu(null);
                    restoreRecommendedKeep(g.id);
                  }}
                  className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  <RotateCcw size={13} />
                  <span>{t("compare.restore_recommended", lang)}</span>
                </button>
              </>
            );
          })()}
        </div>,
        document.body
      )}

      {/* ==================== DRAG-AND-DROP FOLDER OVERLAY ==================== */}
      {isDropTargeted && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center pointer-events-none"
          style={{
            background: "color-mix(in srgb, var(--ck-accent-container) 68%, transparent)",
          }}
        >
          <div
            className="px-9 py-7 rounded-[20px] flex flex-col items-center gap-3"
            style={{
              background: "var(--ck-surface-container)",
              border: "2px dashed var(--ck-accent)",
              boxShadow: "0 16px 38px rgba(0,0,0,0.16)",
            }}
          >
            <FolderPlus size={38} style={{ color: "var(--ck-accent)" }} />
            <div className="text-[18px] font-semibold" style={{ color: "var(--ck-on-surface)" }}>
              {t("scope.drop_overlay_title", lang)}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
