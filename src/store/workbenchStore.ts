import { create } from "zustand";
import {
  DEFAULT_ENABLED_TYPES,
  type ComparisonGroup,
  type ComparisonGroupKind,
  type ComparisonUiState,
  type EnvironmentSnapshot,
  type FileItem,
  type PersistedSettings,
  type PreviewPayload,
  type RebindableAction,
  type RevertResult,
  type ScanFileType,
  type SidebarPool,
  type StageFlyState,
  type UndoActionType,
  type UndoTransaction,
} from "../types/peeksort";
import { tauriApi, isTauriRuntime } from "../services/tauriBridge";
import { rebindAction, DEFAULT_KEY_MAP, getDisplayKey } from "../keyboard/router";
import { formatBytes, localizeBackendError, t, tf } from "../i18n";

export interface ToastMessage {
  id: string;
  text: string;
  tone: "neutral" | "success" | "warning" | "danger";
  canUndo?: boolean;
}

export interface SliceTab {
  index: number; // 0 = All, 1..9 = active file types / custom
  id: string;
  labelKey: string;
  fileType?: ScanFileType;
  isCustom?: boolean;
  count: number;
  bytes: number;
}

export interface ExtensionFacet {
  ext: string;
  count: number;
}

export type StageSignalKind =
  | "prev"
  | "next"
  | "prevFast"
  | "nextFast"
  | "primary"
  | "zoomIn"
  | "zoomOut"
  | "resetZoom";

export interface StageSignal {
  seq: number;
  kind: StageSignalKind;
}

export type ArchiveSignalKind =
  | "up"
  | "down"
  | "parent"
  | "child"
  | "newFolder"
  | "focusSearch"
  | "confirm"
  | "quickSlot";

export interface ArchiveSignal {
  seq: number;
  kind: ArchiveSignalKind;
  slot?: number;
}

export const DEFAULT_SETTINGS: PersistedSettings = {
  appearanceMode: "light",
  languageCode: "system",
  minSizeMb: 0,
  dormantThresholdDays: 30,
  scanMode: "preset",
  fullScanIncludeIm: false,
  fullScanIncludeExternalVolumes: true,
  fullScanIncludeCloudDrives: false,
  warnBeforeTrashingCloudFiles: true,
  enabledHotSpotIds: ["downloads", "desktop"],
  customScanRootPaths: [],
  activeCustomFolderPaths: [],
  excludedPatterns: ["Projects", ".git", "node_modules"],
  enabledScanTypes: [...DEFAULT_ENABLED_TYPES],
  customScanExtensions: [],
  keyBindings: { map: { ...DEFAULT_KEY_MAP } },
  hasCompletedOnboarding: false,
  recentArchivePaths: [],
  pinnedArchivePaths: [],
  leftSidebarWidth: 276,
  rightListWidth: 340,
  isLeftSidebarCollapsed: false,
  isRightListCollapsed: false,
  sortOrder: "sizeDesc",
};

const DEFAULT_COMPARISON_STATE: ComparisonUiState = {
  layout: "columns",
  scaleFactor: 1.0,
  columnWeights: {},
  gridRowHeight: 460,
  isCanvasExpanded: false,
  focusedItemId: null,
  hiddenItemIds: [],
  syncImageZoom: false,
  docTextMode: false,
  syncPdfPage: false,
  sharedPdfPageIndex: 0,
  lightboxItemId: null,
  isScalePopoverOpen: false,
};

const MAX_PREVIEW_CACHE_ITEMS = 24;
const ZOOM_STOPS = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0];

interface PendingCloudAction {
  items: FileItem[];
  actionType: UndoActionType;
  comparisonGroupId?: string;
}

export interface WorkbenchState {
  initialized: boolean;
  environment: EnvironmentSnapshot | null;
  settings: PersistedSettings;

  // Scan & data
  items: FileItem[];
  groups: ComparisonGroup[];
  totalScannedBytes: number;
  lastScanDurationMs: number;
  unreadableRoots: string[];
  isScanning: boolean;
  isAnalyzingComparisons: boolean;
  scanProgress: {
    scannedItems: number;
    scannedBytes: number;
    currentRootName: string;
    latestFileName: string;
    recentTrail: string[];
  } | null;
  scanSourceTitle: string;

  // Navigation & filtering
  activePool: SidebarPool;
  isSimilarClusterEnabled: boolean;
  similarKindFilter: "all" | ComparisonGroupKind;
  activeItemId: string | null;
  selectedIds: string[];
  selectionAnchorId: string | null;
  searchQuery: string;
  extensionFilters: string[];
  /** Backwards-compatible single extension alias (first active extension filter or null) */
  extensionFilter: string | null;
  screenshotOnlyFilter: boolean;
  tagFilter: string | null;
  isSearchFocused: boolean;
  searchFocusSeq: number;
  searchBlurSeq: number;

  // Preview LRU cache (max 24) & stage animation/signals
  previewCache: Record<string, PreviewPayload>;
  previewCacheOrder: string[];
  previewLoadingPath: string | null;
  stageZoom: number;
  stageSignal: StageSignal;
  archiveSignal: ArchiveSignal;
  stageFlyState: StageFlyState;
  activeDockPressKey: string | null;
  isPerformingBatchDiskAction: boolean;

  // Comparison stage (full macOS parity)
  activeComparisonGroupId: string | null;
  comparisonKeepIds: Record<string, string[]>;
  comparisonLayout: "columns" | "grid";
  comparisonState: ComparisonUiState;
  comparisonSharedPdfMaxPages: number;

  // Action history & liquid tank
  history: UndoTransaction[];
  freedBytes: number;
  tankSurgeSeq: number;
  lastFreedDeltaBytes: number;

  // Modals, popovers, rebind & overlays
  isSettingsOpen: boolean;
  settingsTab: "shortcuts" | "scan" | "types" | "safety" | "appearance";
  isRebindingKey: boolean;
  activeRebindAction: RebindableAction;
  isArchivePopoverOpen: boolean;
  isScopePopoverOpen: boolean;
  isTypeFilterPopoverOpen: boolean;
  isEmptyTrashSheetOpen: boolean;
  isHelpOverlayOpen: boolean;
  isOnboardingOverlayOpen: boolean;
  isRenamingInline: boolean;
  pendingCloudTrashItems: FileItem[] | null;
  pendingCloudAction: PendingCloudAction | null;
  dontWarnCloudChecked: boolean;
  openLocalOverlayCount: number;
  closeLocalOverlaysToken: number;
  toast: ToastMessage | null;
  isToastHovered: boolean;

  // Onboarding interactive demo
  onboardingSampleIndex: number;
  onboardingFlyDirection: number;
  onboardingVerdict: string;
  onboardingPressedKey: string | null;
  onboardingToastKey: string | null;
  onboardingToastTone: "danger" | "success" | "neutral";
  onboardingLastDismissed: { sampleIndex: number; direction: number } | null;
  onboardingUserInteracted: boolean;

  // Lifecycle & Settings
  bootstrap: () => Promise<void>;
  refreshEnvironment: () => Promise<void>;
  updateSettings: (patch: Partial<PersistedSettings>, rescan?: boolean) => Promise<void>;
  resetAllSettingsToDefault: () => Promise<void>;
  rebindShortcut: (action: RebindableAction, newKey: string) => Promise<void>;
  resetShortcuts: () => Promise<void>;
  setRebindingKey: (rebinding: boolean) => void;
  setActiveRebindAction: (action: RebindableAction) => void;
  triggerScan: () => Promise<void>;
  triggerFullDiskScan: () => Promise<void>;
  cancelScan: () => Promise<void>;
  refreshComparisons: () => Promise<void>;
  pickCustomFolders: () => Promise<void>;
  addScanRootsFromDrop: (paths: string[]) => Promise<void>;
  removeCustomScanRoot: (path: string) => Promise<void>;
  pickExcludeFolders: () => Promise<void>;
  excludeParentFolder: (parentPath: string) => Promise<void>;

  // Selection, Pool & Filtering
  setActivePool: (pool: SidebarPool) => void;
  toggleSimilarCluster: (enabled?: boolean) => void;
  setSimilarKindFilter: (filter: "all" | ComparisonGroupKind) => void;
  selectItem: (id: string, extend?: boolean, toggle?: boolean, deferPreview?: boolean) => void;
  stepSelection: (delta: number, extend?: boolean, deferPreview?: boolean) => void;
  selectAllVisible: () => void;
  clearMultiSelection: () => void;
  setSearchQuery: (q: string) => void;
  setExtensionFilter: (ext: string | null) => void;
  toggleExtensionFilter: (ext: string) => void;
  clearExtensionFilters: () => void;
  clearAllRightFilters: () => void;
  toggleScreenshotOnly: () => void;
  setTagFilter: (tag: string | null) => void;
  requestSearchFocus: () => void;
  setSearchFocused: (v: boolean) => void;

  // Preview, Stage & Archive signals
  loadPreviewForItem: (item: FileItem) => Promise<void>;
  loadComparisonPreviews: (items: FileItem[]) => Promise<void>;
  emitStageSignal: (kind: StageSignalKind) => void;
  emitArchiveSignal: (kind: ArchiveSignalKind, slot?: number) => void;
  setStageZoom: (z: number) => void;
  flashDockKey: (key: string) => void;

  // File decisions (D / M / Shift+M / Z / F2 / Evict / Download / Tags / Restore)
  trashSelectedOrCurrent: (bypassCloudWarning?: boolean) => Promise<void>;
  confirmCloudTrash: (dontWarnAgain: boolean) => Promise<void>;
  archiveToDirectory: (destDir: string) => Promise<void>;
  repeatLastArchive: () => Promise<void>;
  togglePinArchivePath: (path: string) => Promise<void>;
  renameActiveItem: (newName: string) => Promise<boolean>;
  undoLast: () => Promise<void>;
  revertTransaction: (txId: string) => Promise<void>;
  restoreTrashedItem: (itemId: string) => Promise<void>;
  emptyPeekSortTrash: () => Promise<void>;
  evictActiveCloudFile: () => Promise<void>;
  evictPendingCloudItems: () => Promise<void>;
  downloadActiveCloudFile: () => Promise<void>;
  toggleActiveFileTag: (tag: string) => Promise<void>;
  copySelectedPaths: () => Promise<void>;
  openActiveInDefaultApp: (pathOverride?: string) => Promise<void>;
  revealActiveInExplorer: (pathOverride?: string) => Promise<void>;
  revealPathInExplorer: (path: string) => Promise<void>;

  // Comparison stage (full parity)
  setActiveComparisonGroup: (id: string | null) => void;
  stepComparisonGroup: (delta: number) => void;
  toggleComparisonKeep: (groupId: string, itemId: string) => void;
  keepAllInComparisonGroup: (groupId: string) => void;
  restoreRecommendedKeep: (groupId: string) => void;
  setComparisonLayout: (layout: "columns" | "grid") => void;
  setComparisonScale: (scale: number) => void;
  adjustComparisonScale: (delta: number) => void;
  setComparisonColumnWeights: (
    leftId: string,
    leftWeight: number,
    rightId: string,
    rightWeight: number
  ) => void;
  resetComparisonColumnWeights: () => void;
  setComparisonGridRowHeight: (height: number) => void;
  resetComparisonSizes: () => void;
  toggleComparisonCanvasExpanded: () => void;
  setFocusedComparisonItem: (itemId: string | null) => void;
  stepFocusedComparisonItem: (delta: number) => void;
  toggleComparisonItemVisibility: (itemId: string) => void;
  showAllComparisonItems: () => void;
  toggleComparisonSyncImageZoom: () => void;
  toggleComparisonDocTextMode: () => void;
  toggleComparisonSyncPdfPage: () => void;
  stepComparisonSharedPdfPage: (delta: number) => void;
  reportComparisonPdfPageCount: (pages: number) => void;
  setComparisonLightboxItem: (itemId: string | null) => void;
  setComparisonScalePopoverOpen: (open: boolean) => void;
  trashSingleComparisonItem: (itemId: string) => Promise<void>;
  trashAllExactDuplicatesKeepRecommended: () => Promise<void>;
  commitComparisonGroupSplit: (groupId?: string) => Promise<void>;

  // Overlays, Toast & Onboarding
  setSettingsOpen: (open: boolean, tab?: WorkbenchState["settingsTab"]) => void;
  setArchivePopoverOpen: (open: boolean) => void;
  setScopePopoverOpen: (open: boolean) => void;
  setTypeFilterPopoverOpen: (open: boolean) => void;
  setEmptyTrashSheetOpen: (open: boolean) => void;
  setHelpOverlayOpen: (open: boolean) => void;
  setRenamingInline: (open: boolean) => void;
  setDontWarnCloudChecked: (checked: boolean) => void;
  registerLocalOverlay: () => () => void;
  dismissTopOverlay: () => void;
  showToast: (text: string, tone?: ToastMessage["tone"], canUndo?: boolean) => void;
  setToastHovered: (hovering: boolean) => void;
  onboardingDemoAction: (kind: "trash" | "move" | "undo" | "next", isAutoDemo?: boolean) => void;
  openOnboardingOverlay: () => void;
  closeOnboardingOverlay: () => void;
  completeOnboarding: () => Promise<void>;
}

let toastTimer: number | null = null;
let dockFlashTimer: number | null = null;
let stageFlyTimer: number | null = null;
let onboardingDemoTimer: number | null = null;
let onboardingToastTimer: number | null = null;
let onboardingKeyTimer: number | null = null;
let deferredPreviewTimer: number | null = null;
let prefetchTimer: number | null = null;
let scanProgressTimer: number | null = null;
let pendingScanProgress: WorkbenchState["scanProgress"] = null;
let activeScanSeq = 0;
let comparisonRequestSeq = 0;
let previewRequestSeq = 0;
let previewCacheEpoch = 0;
let preExpandLeftCollapsed = false;
let preExpandRightCollapsed = false;
let bootstrapPromise: Promise<void> | null = null;
let unlistenScanProgress: (() => void) | null = null;
const inFlightPreviewPromises = new Map<string, Promise<PreviewPayload>>();

const NAME_COLLATOR = new Intl.Collator(undefined, { sensitivity: "base" });

function clearPendingScanProgressFlush() {
  pendingScanProgress = null;
  if (scanProgressTimer !== null) {
    window.clearTimeout(scanProgressTimer);
    scanProgressTimer = null;
  }
}

function clearDeferredPreviewTimers() {
  if (deferredPreviewTimer !== null) {
    window.clearTimeout(deferredPreviewTimer);
    deferredPreviewTimer = null;
  }
  if (prefetchTimer !== null) {
    window.clearTimeout(prefetchTimer);
    prefetchTimer = null;
  }
}

function scheduleStageFlyIdle(
  get: () => WorkbenchState,
  set: (partial: Partial<WorkbenchState>) => void
) {
  if (stageFlyTimer !== null) window.clearTimeout(stageFlyTimer);
  stageFlyTimer = window.setTimeout(() => {
    stageFlyTimer = null;
    if (get().stageFlyState === "poppingIn") set({ stageFlyState: "idle" });
  }, 210);
}

async function releasePreviewHandlesBeforeDiskOp(minYieldMs = 40): Promise<void> {
  const detachPromise = isTauriRuntime()
    ? tauriApi.detachSystemPreview().catch(() => {})
    : Promise.resolve();
  await Promise.all([detachPromise, sleep(minYieldMs)]);
}

function normalizePathKey(p: string): string {
  const replaced = p.trim().replace(/\\/g, "/");
  if (/^[a-zA-Z]:\/?$/.test(replaced)) {
    return `${replaced[0].toLowerCase()}:/`;
  }
  return replaced.replace(/\/+$/, "").toLowerCase();
}

function extractPathMeta(fullPath: string): {
  name: string;
  extension: string;
  parentPath: string;
  parentName: string;
} {
  const trimmed = fullPath.replace(/[\\/]+$/, "");
  const lastSep = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  const name = lastSep >= 0 ? trimmed.slice(lastSep + 1) : trimmed;
  const dotIdx = name.lastIndexOf(".");
  const extension = dotIdx > 0 ? name.slice(dotIdx + 1).toLowerCase() : "";
  let parentPath = lastSep >= 0 ? trimmed.slice(0, lastSep) : "";
  if (/^[a-zA-Z]:$/.test(parentPath)) {
    parentPath = `${parentPath}\\`;
  } else if (lastSep === 0 && trimmed.startsWith("/")) {
    parentPath = "/";
  } else if (lastSep === 1 && trimmed.startsWith("\\\\")) {
    parentPath = trimmed;
  }
  const parentName =
    parentPath.split(/[\\/]/).filter(Boolean).pop() ?? parentPath;
  return { name, extension, parentPath, parentName };
}

function abbreviateHomePattern(rawPath: string, homeDir: string): string {
  if (!homeDir) return rawPath;
  const normHome = homeDir.replace(/\\/g, "/").replace(/\/+$/, "");
  if (!normHome) return rawPath;
  const normRaw = rawPath.replace(/\\/g, "/");
  const lowerRaw = normRaw.toLowerCase();
  const lowerHome = normHome.toLowerCase();
  if (lowerRaw === lowerHome) return "~";
  if (lowerRaw.startsWith(lowerHome) && normRaw[normHome.length] === "/") {
    const rest = normRaw.slice(normHome.length + 1).replace(/^\/+/, "");
    return rest ? `~/${rest}` : "~";
  }
  return rawPath;
}

function reconcileSelection(
  nextState: WorkbenchState
): Pick<WorkbenchState, "activeItemId" | "selectedIds" | "selectionAnchorId"> {
  const visible = getVisibleQueueItems(nextState);
  const visibleSet = new Set(visible.map((i) => i.id));
  const nextActiveId =
    nextState.activeItemId && visibleSet.has(nextState.activeItemId)
      ? nextState.activeItemId
      : (visible[0]?.id ?? null);
  let nextSelected = nextState.selectedIds.filter((id) => visibleSet.has(id));
  if (nextSelected.length === 0 && nextActiveId) {
    nextSelected = [nextActiveId];
  }
  const nextAnchor =
    nextState.selectionAnchorId && visibleSet.has(nextState.selectionAnchorId)
      ? nextState.selectionAnchorId
      : nextActiveId;
  return {
    activeItemId: nextActiveId,
    selectedIds: nextSelected,
    selectionAnchorId: nextAnchor,
  };
}

function reconcileSelectionAndPreview(
  get: () => WorkbenchState,
  set: (partial: Partial<WorkbenchState>) => void,
  prevActiveId: string | null
) {
  const state = get();
  const reconciled = reconcileSelection(state);
  const changed = reconciled.activeItemId !== prevActiveId;
  set({
    ...reconciled,
    ...(changed ? { stageZoom: 1 } : {}),
  });
  if (changed && reconciled.activeItemId && state.activePool.kind !== "comparison") {
    const nextItem = get().items.find((i) => i.id === reconciled.activeItemId);
    if (nextItem) {
      void get().loadPreviewForItem(nextItem);
    }
  }
}

function catToScanType(cat: FileItem["category"]): ScanFileType {
  if (cat === "image") return "images";
  if (cat === "video") return "videos";
  if (cat === "audio") return "audio";
  if (cat === "document" || cat === "spreadsheet") return "documents";
  if (cat === "archive") return "archives";
  if (cat === "installer") return "installers";
  if (cat === "design") return "design";
  if (cat === "plainText") return "plainText";
  return "other";
}

function computeScanSourceTitle(
  settings: PersistedSettings,
  env: EnvironmentSnapshot | null
): string {
  const lang = settings.languageCode;
  if (settings.scanMode === "fullDisk") {
    const extCount = settings.fullScanIncludeExternalVolumes
      ? env?.externalVolumes.length ?? 0
      : 0;
    return extCount > 0
      ? `${t("menu.full_scan", lang)} · +${extCount}`
      : t("menu.full_scan", lang);
  }
  if (settings.scanMode === "allPresets") return t("scope.all_presets", lang);
  if (settings.scanMode === "customFolder" && settings.activeCustomFolderPaths.length > 0) {
    const first = settings.activeCustomFolderPaths[0];
    const name = first.split(/[\\/]/).filter(Boolean).pop() ?? first;
    return settings.activeCustomFolderPaths.length > 1
      ? tf("folder.im_more", [name, settings.activeCustomFolderPaths.length - 1], lang)
      : name;
  }
  const names = settings.enabledHotSpotIds
    .map((id) => {
      const preset = env?.presets.find((p) => p.id === id);
      return preset ? t(preset.titleKey, lang) : id;
    })
    .filter(Boolean);
  if (names.length === 0) return t("folder.downloads", lang);
  if (names.length <= 2) return names.join(" · ");
  return tf("folder.im_more", [names[0], names.length - 1], lang);
}

/** Insert into 24-item LRU preview cache (1:1 with macOS PreviewEngine). */
function putLruPreview(
  cache: Record<string, PreviewPayload>,
  order: string[],
  path: string,
  payload: PreviewPayload
): { previewCache: Record<string, PreviewPayload>; previewCacheOrder: string[] } {
  const nextOrder = [...order.filter((p) => p !== path), path];
  const nextCache = { ...cache, [path]: payload };
  while (nextOrder.length > MAX_PREVIEW_CACHE_ITEMS) {
    const evicted = nextOrder.shift();
    if (evicted && evicted !== path) {
      delete nextCache[evicted];
    }
  }
  return { previewCache: nextCache, previewCacheOrder: nextOrder };
}

/** Memoized caches for expensive O(N) / O(N log N) derived queue computations. */
let cachedSliceTabsArgs: {
  items: FileItem[];
  minSizeMb: number;
  enabledScanTypes: ScanFileType[];
  customScanExtensions: string[];
  result: SliceTab[];
} | null = null;

const cachedCompGroupsByFilter = new Map<
  string,
  { items: FileItem[]; groups: ComparisonGroup[]; result: ComparisonGroup[] }
>();

let cachedBaseQueueArgs: {
  items: FileItem[];
  groups: ComparisonGroup[];
  poolKind: SidebarPool["kind"];
  poolSliceIndex: number;
  poolFilter: string;
  similarKindFilter: string;
  minSizeMb: number;
  enabledScanTypes: ScanFileType[];
  customScanExtensions: string[];
  searchQuery: string;
  screenshotOnlyFilter: boolean;
  tagFilter: string | null;
  result: FileItem[];
} | null = null;

let cachedExtFacetsArgs: {
  base: FileItem[];
  result: ExtensionFacet[];
} | null = null;

let cachedVisibleQueueArgs: {
  base: FileItem[];
  extensionFilters: string[];
  sortOrder: PersistedSettings["sortOrder"];
  result: FileItem[];
} | null = null;

/** Return comparison groups that currently have >=2 pending items with live reclaimableBytes. */
export function getActiveComparisonGroups(
  state: Pick<WorkbenchState, "items" | "groups" | "activePool" | "similarKindFilter">
): ComparisonGroup[] {
  const filter =
    state.activePool.kind === "comparison"
      ? state.activePool.filter
      : state.similarKindFilter;
  const cached = cachedCompGroupsByFilter.get(filter);
  if (cached && cached.items === state.items && cached.groups === state.groups) {
    return cached.result;
  }

  const pendingMap = new Map<string, FileItem>();
  for (let i = 0; i < state.items.length; i++) {
    const it = state.items[i];
    if (it.status === "pending") pendingMap.set(it.id, it);
  }
  const out: ComparisonGroup[] = [];
  for (let i = 0; i < state.groups.length; i++) {
    const g = state.groups[i];
    if (filter !== "all" && g.kind !== filter) continue;
    const liveItems: FileItem[] = [];
    for (let j = 0; j < g.itemIds.length; j++) {
      const found = pendingMap.get(g.itemIds[j]);
      if (found) liveItems.push(found);
    }
    if (liveItems.length < 2) continue;
    const keepId = pendingMap.has(g.recommendedKeepId)
      ? g.recommendedKeepId
      : liveItems[0].id;
    let reclaimableBytes = 0;
    for (let j = 0; j < liveItems.length; j++) {
      if (liveItems[j].id !== keepId) reclaimableBytes += liveItems[j].sizeBytes;
    }
    out.push({
      ...g,
      recommendedKeepId: keepId,
      reclaimableBytes,
    });
  }
  if (cachedCompGroupsByFilter.size > 6) {
    cachedCompGroupsByFilter.clear();
  }
  cachedCompGroupsByFilter.set(filter, {
    items: state.items,
    groups: state.groups,
    result: out,
  });
  return out;
}

export function buildSliceTabs(items: FileItem[], settings: PersistedSettings): SliceTab[] {
  if (
    cachedSliceTabsArgs &&
    cachedSliceTabsArgs.items === items &&
    cachedSliceTabsArgs.minSizeMb === settings.minSizeMb &&
    cachedSliceTabsArgs.enabledScanTypes === settings.enabledScanTypes &&
    cachedSliceTabsArgs.customScanExtensions === settings.customScanExtensions
  ) {
    return cachedSliceTabsArgs.result;
  }

  const minBytes = Math.max(0, settings.minSizeMb) * 1024 * 1024;
  const activeTypes = settings.enabledScanTypes.slice(0, 9);
  const typeCounts = new Map<ScanFileType, { count: number; bytes: number }>();
  for (const ft of activeTypes) {
    typeCounts.set(ft, { count: 0, bytes: 0 });
  }
  const hasCustomTab = settings.customScanExtensions.length > 0 && activeTypes.length < 9;
  const customExtSet = hasCustomTab
    ? new Set(settings.customScanExtensions.map((e) => e.replace(/^\./, "").toLowerCase()))
    : null;

  let totalCount = 0;
  let totalBytes = 0;
  let customCount = 0;
  let customBytes = 0;

  for (let i = 0; i < items.length; i++) {
    const it = items[i];
    if (it.status !== "pending" || it.sizeBytes < minBytes) continue;
    totalCount++;
    totalBytes += it.sizeBytes;
    const bucket = typeCounts.get(catToScanType(it.category));
    if (bucket) {
      bucket.count++;
      bucket.bytes += it.sizeBytes;
    }
    if (customExtSet && customExtSet.has(it.extension.toLowerCase())) {
      customCount++;
      customBytes += it.sizeBytes;
    }
  }

  const tabs: SliceTab[] = [
    {
      index: 0,
      id: "all",
      labelKey: "slice.all",
      count: totalCount,
      bytes: totalBytes,
    },
  ];

  let idx = 1;
  for (const ft of activeTypes) {
    const bucket = typeCounts.get(ft)!;
    tabs.push({
      index: idx++,
      id: ft,
      labelKey: `type.${ft}`,
      fileType: ft,
      count: bucket.count,
      bytes: bucket.bytes,
    });
  }

  if (hasCustomTab) {
    tabs.push({
      index: idx,
      id: "custom",
      labelKey: "slice.custom",
      isCustom: true,
      count: customCount,
      bytes: customBytes,
    });
  }

  cachedSliceTabsArgs = {
    items,
    minSizeMb: settings.minSizeMb,
    enabledScanTypes: settings.enabledScanTypes,
    customScanExtensions: settings.customScanExtensions,
    result: tabs,
  };
  return tabs;
}

export type QueueSelectorInput = Pick<
  WorkbenchState,
  | "items"
  | "groups"
  | "activePool"
  | "similarKindFilter"
  | "settings"
  | "searchQuery"
  | "extensionFilters"
  | "screenshotOnlyFilter"
  | "tagFilter"
>;

/** Base items matching pool + search + screenshot + tag (BEFORE extension filter, so extension facets stay visible!). */
function getBaseQueueItemsBeforeExtension(state: QueueSelectorInput): FileItem[] {
  const { items, groups, activePool, similarKindFilter, settings, searchQuery, screenshotOnlyFilter, tagFilter } = state;
  const poolKind = activePool.kind;
  const poolSliceIndex = activePool.kind === "slice" ? activePool.sliceIndex : -1;
  const poolFilter = activePool.kind === "comparison" ? activePool.filter : "";

  if (
    cachedBaseQueueArgs &&
    cachedBaseQueueArgs.items === items &&
    cachedBaseQueueArgs.groups === groups &&
    cachedBaseQueueArgs.poolKind === poolKind &&
    cachedBaseQueueArgs.poolSliceIndex === poolSliceIndex &&
    cachedBaseQueueArgs.poolFilter === poolFilter &&
    cachedBaseQueueArgs.similarKindFilter === similarKindFilter &&
    cachedBaseQueueArgs.minSizeMb === settings.minSizeMb &&
    cachedBaseQueueArgs.enabledScanTypes === settings.enabledScanTypes &&
    cachedBaseQueueArgs.customScanExtensions === settings.customScanExtensions &&
    cachedBaseQueueArgs.searchQuery === searchQuery &&
    cachedBaseQueueArgs.screenshotOnlyFilter === screenshotOnlyFilter &&
    cachedBaseQueueArgs.tagFilter === tagFilter
  ) {
    return cachedBaseQueueArgs.result;
  }

  const minBytes = Math.max(0, settings.minSizeMb) * 1024 * 1024;
  let list: FileItem[] = [];

  if (activePool.kind === "trash") {
    for (let i = 0; i < items.length; i++) {
      if (items[i].status === "trashed") list.push(items[i]);
    }
  } else if (activePool.kind === "comparison") {
    const activeGroups = getActiveComparisonGroups(state);
    const groupIds = new Set(activeGroups.map((g) => g.id));
    for (let i = 0; i < items.length; i++) {
      const it = items[i];
      if (it.status === "pending" && it.sizeBytes >= minBytes && it.groupId && groupIds.has(it.groupId)) {
        list.push(it);
      }
    }
  } else {
    // O(1) slice resolution without recomputing all 10 slice counts
    const activeTypes = settings.enabledScanTypes.slice(0, 9);
    const sliceIdx = activePool.sliceIndex;
    let targetFileType: ScanFileType | null = null;
    let customExtSet: Set<string> | null = null;

    if (sliceIdx >= 1 && sliceIdx <= activeTypes.length) {
      targetFileType = activeTypes[sliceIdx - 1];
    } else if (
      sliceIdx === activeTypes.length + 1 &&
      sliceIdx <= 9 &&
      settings.customScanExtensions.length > 0
    ) {
      customExtSet = new Set(
        settings.customScanExtensions.map((e) => e.replace(/^\./, "").toLowerCase())
      );
    }

    for (let i = 0; i < items.length; i++) {
      const it = items[i];
      if (it.status !== "pending" || it.sizeBytes < minBytes) continue;
      if (targetFileType !== null) {
        if (catToScanType(it.category) !== targetFileType) continue;
      } else if (customExtSet !== null) {
        if (!customExtSet.has(it.extension.toLowerCase())) continue;
      }
      list.push(it);
    }
  }

  const trimmedQuery = searchQuery.trim();
  if (trimmedQuery) {
    const q = trimmedQuery.toLowerCase();
    list = list.filter(
      (i) =>
        i.name.toLowerCase().includes(q) ||
        i.parentName.toLowerCase().includes(q) ||
        i.parentPath.toLowerCase().includes(q) ||
        (i.relativeBreadcrumb?.toLowerCase().includes(q) ?? false) ||
        i.extension.toLowerCase().includes(q) ||
        (i.downloadOrigin?.toLowerCase().includes(q) ?? false)
    );
  }
  if (screenshotOnlyFilter) {
    list = list.filter((i) => i.isScreenshot);
  }
  if (tagFilter) {
    list = list.filter((i) => i.tags.includes(tagFilter));
  }

  cachedBaseQueueArgs = {
    items,
    groups,
    poolKind,
    poolSliceIndex,
    poolFilter,
    similarKindFilter,
    minSizeMb: settings.minSizeMb,
    enabledScanTypes: settings.enabledScanTypes,
    customScanExtensions: settings.customScanExtensions,
    searchQuery,
    screenshotOnlyFilter,
    tagFilter,
    result: list,
  };
  return list;
}

/** Extension counts for the current pool (computed BEFORE applying extension filter so pills don't vanish!). */
export function getAvailableExtensionFacets(state: QueueSelectorInput): ExtensionFacet[] {
  const base = getBaseQueueItemsBeforeExtension(state);
  if (cachedExtFacetsArgs && cachedExtFacetsArgs.base === base) {
    return cachedExtFacetsArgs.result;
  }
  const counts = new Map<string, number>();
  for (let i = 0; i < base.length; i++) {
    const ext = (base[i].extension || "").toLowerCase();
    counts.set(ext, (counts.get(ext) ?? 0) + 1);
  }
  const result = Array.from(counts.entries())
    .map(([ext, count]) => ({ ext, count }))
    .sort((a, b) => (b.count !== a.count ? b.count - a.count : NAME_COLLATOR.compare(a.ext, b.ext)));
  cachedExtFacetsArgs = { base, result };
  return result;
}

export function getVisibleQueueItems(state: QueueSelectorInput): FileItem[] {
  const base = getBaseQueueItemsBeforeExtension(state);
  const { extensionFilters, settings } = state;

  if (
    cachedVisibleQueueArgs &&
    cachedVisibleQueueArgs.base === base &&
    cachedVisibleQueueArgs.extensionFilters === extensionFilters &&
    cachedVisibleQueueArgs.sortOrder === settings.sortOrder
  ) {
    return cachedVisibleQueueArgs.result;
  }

  let list = base;
  if (extensionFilters.length > 0) {
    const allowed = new Set(extensionFilters.map((e) => e.toLowerCase()));
    list = base.filter((i) => allowed.has((i.extension || "").toLowerCase()));
  }

  const sorted = [...list];
  switch (settings.sortOrder) {
    case "folderSizeDesc": {
      const folderTotals = new Map<string, number>();
      for (let i = 0; i < sorted.length; i++) {
        const it = sorted[i];
        folderTotals.set(it.parentPath, (folderTotals.get(it.parentPath) ?? 0) + it.sizeBytes);
      }
      sorted.sort((a, b) => {
        const fa = folderTotals.get(a.parentPath) ?? 0;
        const fb = folderTotals.get(b.parentPath) ?? 0;
        if (fa !== fb) return fb - fa;
        if (a.parentPath !== b.parentPath) return NAME_COLLATOR.compare(a.parentPath, b.parentPath);
        return b.sizeBytes - a.sizeBytes;
      });
      break;
    }
    case "folderAsc":
      sorted.sort((a, b) => {
        const cmp = NAME_COLLATOR.compare(
          a.relativeBreadcrumb || a.parentPath,
          b.relativeBreadcrumb || b.parentPath
        );
        return cmp !== 0 ? cmp : b.sizeBytes - a.sizeBytes;
      });
      break;
    case "sizeAsc":
      sorted.sort((a, b) => a.sizeBytes - b.sizeBytes);
      break;
    case "dateDesc":
      sorted.sort((a, b) => b.modifiedAt - a.modifiedAt);
      break;
    case "dateAsc":
      sorted.sort((a, b) => a.modifiedAt - b.modifiedAt);
      break;
    case "nameAsc":
      sorted.sort((a, b) => NAME_COLLATOR.compare(a.name, b.name));
      break;
    case "dormantDesc":
      sorted.sort((a, b) => {
        const aRef = Math.max(a.modifiedAt, a.lastOpenedAt ?? 0);
        const bRef = Math.max(b.modifiedAt, b.lastOpenedAt ?? 0);
        return aRef - bRef;
      });
      break;
    case "sizeDesc":
    default:
      sorted.sort((a, b) => b.sizeBytes - a.sizeBytes);
      break;
  }

  cachedVisibleQueueArgs = {
    base,
    extensionFilters,
    sortOrder: settings.sortOrder,
    result: sorted,
  };
  return sorted;
}

function scheduleToastTimer(
  id: string,
  delayMs: number,
  get: () => WorkbenchState,
  set: (partial: Partial<WorkbenchState>) => void
) {
  if (toastTimer) window.clearTimeout(toastTimer);
  if (get().isToastHovered) return;
  toastTimer = window.setTimeout(() => {
    if (!get().isToastHovered && get().toast?.id === id) {
      set({ toast: null });
    }
  }, delayMs);
}

export const useWorkbenchStore = create<WorkbenchState>((set, get) => ({
  initialized: false,
  environment: null,
  settings: DEFAULT_SETTINGS,

  items: [],
  groups: [],
  totalScannedBytes: 0,
  lastScanDurationMs: 0,
  unreadableRoots: [],
  isScanning: false,
  isAnalyzingComparisons: false,
  scanProgress: null,
  scanSourceTitle: t("folder.downloads", "system"),

  activePool: { kind: "slice", sliceIndex: 0 },
  isSimilarClusterEnabled: false,
  similarKindFilter: "all",
  activeItemId: null,
  selectedIds: [],
  selectionAnchorId: null,
  searchQuery: "",
  extensionFilters: [],
  extensionFilter: null,
  screenshotOnlyFilter: false,
  tagFilter: null,
  isSearchFocused: false,
  searchFocusSeq: 0,
  searchBlurSeq: 0,

  previewCache: {},
  previewCacheOrder: [],
  previewLoadingPath: null,
  stageZoom: 1,
  stageSignal: { seq: 0, kind: "resetZoom" },
  archiveSignal: { seq: 0, kind: "up" },
  stageFlyState: "idle",
  activeDockPressKey: null,
  isPerformingBatchDiskAction: false,

  activeComparisonGroupId: null,
  comparisonKeepIds: {},
  comparisonLayout: "columns",
  comparisonState: { ...DEFAULT_COMPARISON_STATE },
  comparisonSharedPdfMaxPages: 0,

  history: [],
  freedBytes: 0,
  tankSurgeSeq: 0,
  lastFreedDeltaBytes: 0,

  isSettingsOpen: false,
  settingsTab: "shortcuts",
  isRebindingKey: false,
  activeRebindAction: "trashCurrent",
  isArchivePopoverOpen: false,
  isScopePopoverOpen: false,
  isTypeFilterPopoverOpen: false,
  isEmptyTrashSheetOpen: false,
  isHelpOverlayOpen: false,
  isOnboardingOverlayOpen: false,
  isRenamingInline: false,
  pendingCloudTrashItems: null,
  pendingCloudAction: null,
  dontWarnCloudChecked: false,
  openLocalOverlayCount: 0,
  closeLocalOverlaysToken: 0,
  toast: null,
  isToastHovered: false,

  onboardingSampleIndex: 0,
  onboardingFlyDirection: 0,
  onboardingVerdict: t("onboarding.verdict.ready", "system"),
  onboardingPressedKey: null,
  onboardingToastKey: null,
  onboardingToastTone: "neutral",
  onboardingLastDismissed: null,
  onboardingUserInteracted: false,

  bootstrap: async () => {
    if (get().initialized) return;
    if (bootstrapPromise) return bootstrapPromise;
    bootstrapPromise = (async () => {
      if (!isTauriRuntime()) {
        set({ initialized: true });
        return;
      }
      try {
        const [env, loadedSettings, history] = await Promise.all([
          tauriApi.getEnvironment(),
          tauriApi.loadSettings(),
          tauriApi.getActionHistory(),
        ]);
        const mergedSettings: PersistedSettings = {
          ...DEFAULT_SETTINGS,
          ...loadedSettings,
          keyBindings: {
            map: { ...DEFAULT_KEY_MAP, ...(loadedSettings.keyBindings?.map ?? {}) },
          },
        };
        set({
          initialized: true,
          environment: env,
          settings: mergedSettings,
          history,
          scanSourceTitle: computeScanSourceTitle(mergedSettings, env),
          onboardingVerdict: t("onboarding.verdict.ready", mergedSettings.languageCode),
        });

        if (unlistenScanProgress) {
          unlistenScanProgress();
          unlistenScanProgress = null;
        }
        clearPendingScanProgressFlush();
        unlistenScanProgress = await tauriApi.onScanProgress((progress) => {
          if (!get().isScanning) return;
          pendingScanProgress = progress;
          if (scanProgressTimer === null) {
            scanProgressTimer = window.setTimeout(() => {
              scanProgressTimer = null;
              const nextProgress = pendingScanProgress;
              pendingScanProgress = null;
              if (nextProgress && get().isScanning) {
                set({ scanProgress: nextProgress });
              }
            }, 66);
          }
        });

        // Handle CLI launch arguments (dropped folders/files)
        let handledDropRoots = false;
        try {
          const launchArgs = await tauriApi.getLaunchArgs();
          const dropPaths: string[] = [];
          for (const arg of launchArgs) {
            if (arg.trim().length > 0 && !arg.toLowerCase().startsWith("peeksort://")) {
              dropPaths.push(arg);
            }
          }
          if (dropPaths.length > 0) {
            handledDropRoots = true;
            await get().addScanRootsFromDrop(dropPaths);
          }
        } catch {
          // ignore if get_launch_args is unavailable
        }

        if (!handledDropRoots && mergedSettings.hasCompletedOnboarding) {
          void get().triggerScan();
        }
      } catch (e) {
        console.error("Bootstrap failed:", e);
        set({ initialized: true });
      }
    })().finally(() => {
      if (!get().initialized) {
        bootstrapPromise = null;
      }
    });
    return bootstrapPromise;
  },

  refreshEnvironment: async () => {
    if (!isTauriRuntime()) return;
    try {
      const env = await tauriApi.getEnvironment();
      set((s) => ({
        environment: env,
        scanSourceTitle: computeScanSourceTitle(s.settings, env),
      }));
      void tauriApi.refreshInstalledApps().catch(() => {});
    } catch {
      // ignore focus-refresh errors
    }
  },

  updateSettings: async (patch, rescan = false) => {
    const prevActiveId = get().activeItemId;
    const next = { ...get().settings, ...patch };
    set({
      settings: next,
      scanSourceTitle: computeScanSourceTitle(next, get().environment),
      ...(patch.languageCode
        ? { onboardingVerdict: t("onboarding.verdict.ready", next.languageCode) }
        : {}),
    });
    if (
      patch.minSizeMb !== undefined ||
      patch.sortOrder !== undefined ||
      patch.enabledScanTypes !== undefined ||
      patch.customScanExtensions !== undefined
    ) {
      // Clamp activePool.sliceIndex if enabledScanTypes / customScanExtensions shrunk
      const curPool = get().activePool;
      if (curPool.kind === "slice") {
        const tabs = buildSliceTabs(get().items, next);
        if (curPool.sliceIndex >= tabs.length) {
          set({ activePool: { kind: "slice", sliceIndex: 0 } });
        }
      }
      reconcileSelectionAndPreview(get, set, prevActiveId);
    }
    if (isTauriRuntime()) {
      await tauriApi.saveSettings(next).catch(console.error);
    }
    if (rescan) {
      await get().triggerScan();
    }
  },

  resetAllSettingsToDefault: async () => {
    const preservedOnboarding = get().settings.hasCompletedOnboarding;
    const resetModel: PersistedSettings = {
      ...DEFAULT_SETTINGS,
      hasCompletedOnboarding: preservedOnboarding,
      keyBindings: { map: { ...DEFAULT_KEY_MAP } },
    };
    set({
      activePool: { kind: "slice", sliceIndex: 0 },
      isSimilarClusterEnabled: false,
      extensionFilters: [],
      extensionFilter: null,
      screenshotOnlyFilter: false,
      tagFilter: null,
      searchQuery: "",
    });
    await get().updateSettings(resetModel, true);
    get().showToast(t("settings.reset", resetModel.languageCode), "success");
  },

  rebindShortcut: async (action, newKey) => {
    const nextBindings = rebindAction(get().settings.keyBindings, action, newKey);
    await get().updateSettings({ keyBindings: nextBindings });
    const lang = get().settings.languageCode;
    const actionLabelKey =
      action === "trashCurrent"
        ? "action.trash"
        : action === "openArchivePicker"
          ? "action.archive"
          : action === "undoAtomic"
            ? "action.undo"
            : action === "focusFilter"
              ? "action.search"
              : action === "nextFile"
                ? "action.next_file"
                : action === "previousFile"
                  ? "action.prev_file"
                  : action === "cycleStageTabPrevious"
                    ? "action.stage_prev"
                    : "action.stage_next";
    get().showToast(
      tf(
        "toast.rebind_done",
        [t(actionLabelKey, lang), getDisplayKey(nextBindings, action)],
        lang
      ),
      "neutral"
    );
  },

  resetShortcuts: async () => {
    await get().updateSettings({ keyBindings: { map: { ...DEFAULT_KEY_MAP } } });
    get().showToast(t("settings.keys_reset_toast", get().settings.languageCode), "neutral");
  },

  setRebindingKey: (rebinding) => set({ isRebindingKey: rebinding }),
  setActiveRebindAction: (action) => set({ activeRebindAction: action }),

  triggerScan: async () => {
    if (!isTauriRuntime()) return;
    const scanSeq = ++activeScanSeq;
    // If a file delete/archive disk operation is mid-flight (170ms fly animation or Recycle Bin I/O),
    // wait briefly for it to settle before reading the directory so deleted files are never re-scanned.
    let waitSteps = 0;
    while (get().isPerformingBatchDiskAction && waitSteps < 30) {
      await sleep(50);
      waitSteps++;
      if (scanSeq !== activeScanSeq) return;
    }
    const { settings, environment } = get();
    const roots: string[] = [];
    if (settings.scanMode === "preset") {
      for (const id of settings.enabledHotSpotIds) {
        const preset = environment?.presets.find((p) => p.id === id);
        if (preset) roots.push(...preset.paths);
      }
    } else if (settings.scanMode === "customFolder") {
      roots.push(...settings.activeCustomFolderPaths);
    }

    const title = computeScanSourceTitle(settings, environment);
    set({
      isScanning: true,
      isRenamingInline: false,
      scanProgress: {
        scannedItems: 0,
        scannedBytes: 0,
        currentRootName: title,
        latestFileName: "",
        recentTrail: [],
      },
      scanSourceTitle: title,
    });

    try {
      const res = await tauriApi.startScan({
        mode: settings.scanMode,
        roots,
        enabledTypes: settings.enabledScanTypes,
        customExtensions: settings.customScanExtensions,
        excludedPatterns: settings.excludedPatterns,
        // Always scan all sizes (minSizeMb: 0) so changing minSizeMb filters instantaneously in-memory!
        minSizeMb: 0,
        includeIm: settings.fullScanIncludeIm,
        includeExternalVolumes: settings.fullScanIncludeExternalVolumes,
        includeCloudDrives: settings.fullScanIncludeCloudDrives,
      });

      if (scanSeq !== activeScanSeq) return; // stale scan cancelled/superseded

      clearPendingScanProgressFlush();
      clearDeferredPreviewTimers();
      previewCacheEpoch++;
      inFlightPreviewPromises.clear();

      const keepMap: Record<string, string[]> = {};
      const itemToGroup = new Map<string, string>();
      for (const g of res.groups) {
        keepMap[g.id] = [g.recommendedKeepId];
        for (const itemId of g.itemIds) {
          if (!itemToGroup.has(itemId)) itemToGroup.set(itemId, g.id);
        }
      }

      set((s) => {
        const scannedIds = new Set(res.items.map((i) => i.id));
        const scannedPaths = new Set(res.items.map((i) => normalizePathKey(i.path)));
        const preservedTrashed = s.items.filter(
          (i) =>
            i.status === "trashed" &&
            !scannedIds.has(i.id) &&
            !scannedPaths.has(normalizePathKey(i.path))
        );
        const scannedWithGroups = res.items.map((it) => {
          const gid = itemToGroup.get(it.id) ?? it.groupId ?? null;
          return it.groupId === gid ? it : { ...it, groupId: gid };
        });
        const mergedItems = [...scannedWithGroups, ...preservedTrashed];
        const filteredGroups = getActiveComparisonGroups({
          items: mergedItems,
          groups: res.groups,
          activePool: s.activePool,
          similarKindFilter: s.similarKindFilter,
        });
        return {
          items: mergedItems,
          groups: res.groups,
          totalScannedBytes: res.totalBytes,
          lastScanDurationMs: res.durationMs,
          unreadableRoots: res.unreadableRoots ?? [],
          isScanning: false,
          isRenamingInline: false,
          scanProgress: null,
          previewCache: {},
          previewCacheOrder: [],
          previewLoadingPath: null,
          comparisonKeepIds: keepMap,
          activeComparisonGroupId: filteredGroups[0]?.id ?? null,
          comparisonSharedPdfMaxPages: 0,
          comparisonState: { ...DEFAULT_COMPARISON_STATE, layout: s.comparisonState.layout },
        };
      });

      if (get().activePool.kind === "comparison") {
        const activeGrp = getActiveComparisonGroups(get()).find(
          (g) => g.id === get().activeComparisonGroupId
        );
        const gItems = activeGrp
          ? get().items.filter((i) => i.status === "pending" && activeGrp.itemIds.includes(i.id))
          : [];
        const firstGroupItem = gItems[0] ?? null;
        set((s) => ({
          activeItemId: firstGroupItem?.id ?? null,
          selectedIds: firstGroupItem ? [firstGroupItem.id] : [],
          selectionAnchorId: firstGroupItem?.id ?? null,
          comparisonState: {
            ...s.comparisonState,
            focusedItemId: firstGroupItem?.id ?? null,
          },
        }));
        if (gItems.length > 0) {
          void get().loadComparisonPreviews(gItems);
        }
      } else {
        const visible = getVisibleQueueItems(get());
        const first = visible[0] ?? null;
        set({
          activeItemId: first?.id ?? null,
          selectedIds: first ? [first.id] : [],
          selectionAnchorId: first?.id ?? null,
        });
        if (first) {
          void get().loadPreviewForItem(first);
        }
      }

      // Kick off non-blocking comparison analysis (SHA-256 exact dups + version series + dHash similar)
      void get().refreshComparisons();

      const lang = get().settings.languageCode;
      const dur = (res.durationMs / 1000).toFixed(2);
      const unreadableCount = res.unreadableRoots?.length ?? 0;
      if (unreadableCount > 0) {
        get().showToast(
          tf("toast.scan_done_unreadable", [res.items.length, dur, unreadableCount], lang),
          "warning"
        );
      } else {
        get().showToast(
          tf("toast.scan_done", [dur, res.items.length, formatBytes(res.totalBytes)], lang),
          "neutral"
        );
      }
    } catch (e) {
      if (scanSeq !== activeScanSeq) return;
      clearPendingScanProgressFlush();
      console.error("Scan failed:", e);
      set({ isScanning: false, scanProgress: null });
      get().showToast(localizeBackendError(e, get().settings.languageCode), "danger");
    }
  },

  triggerFullDiskScan: async () => {
    set({
      isScopePopoverOpen: false,
      isTypeFilterPopoverOpen: false,
      isArchivePopoverOpen: false,
    });
    await get().updateSettings({ scanMode: "fullDisk" }, true);
  },

  refreshComparisons: async () => {
    if (!isTauriRuntime()) return;
    const reqId = ++comparisonRequestSeq;
    const pendingItems = get().items.filter((i) => i.status === "pending");
    if (pendingItems.length < 2) {
      set((s) => ({
        items: s.items.map((it) => (it.groupId ? { ...it, groupId: null } : it)),
        groups: [],
        isAnalyzingComparisons: false,
        activeComparisonGroupId: null,
        comparisonKeepIds: {},
        comparisonSharedPdfMaxPages: 0,
        ...(s.activePool.kind === "comparison"
          ? { activeItemId: null, selectedIds: [], selectionAnchorId: null }
          : {}),
      }));
      return;
    }
    set({ isAnalyzingComparisons: true });
    try {
      const freshGroups = await tauriApi.analyzeComparisons(pendingItems);
      if (reqId !== comparisonRequestSeq) return;
      set((s) => {
        const itemToGroup = new Map<string, string>();
        for (const g of freshGroups) {
          for (const itemId of g.itemIds) {
            if (!itemToGroup.has(itemId)) {
              itemToGroup.set(itemId, g.id);
            }
          }
        }
        const nextItems = s.items.map((it) => {
          const nextGid = itemToGroup.get(it.id) ?? null;
          return it.groupId === nextGid ? it : { ...it, groupId: nextGid };
        });

        const prevGroupSets = s.groups.map((pg) => ({
          group: pg,
          itemSet: new Set(pg.itemIds),
        }));

        const nextKeepMap: Record<string, string[]> = {};
        let remappedActiveGroupId: string | null = null;
        let bestActiveOverlap = 0;

        for (const g of freshGroups) {
          // Match exact ID first, otherwise previous group of same kind with maximum overlapping itemIds
          let matchedPrev = s.groups.find((pg) => pg.id === g.id) ?? null;
          let matchedOverlap = matchedPrev ? g.itemIds.length : 0;

          if (!matchedPrev) {
            for (const { group: pg, itemSet } of prevGroupSets) {
              if (pg.kind !== g.kind) continue;
              let overlap = 0;
              for (const id of g.itemIds) {
                if (itemSet.has(id)) overlap++;
              }
              if (
                overlap >= 1 &&
                (overlap > matchedOverlap ||
                  (overlap === matchedOverlap &&
                    pg.id === s.activeComparisonGroupId &&
                    matchedPrev?.id !== s.activeComparisonGroupId))
              ) {
                matchedOverlap = overlap;
                matchedPrev = pg;
              }
            }
          }

          const prevKeep = matchedPrev ? s.comparisonKeepIds[matchedPrev.id] : undefined;
          const validPrev = prevKeep?.filter((id) => g.itemIds.includes(id));
          nextKeepMap[g.id] =
            validPrev && validPrev.length > 0 ? validPrev : [g.recommendedKeepId];

          if (
            matchedPrev &&
            matchedPrev.id === s.activeComparisonGroupId &&
            matchedOverlap > bestActiveOverlap
          ) {
            bestActiveOverlap = matchedOverlap;
            remappedActiveGroupId = g.id;
          }
        }

        const filteredGroups = getActiveComparisonGroups({
          items: nextItems,
          groups: freshGroups,
          activePool: s.activePool,
          similarKindFilter: s.similarKindFilter,
        });
        const filteredIdSet = new Set(filteredGroups.map((g) => g.id));
        const nextActiveGroupId =
          remappedActiveGroupId && filteredIdSet.has(remappedActiveGroupId)
            ? remappedActiveGroupId
            : (filteredGroups[0]?.id ?? null);

        let nextActiveItemId = s.activeItemId;
        let nextSelectedIds = s.selectedIds;
        let nextAnchorId = s.selectionAnchorId;
        let nextComparisonState = s.comparisonState;
        let nextPdfMax = s.comparisonSharedPdfMaxPages;

        if (s.activePool.kind === "comparison") {
          const activeGrp = filteredGroups.find((g) => g.id === nextActiveGroupId) ?? null;
          if (activeGrp) {
            const liveIds = activeGrp.itemIds.filter((id) =>
              nextItems.some((it) => it.id === id && it.status === "pending")
            );
            if (!nextActiveItemId || !liveIds.includes(nextActiveItemId)) {
              nextActiveItemId = liveIds[0] ?? null;
            }
            nextSelectedIds = nextActiveItemId ? [nextActiveItemId] : [];
            nextAnchorId = nextActiveItemId;
            if (
              !nextComparisonState.focusedItemId ||
              !liveIds.includes(nextComparisonState.focusedItemId)
            ) {
              nextComparisonState = {
                ...nextComparisonState,
                focusedItemId: nextActiveItemId,
              };
            }
            if (nextActiveGroupId !== remappedActiveGroupId) {
              nextPdfMax = 0;
              nextComparisonState = {
                ...nextComparisonState,
                sharedPdfPageIndex: 0,
              };
            }
          } else {
            nextActiveItemId = null;
            nextSelectedIds = [];
            nextAnchorId = null;
            nextPdfMax = 0;
            nextComparisonState = {
              ...nextComparisonState,
              focusedItemId: null,
              lightboxItemId: null,
              sharedPdfPageIndex: 0,
            };
          }
        }

        return {
          items: nextItems,
          groups: freshGroups,
          isAnalyzingComparisons: false,
          comparisonKeepIds: nextKeepMap,
          activeComparisonGroupId: nextActiveGroupId,
          comparisonSharedPdfMaxPages: nextPdfMax,
          activeItemId: nextActiveItemId,
          selectedIds: nextSelectedIds,
          selectionAnchorId: nextAnchorId,
          comparisonState: nextComparisonState,
        };
      });
      if (get().activePool.kind === "comparison") {
        const activeId = get().activeComparisonGroupId;
        const activeGrp = get().groups.find((g) => g.id === activeId);
        if (activeGrp) {
          const gItems = get().items.filter(
            (i) => i.status === "pending" && activeGrp.itemIds.includes(i.id)
          );
          void get().loadComparisonPreviews(gItems);
        }
      }
    } catch {
      if (reqId === comparisonRequestSeq) {
        set({ isAnalyzingComparisons: false });
      }
    }
  },

  cancelScan: async () => {
    activeScanSeq++;
    clearPendingScanProgressFlush();
    if (isTauriRuntime()) {
      await tauriApi.cancelScan().catch(() => {});
    }
    set({ isScanning: false, scanProgress: null });
    get().showToast(t("toast.scan_cancelled", get().settings.languageCode), "warning");
  },

  pickCustomFolders: async () => {
    try {
      const picked = await tauriApi.pickFolders();
      if (picked.length === 0) return;
      await get().addScanRootsFromDrop(picked);
    } catch (err) {
      get().showToast(localizeBackendError(err, get().settings.languageCode), "danger");
    }
  },

  addScanRootsFromDrop: async (paths) => {
    const normalizeRoot = (raw: string) => {
      const trimmed = raw.trim();
      return /^[a-zA-Z]:$/.test(trimmed) ? `${trimmed}\\` : trimmed;
    };
    const seen = new Set<string>();
    const clean: string[] = [];
    for (const raw of paths) {
      const normalized = normalizeRoot(raw);
      if (!normalized) continue;
      const key = normalizePathKey(normalized);
      if (seen.has(key)) continue;
      seen.add(key);
      clean.push(normalized);
    }
    if (clean.length === 0) return;
    const prev = get().settings.customScanRootPaths;
    const mergedRoots = [
      ...clean,
      ...prev.filter((p) => !seen.has(normalizePathKey(p))),
    ].slice(0, 8);
    await get().updateSettings(
      {
        scanMode: "customFolder",
        activeCustomFolderPaths: clean,
        customScanRootPaths: mergedRoots,
      },
      true
    );
  },

  removeCustomScanRoot: async (path) => {
    const cur = get().settings;
    const targetKey = normalizePathKey(path);
    const nextRoots = cur.customScanRootPaths.filter((p) => normalizePathKey(p) !== targetKey);
    const nextActive = cur.activeCustomFolderPaths.filter((p) => normalizePathKey(p) !== targetKey);
    const wasActive = cur.activeCustomFolderPaths.some((p) => normalizePathKey(p) === targetKey);
    if (cur.scanMode === "customFolder" && wasActive && nextActive.length === 0) {
      await get().updateSettings(
        {
          customScanRootPaths: nextRoots,
          activeCustomFolderPaths: [],
          scanMode: "preset",
          enabledHotSpotIds:
            cur.enabledHotSpotIds.length > 0
              ? cur.enabledHotSpotIds
              : DEFAULT_SETTINGS.enabledHotSpotIds,
        },
        true
      );
    } else {
      await get().updateSettings(
        {
          customScanRootPaths: nextRoots,
          activeCustomFolderPaths: nextActive,
        },
        wasActive
      );
    }
  },

  pickExcludeFolders: async () => {
    try {
      const picked = await tauriApi.pickFolders();
      if (picked.length === 0) return;
      const home = get().environment?.homeDir ?? "";
      const cur = get().settings.excludedPatterns;
      const curKeys = new Set(cur.map((p) => normalizePathKey(p)));
      const added: string[] = [];
      for (const raw of picked) {
        const pat = abbreviateHomePattern(raw, home);
        const key = normalizePathKey(pat);
        if (!curKeys.has(key)) {
          curKeys.add(key);
          added.push(pat);
        }
      }
      const lang = get().settings.languageCode;
      if (added.length > 0) {
        await get().updateSettings({ excludedPatterns: [...cur, ...added] }, true);
        get().showToast(tf("toast.excluded_added", [added[0]], lang), "success");
      } else {
        get().showToast(tf("toast.excluded_exists", [picked[0]], lang), "neutral");
      }
    } catch (err) {
      get().showToast(localizeBackendError(err, get().settings.languageCode), "danger");
    }
  },

  excludeParentFolder: async (parentPath) => {
    const home = get().environment?.homeDir ?? "";
    const pat = abbreviateHomePattern(parentPath, home);
    const folderName = parentPath.split(/[\\/]/).filter(Boolean).pop() ?? parentPath;
    const cur = get().settings.excludedPatterns;
    const lang = get().settings.languageCode;
    const patKey = normalizePathKey(pat);
    if (cur.some((p) => normalizePathKey(p) === patKey)) {
      get().showToast(tf("toast.excluded_exists", [folderName], lang), "neutral");
      return;
    }
    await get().updateSettings({ excludedPatterns: [...cur, pat] }, true);
    get().showToast(tf("toast.excluded_added", [folderName], lang), "success");
  },

  setActivePool: (pool) => {
    const prevExpanded = get().comparisonState.isCanvasExpanded;
    if (pool.kind !== "comparison" && prevExpanded) {
      void get().updateSettings({
        isLeftSidebarCollapsed: preExpandLeftCollapsed,
        isRightListCollapsed: preExpandRightCollapsed,
      });
    }
    set((s) => ({
      activePool: pool,
      isSimilarClusterEnabled: pool.kind === "comparison",
      similarKindFilter: pool.kind === "comparison" ? pool.filter : s.similarKindFilter,
      extensionFilters: [],
      extensionFilter: null,
      screenshotOnlyFilter: false,
      tagFilter: null,
      isRenamingInline: false,
      comparisonSharedPdfMaxPages: 0,
      comparisonState:
        pool.kind === "comparison"
          ? {
              ...s.comparisonState,
              hiddenItemIds: [],
              columnWeights: {},
              lightboxItemId: null,
              sharedPdfPageIndex: 0,
            }
          : {
              ...s.comparisonState,
              isCanvasExpanded: false,
              focusedItemId: null,
              lightboxItemId: null,
              sharedPdfPageIndex: 0,
            },
    }));
    if (pool.kind === "comparison") {
      const activeGroups = getActiveComparisonGroups(get());
      const nextGroup = activeGroups[0] ?? null;
      const groupItems = nextGroup
        ? get().items.filter((i) => i.status === "pending" && nextGroup.itemIds.includes(i.id))
        : [];
      const firstGroupItem = groupItems[0] ?? null;
      set((s) => ({
        activeComparisonGroupId: nextGroup?.id ?? null,
        activeItemId: firstGroupItem?.id ?? null,
        selectedIds: firstGroupItem ? [firstGroupItem.id] : [],
        selectionAnchorId: firstGroupItem?.id ?? null,
        stageZoom: 1,
        comparisonState: {
          ...s.comparisonState,
          focusedItemId: firstGroupItem?.id ?? null,
        },
      }));
      if (groupItems.length > 0) {
        void get().loadComparisonPreviews(groupItems);
      }
      return;
    }
    const visible = getVisibleQueueItems(get());
    const first = visible[0] ?? null;
    set({
      activeItemId: first?.id ?? null,
      selectedIds: first ? [first.id] : [],
      selectionAnchorId: first?.id ?? null,
      stageZoom: 1,
    });
    if (first) {
      void get().loadPreviewForItem(first);
    }
  },

  toggleSimilarCluster: (enabled) => {
    const next = enabled ?? !get().isSimilarClusterEnabled;
    if (next) {
      get().setActivePool({ kind: "comparison", filter: get().similarKindFilter });
    } else {
      get().setActivePool({ kind: "slice", sliceIndex: 0 });
    }
  },

  setSimilarKindFilter: (filter) => {
    set({ similarKindFilter: filter });
    if (get().activePool.kind === "comparison") {
      get().setActivePool({ kind: "comparison", filter });
    }
  },

  selectItem: (id, extend = false, toggle = false, deferPreview = false) => {
    const visible = getVisibleQueueItems(get());
    const item = visible.find((i) => i.id === id);
    if (!item) return;

    const triggerPreview = (targetItem: FileItem) => {
      if (deferredPreviewTimer !== null) {
        window.clearTimeout(deferredPreviewTimer);
        deferredPreviewTimer = null;
      }
      if (deferPreview && !get().previewCache[targetItem.path]) {
        // Coalesce heavy Rust preview IPC during held J/K key-repeat while keeping cached items 0ms
        deferredPreviewTimer = window.setTimeout(() => {
          deferredPreviewTimer = null;
          if (get().activeItemId === targetItem.id) {
            void get().loadPreviewForItem(targetItem);
          }
        }, 55);
      } else {
        void get().loadPreviewForItem(targetItem);
      }
    };

    const state = get();
    if (extend) {
      const anchorId = state.selectionAnchorId ?? state.activeItemId ?? id;
      const anchorIdx = visible.findIndex((i) => i.id === anchorId);
      const targetIdx = visible.findIndex((i) => i.id === id);
      if (anchorIdx >= 0 && targetIdx >= 0) {
        const [lo, hi] = anchorIdx < targetIdx ? [anchorIdx, targetIdx] : [targetIdx, anchorIdx];
        const rangeIds = visible.slice(lo, hi + 1).map((i) => i.id);
        set({
          activeItemId: id,
          selectedIds: rangeIds,
          selectionAnchorId: anchorId,
          stageZoom: 1,
        });
      }
    } else if (toggle) {
      const curSet = new Set(
        state.selectedIds.length > 0
          ? state.selectedIds
          : state.activeItemId
            ? [state.activeItemId]
            : []
      );
      let nextActiveId = id;
      if (curSet.has(id) && curSet.size > 1) {
        curSet.delete(id);
        const remaining = Array.from(curSet);
        nextActiveId =
          state.activeItemId && curSet.has(state.activeItemId)
            ? state.activeItemId
            : (remaining[remaining.length - 1] ?? remaining[0]);
      } else {
        curSet.add(id);
        nextActiveId = id;
      }
      const nextActiveItem = visible.find((i) => i.id === nextActiveId) ?? item;
      set({
        activeItemId: nextActiveId,
        selectedIds: Array.from(curSet),
        selectionAnchorId: nextActiveId,
        stageZoom: 1,
      });
      triggerPreview(nextActiveItem);
      return;
    } else {
      set({
        activeItemId: id,
        selectedIds: [id],
        selectionAnchorId: id,
        stageZoom: 1,
      });
    }
    triggerPreview(item);
  },

  stepSelection: (delta, extend = false, deferPreview = false) => {
    const visible = getVisibleQueueItems(get());
    if (visible.length === 0) return;
    const curIdx = visible.findIndex((i) => i.id === get().activeItemId);
    const targetIdx =
      curIdx < 0 ? 0 : Math.max(0, Math.min(visible.length - 1, curIdx + delta));
    const target = visible[targetIdx];
    if (target) {
      get().selectItem(target.id, extend, false, deferPreview);
    }
  },

  selectAllVisible: () => {
    const visible = getVisibleQueueItems(get());
    if (visible.length === 0) return;
    const totalBytes = visible.reduce((s, i) => s + i.sizeBytes, 0);
    set((s) => ({
      selectedIds: visible.map((i) => i.id),
      selectionAnchorId: s.activeItemId ?? visible[0].id,
    }));
    get().showToast(
      tf("toast.selected_all", [visible.length, formatBytes(totalBytes)], get().settings.languageCode),
      "neutral"
    );
  },

  clearMultiSelection: () => {
    const active = get().activeItemId;
    set({
      selectedIds: active ? [active] : [],
      selectionAnchorId: active,
    });
  },

  setSearchQuery: (q) => {
    const prevActiveId = get().activeItemId;
    set({ searchQuery: q });
    reconcileSelectionAndPreview(get, set, prevActiveId);
  },

  setExtensionFilter: (ext) => {
    const prevActiveId = get().activeItemId;
    set({
      extensionFilters: ext ? [ext.toLowerCase()] : [],
      extensionFilter: ext ? ext.toLowerCase() : null,
    });
    reconcileSelectionAndPreview(get, set, prevActiveId);
  },

  toggleExtensionFilter: (ext) => {
    const prevActiveId = get().activeItemId;
    const norm = ext.toLowerCase();
    set((s) => {
      const next = s.extensionFilters.includes(norm)
        ? s.extensionFilters.filter((x) => x !== norm)
        : [...s.extensionFilters, norm];
      return {
        extensionFilters: next,
        extensionFilter: next[0] ?? null,
      };
    });
    reconcileSelectionAndPreview(get, set, prevActiveId);
  },

  clearExtensionFilters: () => {
    const prevActiveId = get().activeItemId;
    set({ extensionFilters: [], extensionFilter: null });
    reconcileSelectionAndPreview(get, set, prevActiveId);
  },

  clearAllRightFilters: () => {
    const prevActiveId = get().activeItemId;
    set({
      searchQuery: "",
      extensionFilters: [],
      extensionFilter: null,
      screenshotOnlyFilter: false,
      tagFilter: null,
    });
    reconcileSelectionAndPreview(get, set, prevActiveId);
  },

  toggleScreenshotOnly: () => {
    const prevActiveId = get().activeItemId;
    set((s) => ({ screenshotOnlyFilter: !s.screenshotOnlyFilter }));
    reconcileSelectionAndPreview(get, set, prevActiveId);
  },

  setTagFilter: (tag) => {
    const prevActiveId = get().activeItemId;
    set({ tagFilter: tag });
    reconcileSelectionAndPreview(get, set, prevActiveId);
  },
  requestSearchFocus: () => {
    if (get().settings.isRightListCollapsed) {
      void get().updateSettings({ isRightListCollapsed: false });
    }
    set((s) => ({ searchFocusSeq: s.searchFocusSeq + 1 }));
  },
  setSearchFocused: (v) => set({ isSearchFocused: v }),

  loadPreviewForItem: async (item) => {
    if (!isTauriRuntime()) return;
    const reqSeq = ++previewRequestSeq;
    const epoch = previewCacheEpoch;
    const cache = get().previewCache;

    if (cache[item.path]) {
      if (get().previewLoadingPath !== null) {
        set({ previewLoadingPath: null });
      }
    } else {
      set({ previewLoadingPath: item.path });
      try {
        let pending = inFlightPreviewPromises.get(item.path);
        if (!pending) {
          pending = tauriApi.getFilePreview(item.path);
          inFlightPreviewPromises.set(item.path, pending);
          void pending.finally(() => {
            if (inFlightPreviewPromises.get(item.path) === pending) {
              inFlightPreviewPromises.delete(item.path);
            }
          });
        }
        const payload = await pending;
        if (epoch !== previewCacheEpoch) {
          set((s) => ({
            previewLoadingPath: s.previewLoadingPath === item.path ? null : s.previewLoadingPath,
          }));
          return;
        }
        if (reqSeq !== previewRequestSeq) {
          // Still cache if epoch matches, without disturbing current loading indicator
          set((s) => putLruPreview(s.previewCache, s.previewCacheOrder, item.path, payload));
          return;
        }
        set((s) => ({
          ...putLruPreview(s.previewCache, s.previewCacheOrder, item.path, payload),
          previewLoadingPath: s.previewLoadingPath === item.path ? null : s.previewLoadingPath,
        }));
      } catch (e) {
        console.error("Preview load failed:", e);
        set((s) => ({
          previewLoadingPath: s.previewLoadingPath === item.path ? null : s.previewLoadingPath,
        }));
      }
    }

    // Debounced sliding prefetch window (N+1 .. N+4) so rapid J/K stepping doesn't spawn excess IPCs
    if (prefetchTimer !== null) {
      window.clearTimeout(prefetchTimer);
      prefetchTimer = null;
    }
    prefetchTimer = window.setTimeout(() => {
      prefetchTimer = null;
      if (reqSeq !== previewRequestSeq || epoch !== previewCacheEpoch) return;
      const visible = getVisibleQueueItems(get());
      const idx = visible.findIndex((i) => i.id === item.id);
      if (idx < 0) return;
      const nextSlice = visible.slice(idx + 1, idx + 5);
      for (const nextItem of nextSlice) {
        if (reqSeq !== previewRequestSeq || epoch !== previewCacheEpoch) break;
        if (!get().previewCache[nextItem.path] && !inFlightPreviewPromises.has(nextItem.path)) {
          const p = tauriApi.getFilePreview(nextItem.path);
          inFlightPreviewPromises.set(nextItem.path, p);
          p.then((payload) => {
            if (epoch === previewCacheEpoch) {
              set((s) => putLruPreview(s.previewCache, s.previewCacheOrder, nextItem.path, payload));
            }
          })
            .catch(() => {})
            .finally(() => {
              if (inFlightPreviewPromises.get(nextItem.path) === p) {
                inFlightPreviewPromises.delete(nextItem.path);
              }
            });
        }
      }
    }, 140);
  },

  loadComparisonPreviews: async (items) => {
    if (!isTauriRuntime()) return;
    const epoch = previewCacheEpoch;
    const missing = items.filter((it) => !get().previewCache[it.path]);
    await Promise.all(
      missing.map(async (it) => {
        try {
          let pending = inFlightPreviewPromises.get(it.path);
          if (!pending) {
            pending = tauriApi.getFilePreview(it.path);
            inFlightPreviewPromises.set(it.path, pending);
            void pending.finally(() => {
              if (inFlightPreviewPromises.get(it.path) === pending) {
                inFlightPreviewPromises.delete(it.path);
              }
            });
          }
          const payload = await pending;
          if (epoch === previewCacheEpoch) {
            set((s) => putLruPreview(s.previewCache, s.previewCacheOrder, it.path, payload));
          }
        } catch {
          // ignore per-pane preview error
        }
      })
    );
  },

  emitStageSignal: (kind) => {
    if (get().activePool.kind === "comparison") {
      if (kind === "zoomIn") {
        get().adjustComparisonScale(0.15);
        return;
      }
      if (kind === "zoomOut") {
        get().adjustComparisonScale(-0.15);
        return;
      }
      if (kind === "resetZoom") {
        get().resetComparisonSizes();
        return;
      }
      if (kind === "next" || kind === "prev") {
        const cs = get().comparisonState;
        if (cs.lightboxItemId || cs.focusedItemId) {
          get().stepFocusedComparisonItem(kind === "next" ? 1 : -1);
          return;
        }
        if (cs.syncPdfPage) {
          get().stepComparisonSharedPdfPage(kind === "next" ? 1 : -1);
          return;
        }
      }
    }

    if (kind === "zoomIn") {
      const cur = get().stageZoom;
      const next = ZOOM_STOPS.find((z) => z > cur * 1.04) ?? Math.min(16, cur * 1.25);
      set({ stageZoom: Number(next.toFixed(2)) });
    } else if (kind === "zoomOut") {
      const cur = get().stageZoom;
      const next =
        [...ZOOM_STOPS].reverse().find((z) => z < cur * 0.96) ?? Math.max(0.25, cur / 1.25);
      set({ stageZoom: Number(next.toFixed(2)) });
    } else if (kind === "resetZoom") {
      set({ stageZoom: 1 });
    }
    set((s) => ({ stageSignal: { seq: s.stageSignal.seq + 1, kind } }));
  },

  emitArchiveSignal: (kind, slot) =>
    set((s) => ({ archiveSignal: { seq: s.archiveSignal.seq + 1, kind, slot } })),

  setStageZoom: (z) => set({ stageZoom: Math.max(0.25, Math.min(16, Number(z.toFixed(2)))) }),

  flashDockKey: (key) => {
    if (dockFlashTimer) window.clearTimeout(dockFlashTimer);
    set({ activeDockPressKey: key });
    dockFlashTimer = window.setTimeout(() => {
      if (get().activeDockPressKey === key) set({ activeDockPressKey: null });
    }, 120);
  },

  trashSelectedOrCurrent: async (bypassCloudWarning = false) => {
    const state = get();
    // Guard: never trash already-trashed items in Recycle Bin view!
    if (state.activePool.kind === "trash") return;
    if (state.isPerformingBatchDiskAction) return;

    const visible = getVisibleQueueItems(state);
    const targets = visible.filter((i) =>
      state.selectedIds.length > 0 ? state.selectedIds.includes(i.id) : i.id === state.activeItemId
    );
    if (targets.length === 0) return;

    const actionType: UndoActionType = targets.length > 1 ? "trashBatch" : "trashSingle";
    await executeTrashBatch(targets, actionType, undefined, bypassCloudWarning, get, set);
  },

  confirmCloudTrash: async (dontWarnAgain) => {
    if (dontWarnAgain) {
      await get().updateSettings({ warnBeforeTrashingCloudFiles: false });
    }
    const pending = get().pendingCloudAction;
    set({ pendingCloudTrashItems: null, pendingCloudAction: null, dontWarnCloudChecked: false });
    if (!pending) return;
    await executeTrashBatch(
      pending.items,
      pending.actionType,
      pending.comparisonGroupId,
      true,
      get,
      set
    );
  },

  archiveToDirectory: async (destDir) => {
    if (!isTauriRuntime()) return;
    const state = get();
    if (state.activePool.kind === "trash") return;
    if (state.isPerformingBatchDiskAction) return;
    const visible = getVisibleQueueItems(state);
    const targets = visible.filter((i) =>
      state.selectedIds.length > 0 ? state.selectedIds.includes(i.id) : i.id === state.activeItemId
    );
    if (targets.length === 0) return;

    get().flashDockKey(getDisplayKey(state.settings.keyBindings, "openArchivePicker"));
    const curIdx = visible.findIndex((i) => i.id === state.activeItemId);
    const targetIds = new Set(targets.map((i) => i.id));
    const prevHistoryIds = new Set(state.history.map((h) => h.id));
    const folderName = destDir.split(/[\\/]/).filter(Boolean).pop() ?? destDir;
    const summary =
      targets.length > 1 ? `${targets.length} → ${folderName}` : `${targets[0].name} → ${folderName}`;

    set({
      isPerformingBatchDiskAction: true,
      isArchivePopoverOpen: false,
      stageFlyState: "flyingToArchive",
    });
    await releasePreviewHandlesBeforeDiskOp(170);

    try {
      const tx = await tauriApi.archiveFiles(
        targets.map((i) => ({
          id: i.id,
          path: i.path,
          previousStatus: i.status,
          sizeBytes: i.sizeBytes,
        })),
        destDir,
        summary
      );

      const destKey = normalizePathKey(destDir);
      const recent = [
        destDir,
        ...state.settings.recentArchivePaths.filter((p) => normalizePathKey(p) !== destKey),
      ].slice(0, 9);

      set((s) => ({
        items: s.items.map((it) => (targetIds.has(it.id) ? { ...it, status: "archived" } : it)),
        history: [tx, ...s.history],
        stageFlyState: "poppingIn",
      }));
      scheduleStageFlyIdle(get, set);
      await get().updateSettings({ recentArchivePaths: recent });

      const nextVisible = getVisibleQueueItems(get());
      const nextItem =
        nextVisible.length > 0
          ? nextVisible[Math.max(0, Math.min(curIdx, nextVisible.length - 1))]
          : null;
      set({
        activeItemId: nextItem?.id ?? null,
        selectedIds: nextItem ? [nextItem.id] : [],
        selectionAnchorId: nextItem?.id ?? null,
        stageZoom: 1,
        ...(!nextItem ? { previewLoadingPath: null } : {}),
      });
      if (nextItem) void get().loadPreviewForItem(nextItem);
      void get().refreshComparisons();

      get().showToast(`${t("action.archive", state.settings.languageCode)}: ${summary}`, "success", true);
    } catch (err) {
      set({ stageFlyState: "idle" });
      if (targets.length > 1 && isTauriRuntime()) {
        try {
          const freshHistory = await tauriApi.getActionHistory();
          const newTxs = freshHistory.filter((tx) => !prevHistoryIds.has(tx.id));
          const committedIds = new Set<string>();
          const committedPaths = new Set<string>();
          for (const tx of newTxs) {
            if (!tx.isReverted && tx.actionType === "archiveMove") {
              for (const rec of tx.records) {
                committedIds.add(rec.itemId);
                committedPaths.add(normalizePathKey(rec.originalPath));
              }
            }
          }
          const prevActive = get().activeItemId;
          set((s) => ({
            history: freshHistory,
            items:
              committedIds.size > 0
                ? s.items.map((it) =>
                    committedIds.has(it.id) || committedPaths.has(normalizePathKey(it.path))
                      ? { ...it, status: "archived" }
                      : it
                  )
                : s.items,
          }));
          if (committedIds.size > 0) {
            reconcileSelectionAndPreview(get, set, prevActive);
            void get().refreshComparisons();
          }
        } catch {
          // ignore secondary sync failure
        }
      }
      get().showToast(
        localizeBackendError(err, state.settings.languageCode),
        String(err).includes("LOCKED_BY:") ? "warning" : "danger"
      );
    } finally {
      set({ isPerformingBatchDiskAction: false });
    }
  },

  repeatLastArchive: async () => {
    const s = get();
    get().flashDockKey(`⇧${getDisplayKey(s.settings.keyBindings, "openArchivePicker")}`);
    const last = s.settings.recentArchivePaths[0] ?? s.settings.pinnedArchivePaths[0];
    if (!last) {
      set({ isArchivePopoverOpen: true });
      get().showToast(t("archive.no_recent_toast", s.settings.languageCode), "neutral");
      return;
    }
    await get().archiveToDirectory(last);
  },

  togglePinArchivePath: async (path) => {
    const cur = get().settings.pinnedArchivePaths;
    const lang = get().settings.languageCode;
    const folderName = path.split(/[\\/]/).filter(Boolean).pop() ?? path;
    const targetKey = normalizePathKey(path);
    if (cur.some((p) => normalizePathKey(p) === targetKey)) {
      await get().updateSettings({
        pinnedArchivePaths: cur.filter((p) => normalizePathKey(p) !== targetKey),
      });
      get().showToast(tf("archive.unpinned_toast", [folderName], lang), "neutral");
    } else {
      if (cur.length >= 9) {
        get().showToast(t("archive.max_pinned_toast", lang), "warning");
        return;
      }
      await get().updateSettings({ pinnedArchivePaths: [path, ...cur] });
      get().showToast(tf("archive.pinned_toast", [folderName], lang), "success");
    }
  },

  renameActiveItem: async (newName) => {
    if (!isTauriRuntime()) return false;
    const state = get();
    if (state.isPerformingBatchDiskAction) return false;
    if (state.activePool.kind === "trash" || state.activePool.kind === "comparison") return false;
    const item = state.items.find((i) => i.id === state.activeItemId);
    if (!item) return false;
    const oldPath = item.path;
    set({ isPerformingBatchDiskAction: true });
    try {
      await releasePreviewHandlesBeforeDiskOp(40);
      const [tx, newPath] = await tauriApi.renameFile(
        {
          id: item.id,
          path: item.path,
          previousStatus: item.status,
          sizeBytes: item.sizeBytes,
        },
        newName
      );
      previewCacheEpoch++;
      inFlightPreviewPromises.delete(oldPath);
      inFlightPreviewPromises.delete(newPath);
      const meta = extractPathMeta(newPath);
      const updatedItem: FileItem = {
        ...item,
        name: meta.name || newName,
        path: newPath,
        extension: meta.extension,
        parentPath: meta.parentPath || item.parentPath,
        parentName: meta.parentName || item.parentName,
      };
      set((s) => {
        const nextCache = { ...s.previewCache };
        delete nextCache[oldPath];
        return {
          items: s.items.map((it) => (it.id === item.id ? updatedItem : it)),
          history: [tx, ...s.history],
          isRenamingInline: false,
          previewCache: nextCache,
          previewCacheOrder: s.previewCacheOrder.filter((p) => p !== oldPath),
        };
      });
      // Immediately refresh preview for the renamed path & refresh comparison groups (version series)
      void get().loadPreviewForItem(updatedItem);
      void get().refreshComparisons();
      get().showToast(`${t("action.rename", state.settings.languageCode)}: ${newName}`, "success", true);
      return true;
    } catch (err) {
      get().showToast(localizeBackendError(err, state.settings.languageCode), "danger");
      return false;
    } finally {
      set({ isPerformingBatchDiskAction: false });
    }
  },

  undoLast: async () => {
    if (!isTauriRuntime()) return;
    if (get().isPerformingBatchDiskAction) return;
    const lang = get().settings.languageCode;
    get().flashDockKey(getDisplayKey(get().settings.keyBindings, "undoAtomic"));
    set({ isPerformingBatchDiskAction: true });
    try {
      await releasePreviewHandlesBeforeDiskOp(40);
      const res = await tauriApi.undoLastAction();
      if (!res) {
        get().showToast(t("toast.undo_empty", lang), "neutral");
        return;
      }
      applyRevertToStore(res, set, get);
    } catch (err) {
      get().showToast(localizeBackendError(err, lang), "danger");
    } finally {
      set({ isPerformingBatchDiskAction: false });
    }
  },

  revertTransaction: async (txId) => {
    if (!isTauriRuntime()) return;
    if (get().isPerformingBatchDiskAction) return;
    const lang = get().settings.languageCode;
    set({ isPerformingBatchDiskAction: true });
    try {
      await releasePreviewHandlesBeforeDiskOp(40);
      const res = await tauriApi.revertAction(txId);
      applyRevertToStore(res, set, get);
    } catch (err) {
      get().showToast(localizeBackendError(err, lang), "danger");
    } finally {
      set({ isPerformingBatchDiskAction: false });
    }
  },

  restoreTrashedItem: async (itemId) => {
    if (!isTauriRuntime()) return;
    if (get().isPerformingBatchDiskAction) return;
    const lang = get().settings.languageCode;
    set({ isPerformingBatchDiskAction: true });
    try {
      await releasePreviewHandlesBeforeDiskOp(40);
      const res = await tauriApi.restoreTrashedItem(itemId);
      if (!res) {
        get().showToast(t("err.tx_not_found", lang), "warning");
        return;
      }
      applyRevertToStore(res, set, get, { stayInTrashIfRemaining: true });
    } catch (err) {
      get().showToast(localizeBackendError(err, lang), "danger");
    } finally {
      set({ isPerformingBatchDiskAction: false });
    }
  },

  emptyPeekSortTrash: async () => {
    if (!isTauriRuntime()) return;
    if (get().isPerformingBatchDiskAction) return;
    const prevActiveId = get().activeItemId;
    set({ isPerformingBatchDiskAction: true });
    try {
      await releasePreviewHandlesBeforeDiskOp(40);
      const res = await tauriApi.emptyPeekSortTrash();
      set((s) => {
        const hasClearedList = res.clearedItemIds !== undefined;
        const clearedSet = hasClearedList ? new Set(res.clearedItemIds) : null;
        const nextItems = clearedSet
          ? s.items.filter((i) => !clearedSet.has(i.id))
          : s.items.filter((i) => i.status !== "trashed");
        const hasRemainingTrashed = nextItems.some((i) => i.status === "trashed");
        const nextPool =
          s.activePool.kind === "trash" && !hasRemainingTrashed
            ? ({ kind: "slice", sliceIndex: 0 } as SidebarPool)
            : s.activePool;
        const nextHistory = s.history.map((tx) => {
          if (!tx.actionType.startsWith("trash")) return tx;
          if (!clearedSet) return { ...tx, isReverted: true };
          const allCleared = tx.records.every((r) => clearedSet.has(r.itemId));
          return allCleared ? { ...tx, isReverted: true } : tx;
        });
        return {
          items: nextItems,
          isEmptyTrashSheetOpen: false,
          activePool: nextPool,
          history: nextHistory,
        };
      });
      reconcileSelectionAndPreview(get, set, prevActiveId);
      get().showToast(
        `${t("win.empty_trash_btn", get().settings.languageCode)} (${res.removedCount} · ${formatBytes(res.freedBytes)})`,
        "warning"
      );
    } catch (err) {
      get().showToast(localizeBackendError(err, get().settings.languageCode), "danger");
    } finally {
      set({ isPerformingBatchDiskAction: false });
    }
  },

  evictActiveCloudFile: async () => {
    if (!isTauriRuntime()) return;
    const state = get();
    if (state.isPerformingBatchDiskAction) return;
    const lang = state.settings.languageCode;
    const visible = getVisibleQueueItems(state);
    const targets = visible.filter(
      (i) =>
        (state.selectedIds.length > 0
          ? state.selectedIds.includes(i.id)
          : i.id === state.activeItemId) && i.cloudStatus === "synced"
    );
    if (targets.length === 0) {
      get().showToast(t("cloud.evict_unavailable", lang), "warning");
      return;
    }

    set({ isPerformingBatchDiskAction: true });
    const evictedIds = new Set<string>();
    const evictedPaths = new Set<string>();
    let reclaimedBytes = 0;
    try {
      await releasePreviewHandlesBeforeDiskOp(40);
      for (const item of targets) {
        try {
          await tauriApi.evictCloudFile(item.path);
          evictedIds.add(item.id);
          evictedPaths.add(item.path);
          reclaimedBytes += item.sizeBytes;
        } catch {
          // continue remaining selected items
        }
      }
      if (evictedIds.size === 0) {
        get().showToast(t("cloud.evict_unavailable", lang), "warning");
        return;
      }
      previewCacheEpoch++;
      for (const p of evictedPaths) inFlightPreviewPromises.delete(p);
      set((s) => {
        const nextCache = { ...s.previewCache };
        for (const p of evictedPaths) delete nextCache[p];
        return {
          items: s.items.map((it) =>
            evictedIds.has(it.id) ? { ...it, cloudStatus: "cloudOnly" } : it
          ),
          freedBytes: s.freedBytes + reclaimedBytes,
          tankSurgeSeq: s.tankSurgeSeq + 1,
          lastFreedDeltaBytes: reclaimedBytes,
          previewCache: nextCache,
          previewCacheOrder: s.previewCacheOrder.filter((p) => !evictedPaths.has(p)),
        };
      });
      const activeAfter = get().items.find((i) => i.id === get().activeItemId);
      if (activeAfter && evictedIds.has(activeAfter.id)) {
        void get().loadPreviewForItem(activeAfter);
      }
      get().showToast(t("cloud.evicted_toast", lang), "success");
    } finally {
      set({ isPerformingBatchDiskAction: false });
    }
  },

  evictPendingCloudItems: async () => {
    const state = get();
    if (state.isPerformingBatchDiskAction) return;
    const lang = state.settings.languageCode;
    const pending = state.pendingCloudTrashItems ?? [];
    set({ pendingCloudTrashItems: null, pendingCloudAction: null, dontWarnCloudChecked: false });
    if (!isTauriRuntime()) return;
    const targets = pending.filter((i) => i.cloudStatus === "synced");
    if (targets.length === 0) {
      get().showToast(t("cloud.evict_unavailable", lang), "warning");
      return;
    }

    set({ isPerformingBatchDiskAction: true });
    const evictedIds = new Set<string>();
    const evictedPaths = new Set<string>();
    let reclaimedBytes = 0;
    try {
      await releasePreviewHandlesBeforeDiskOp(40);
      for (const item of targets) {
        try {
          await tauriApi.evictCloudFile(item.path);
          evictedIds.add(item.id);
          evictedPaths.add(item.path);
          reclaimedBytes += item.sizeBytes;
        } catch {
          // continue remaining items
        }
      }
      if (evictedIds.size === 0) {
        get().showToast(t("cloud.evict_unavailable", lang), "warning");
        return;
      }
      previewCacheEpoch++;
      for (const p of evictedPaths) inFlightPreviewPromises.delete(p);
      set((s) => {
        const nextCache = { ...s.previewCache };
        for (const p of evictedPaths) delete nextCache[p];
        return {
          items: s.items.map((it) =>
            evictedIds.has(it.id) ? { ...it, cloudStatus: "cloudOnly" } : it
          ),
          freedBytes: s.freedBytes + reclaimedBytes,
          tankSurgeSeq: s.tankSurgeSeq + 1,
          lastFreedDeltaBytes: reclaimedBytes,
          previewCache: nextCache,
          previewCacheOrder: s.previewCacheOrder.filter((p) => !evictedPaths.has(p)),
        };
      });
      const activeAfter = get().items.find((i) => i.id === get().activeItemId);
      if (activeAfter && evictedIds.has(activeAfter.id)) {
        void get().loadPreviewForItem(activeAfter);
      }
      get().showToast(t("cloud.evicted_toast", lang), "success");
    } finally {
      set({ isPerformingBatchDiskAction: false });
    }
  },

  downloadActiveCloudFile: async () => {
    if (!isTauriRuntime()) return;
    const item = get().items.find((i) => i.id === get().activeItemId);
    const lang = get().settings.languageCode;
    if (!item) return;
    get().showToast(t("toast.cloud_downloading", lang), "neutral");
    try {
      await tauriApi.downloadCloudFile(item.path);
      previewCacheEpoch++;
      inFlightPreviewPromises.delete(item.path);
      const syncedItem: FileItem = { ...item, cloudStatus: "synced" };
      set((s) => {
        const nextCache = { ...s.previewCache };
        delete nextCache[item.path];
        return {
          items: s.items.map((it) => (it.id === item.id ? syncedItem : it)),
          previewCache: nextCache,
          previewCacheOrder: s.previewCacheOrder.filter((p) => p !== item.path),
        };
      });
      await get().loadPreviewForItem(syncedItem);
    } catch (err) {
      get().showToast(localizeBackendError(err, lang), "warning");
    }
  },

  toggleActiveFileTag: async (tag) => {
    if (!isTauriRuntime()) return;
    const item = get().items.find((i) => i.id === get().activeItemId);
    if (!item) return;
    try {
      const nextTags = await tauriApi.toggleFileTag(item.path, tag);
      set((s) => ({
        items: s.items.map((it) => (it.id === item.id ? { ...it, tags: nextTags } : it)),
      }));
    } catch (err) {
      get().showToast(localizeBackendError(err, get().settings.languageCode), "warning");
    }
  },

  copySelectedPaths: async () => {
    const state = get();
    const visible = getVisibleQueueItems(state);
    const targets = visible.filter((i) =>
      state.selectedIds.length > 0 ? state.selectedIds.includes(i.id) : i.id === state.activeItemId
    );
    if (targets.length === 0) return;
    const paths = targets.map((i) => i.path);
    try {
      if (isTauriRuntime()) {
        try {
          await tauriApi.copyFilesToClipboard(paths);
        } catch {
          await tauriApi.copyText(paths.join("\n"));
        }
      } else {
        await tauriApi.copyText(paths.join("\n"));
      }
      get().showToast(`${t("action.copy_files", state.settings.languageCode)} (${targets.length})`, "success");
    } catch (err) {
      get().showToast(localizeBackendError(err, state.settings.languageCode), "warning");
    }
  },

  openActiveInDefaultApp: async (pathOverride) => {
    if (!isTauriRuntime()) return;
    const path = pathOverride ?? get().items.find((i) => i.id === get().activeItemId)?.path;
    if (path) {
      await tauriApi
        .openFileDefault(path)
        .catch((e) => get().showToast(localizeBackendError(e, get().settings.languageCode), "danger"));
    }
  },

  revealActiveInExplorer: async (pathOverride) => {
    if (!isTauriRuntime()) return;
    const path = pathOverride ?? get().items.find((i) => i.id === get().activeItemId)?.path;
    if (path) {
      await tauriApi
        .revealInExplorer(path)
        .catch((e) => get().showToast(localizeBackendError(e, get().settings.languageCode), "danger"));
    }
  },

  revealPathInExplorer: async (path) => {
    if (!isTauriRuntime() || !path) return;
    await tauriApi
      .revealInExplorer(path)
      .catch((e) => get().showToast(localizeBackendError(e, get().settings.languageCode), "danger"));
  },

  // ==================== COMPARISON STAGE ====================

  setActiveComparisonGroup: (id) => {
    set((s) => ({
      activeComparisonGroupId: id,
      comparisonSharedPdfMaxPages: 0,
      comparisonState: {
        ...s.comparisonState,
        hiddenItemIds: [],
        columnWeights: {},
        focusedItemId: null,
        lightboxItemId: null,
        sharedPdfPageIndex: 0,
      },
    }));
    if (id) {
      const group = get().groups.find((g) => g.id === id);
      if (group) {
        const groupItems = get().items.filter(
          (i) => i.status === "pending" && group.itemIds.includes(i.id)
        );
        const first = groupItems[0] ?? null;
        set((s) => ({
          activeItemId: first?.id ?? null,
          selectedIds: first ? [first.id] : [],
          selectionAnchorId: first?.id ?? null,
          comparisonState: {
            ...s.comparisonState,
            focusedItemId: first?.id ?? null,
          },
        }));
        void get().loadComparisonPreviews(groupItems);
      }
    } else {
      set({ activeItemId: null, selectedIds: [], selectionAnchorId: null });
    }
  },

  stepComparisonGroup: (delta) => {
    const list = getActiveComparisonGroups(get());
    if (list.length <= 1) return;
    const idx = list.findIndex((g) => g.id === get().activeComparisonGroupId);
    const cur = idx < 0 ? 0 : idx;
    const nextIdx = (cur + delta + list.length) % list.length;
    get().setActiveComparisonGroup(list[nextIdx].id);
  },

  toggleComparisonKeep: (groupId, itemId) => {
    set((s) => {
      const group = s.groups.find((g) => g.id === groupId);
      const cur = s.comparisonKeepIds[groupId] ?? (group ? [group.recommendedKeepId] : []);
      const next = cur.includes(itemId) ? cur.filter((id) => id !== itemId) : [...cur, itemId];
      return { comparisonKeepIds: { ...s.comparisonKeepIds, [groupId]: next } };
    });
  },

  keepAllInComparisonGroup: (groupId) => {
    const group = get().groups.find((g) => g.id === groupId);
    if (!group) return;
    set((s) => ({
      comparisonKeepIds: { ...s.comparisonKeepIds, [groupId]: [...group.itemIds] },
    }));
  },

  restoreRecommendedKeep: (groupId) => {
    const group = get().groups.find((g) => g.id === groupId);
    if (!group) return;
    set((s) => ({
      comparisonKeepIds: { ...s.comparisonKeepIds, [groupId]: [group.recommendedKeepId] },
    }));
  },

  setComparisonLayout: (layout) =>
    set((s) => ({
      comparisonLayout: layout,
      comparisonState: { ...s.comparisonState, layout },
    })),

  setComparisonScale: (scale) => {
    const clamped = Math.round(Math.min(2.2, Math.max(0.75, scale)) * 20) / 20;
    set((s) => ({ comparisonState: { ...s.comparisonState, scaleFactor: clamped } }));
  },

  adjustComparisonScale: (delta) =>
    get().setComparisonScale(get().comparisonState.scaleFactor + delta),

  setComparisonColumnWeights: (leftId, leftWeight, rightId, rightWeight) =>
    set((s) => ({
      comparisonState: {
        ...s.comparisonState,
        columnWeights: {
          ...s.comparisonState.columnWeights,
          [leftId]: Math.max(0.35, leftWeight),
          [rightId]: Math.max(0.35, rightWeight),
        },
      },
    })),

  resetComparisonColumnWeights: () =>
    set((s) => ({ comparisonState: { ...s.comparisonState, columnWeights: {} } })),

  setComparisonGridRowHeight: (height) =>
    set((s) => ({
      comparisonState: {
        ...s.comparisonState,
        gridRowHeight: Math.round(Math.min(900, Math.max(280, height))),
      },
    })),

  resetComparisonSizes: () =>
    set((s) => ({
      comparisonState: {
        ...s.comparisonState,
        scaleFactor: 1.0,
        columnWeights: {},
        gridRowHeight: 460,
      },
    })),

  toggleComparisonCanvasExpanded: () => {
    const expanded = get().comparisonState.isCanvasExpanded;
    if (expanded) {
      set((s) => ({ comparisonState: { ...s.comparisonState, isCanvasExpanded: false } }));
      void get().updateSettings({
        isLeftSidebarCollapsed: preExpandLeftCollapsed,
        isRightListCollapsed: preExpandRightCollapsed,
      });
    } else {
      preExpandLeftCollapsed = get().settings.isLeftSidebarCollapsed;
      preExpandRightCollapsed = get().settings.isRightListCollapsed;
      set((s) => ({ comparisonState: { ...s.comparisonState, isCanvasExpanded: true } }));
      void get().updateSettings({
        isLeftSidebarCollapsed: true,
        isRightListCollapsed: true,
      });
    }
  },

  setFocusedComparisonItem: (itemId) =>
    set((s) => {
      const targetId = itemId ?? s.activeItemId;
      return {
        activeItemId: targetId,
        selectedIds: targetId ? [targetId] : [],
        selectionAnchorId: targetId,
        comparisonState: { ...s.comparisonState, focusedItemId: itemId },
      };
    }),

  stepFocusedComparisonItem: (delta) => {
    const state = get();
    const group = getActiveComparisonGroups(state).find(
      (g) => g.id === state.activeComparisonGroupId
    );
    if (!group) return;
    const hidden = new Set(state.comparisonState.hiddenItemIds);
    const visibleIds = group.itemIds.filter(
      (id) => !hidden.has(id) && state.items.some((i) => i.id === id && i.status === "pending")
    );
    if (visibleIds.length <= 1) return;
    const curId =
      state.comparisonState.lightboxItemId ?? state.comparisonState.focusedItemId ?? state.activeItemId;
    const curIdx = curId ? visibleIds.indexOf(curId) : 0;
    const safeIdx = curIdx < 0 ? 0 : curIdx;
    const nextId = visibleIds[(safeIdx + delta + visibleIds.length) % visibleIds.length];
    set((s) => ({
      activeItemId: nextId,
      selectedIds: nextId ? [nextId] : [],
      selectionAnchorId: nextId,
      comparisonState: {
        ...s.comparisonState,
        focusedItemId: nextId,
        lightboxItemId: s.comparisonState.lightboxItemId ? nextId : null,
      },
    }));
  },

  toggleComparisonItemVisibility: (itemId) => {
    const state = get();
    const group = getActiveComparisonGroups(state).find(
      (g) => g.id === state.activeComparisonGroupId
    );
    if (!group) return;
    const hidden = new Set(state.comparisonState.hiddenItemIds);
    if (hidden.has(itemId)) {
      hidden.delete(itemId);
    } else {
      const liveVisible = group.itemIds.filter(
        (id) => !hidden.has(id) && state.items.some((i) => i.id === id && i.status === "pending")
      );
      if (liveVisible.length <= 1) {
        get().showToast(t("compare.min_one_visible_toast", state.settings.languageCode), "warning");
        return;
      }
      hidden.add(itemId);
    }
    set((s) => ({
      comparisonState: {
        ...s.comparisonState,
        hiddenItemIds: Array.from(hidden),
        focusedItemId: s.comparisonState.focusedItemId === itemId ? null : s.comparisonState.focusedItemId,
        lightboxItemId: s.comparisonState.lightboxItemId === itemId ? null : s.comparisonState.lightboxItemId,
      },
    }));
  },

  showAllComparisonItems: () =>
    set((s) => ({
      comparisonState: {
        ...s.comparisonState,
        hiddenItemIds: [],
      },
    })),

  toggleComparisonSyncImageZoom: () =>
    set((s) => ({
      comparisonState: { ...s.comparisonState, syncImageZoom: !s.comparisonState.syncImageZoom },
    })),

  toggleComparisonDocTextMode: () =>
    set((s) => ({
      comparisonState: { ...s.comparisonState, docTextMode: !s.comparisonState.docTextMode },
    })),

  toggleComparisonSyncPdfPage: () =>
    set((s) => ({
      comparisonState: { ...s.comparisonState, syncPdfPage: !s.comparisonState.syncPdfPage },
    })),

  stepComparisonSharedPdfPage: (delta) =>
    set((s) => {
      const rawNext = Math.max(0, s.comparisonState.sharedPdfPageIndex + delta);
      const clamped =
        s.comparisonSharedPdfMaxPages > 0
          ? Math.min(s.comparisonSharedPdfMaxPages - 1, rawNext)
          : rawNext;
      return {
        comparisonState: {
          ...s.comparisonState,
          sharedPdfPageIndex: clamped,
        },
      };
    }),

  reportComparisonPdfPageCount: (pages) =>
    set((s) => {
      const clean = Number.isFinite(pages) ? Math.max(0, Math.floor(pages)) : 0;
      const nextMax =
        clean === 0 ? 0 : Math.max(s.comparisonSharedPdfMaxPages, clean);
      const clampedIdx =
        nextMax > 0
          ? Math.min(Math.max(0, s.comparisonState.sharedPdfPageIndex), nextMax - 1)
          : Math.max(0, s.comparisonState.sharedPdfPageIndex);
      if (
        nextMax === s.comparisonSharedPdfMaxPages &&
        clampedIdx === s.comparisonState.sharedPdfPageIndex
      ) {
        return s;
      }
      return {
        comparisonSharedPdfMaxPages: nextMax,
        comparisonState: {
          ...s.comparisonState,
          sharedPdfPageIndex: clampedIdx,
        },
      };
    }),

  setComparisonLightboxItem: (itemId) =>
    set((s) => {
      const targetId = itemId ?? s.activeItemId;
      return {
        activeItemId: targetId,
        selectedIds: targetId ? [targetId] : [],
        selectionAnchorId: targetId,
        comparisonState: {
          ...s.comparisonState,
          lightboxItemId: itemId,
          focusedItemId: itemId ?? s.comparisonState.focusedItemId,
        },
      };
    }),

  setComparisonScalePopoverOpen: (open) =>
    set((s) => ({ comparisonState: { ...s.comparisonState, isScalePopoverOpen: open } })),

  trashSingleComparisonItem: async (itemId) => {
    const item = get().items.find((i) => i.id === itemId && i.status === "pending");
    if (!item) return;
    await executeTrashBatch(
      [item],
      "trashSingle",
      get().activeComparisonGroupId ?? undefined,
      false,
      get,
      set
    );
  },

  trashAllExactDuplicatesKeepRecommended: async () => {
    const state = get();
    if (state.isPerformingBatchDiskAction) return;
    const exactGroups = getActiveComparisonGroups({
      ...state,
      activePool: { kind: "comparison", filter: "exactDuplicate" },
      similarKindFilter: "exactDuplicate",
    });
    if (exactGroups.length === 0) return;

    const toTrash: FileItem[] = [];
    const seen = new Set<string>();
    for (const g of exactGroups) {
      const kept = new Set(state.comparisonKeepIds[g.id] ?? [g.recommendedKeepId]);
      for (const id of g.itemIds) {
        if (!kept.has(id) && !seen.has(id)) {
          const item = state.items.find((i) => i.id === id && i.status === "pending");
          if (item) {
            seen.add(id);
            toTrash.push(item);
          }
        }
      }
    }
    if (toTrash.length === 0) {
      get().showToast(t("toast.all_kept_no_trash", state.settings.languageCode), "neutral");
      return;
    }
    await executeTrashBatch(toTrash, "trashBatch", undefined, false, get, set);
  },

  commitComparisonGroupSplit: async (groupIdArg) => {
    const state = get();
    if (state.isPerformingBatchDiskAction) return;
    const activeGroups = getActiveComparisonGroups(state);
    const gid = groupIdArg ?? state.activeComparisonGroupId ?? activeGroups[0]?.id;
    if (!gid) return;
    const group = activeGroups.find((g) => g.id === gid);
    if (!group) return;

    const keptSet = new Set(state.comparisonKeepIds[gid] ?? [group.recommendedKeepId]);
    const toTrash = state.items.filter(
      (i) => i.status === "pending" && group.itemIds.includes(i.id) && !keptSet.has(i.id)
    );
    if (toTrash.length === 0) {
      get().showToast(t("toast.all_kept_no_trash", state.settings.languageCode), "neutral");
      return;
    }

    await executeTrashBatch(toTrash, "trashComparisonSplit", gid, false, get, set);
  },

  // ==================== OVERLAYS, TOAST & ONBOARDING ====================

  setSettingsOpen: (open, tab) =>
    set((s) => ({
      isSettingsOpen: open,
      settingsTab: tab ?? s.settingsTab,
      isRebindingKey: open ? s.isRebindingKey : false,
    })),
  setArchivePopoverOpen: (open) => set({ isArchivePopoverOpen: open }),
  setScopePopoverOpen: (open) => set({ isScopePopoverOpen: open }),
  setTypeFilterPopoverOpen: (open) => set({ isTypeFilterPopoverOpen: open }),
  setEmptyTrashSheetOpen: (open) => set({ isEmptyTrashSheetOpen: open }),
  setHelpOverlayOpen: (open) => set({ isHelpOverlayOpen: open }),
  setRenamingInline: (open) => set({ isRenamingInline: open }),
  setDontWarnCloudChecked: (checked) => set({ dontWarnCloudChecked: checked }),
  registerLocalOverlay: () => {
    let active = true;
    set((s) => ({ openLocalOverlayCount: s.openLocalOverlayCount + 1 }));
    return () => {
      if (!active) return;
      active = false;
      set((s) => ({ openLocalOverlayCount: Math.max(0, s.openLocalOverlayCount - 1) }));
    };
  },

  dismissTopOverlay: () => {
    const s = get();
    if (s.openLocalOverlayCount > 0) {
      return set((prev) => ({ closeLocalOverlaysToken: prev.closeLocalOverlaysToken + 1 }));
    }
    if (s.isOnboardingOverlayOpen) return set({ isOnboardingOverlayOpen: false });
    if (s.pendingCloudTrashItems) {
      return set({
        pendingCloudTrashItems: null,
        pendingCloudAction: null,
        dontWarnCloudChecked: false,
      });
    }
    if (s.isScopePopoverOpen) return set({ isScopePopoverOpen: false });
    if (s.isTypeFilterPopoverOpen) return set({ isTypeFilterPopoverOpen: false });
    if (s.comparisonState.isScalePopoverOpen) {
      return set((prev) => ({
        comparisonState: { ...prev.comparisonState, isScalePopoverOpen: false },
      }));
    }
    if (s.isRenamingInline) return set({ isRenamingInline: false });
    if (s.isHelpOverlayOpen) return set({ isHelpOverlayOpen: false });
    if (s.isSettingsOpen) return set({ isSettingsOpen: false, isRebindingKey: false });
    if (s.isEmptyTrashSheetOpen) return set({ isEmptyTrashSheetOpen: false });
    if (s.isArchivePopoverOpen) return set({ isArchivePopoverOpen: false });
    if (s.comparisonState.lightboxItemId) {
      return set((prev) => ({
        comparisonState: { ...prev.comparisonState, lightboxItemId: null },
      }));
    }
    const activeEl =
      typeof document !== "undefined" ? (document.activeElement as HTMLElement | null) : null;
    const isSearchInputElement = activeEl?.getAttribute?.("data-peeksort-search-input") === "true";
    if (s.isSearchFocused || isSearchInputElement) {
      if (s.searchQuery) {
        s.setSearchQuery("");
      }
      const blurTarget =
        isSearchInputElement || activeEl?.tagName === "INPUT" ? activeEl : null;
      if (blurTarget && typeof blurTarget.blur === "function") {
        blurTarget.blur();
      }
      return set((prev) => ({
        isSearchFocused: false,
        searchBlurSeq: prev.searchBlurSeq + 1,
      }));
    }
    if (s.isScanning) return void s.cancelScan();
    if (s.selectedIds.length > 1) return s.clearMultiSelection();
    if (
      s.searchQuery ||
      s.extensionFilters.length > 0 ||
      s.screenshotOnlyFilter ||
      s.tagFilter
    ) {
      return s.clearAllRightFilters();
    }
    if (s.comparisonState.focusedItemId) {
      return set((prev) => ({
        comparisonState: { ...prev.comparisonState, focusedItemId: null },
      }));
    }
    if (s.comparisonState.isCanvasExpanded) {
      return s.toggleComparisonCanvasExpanded();
    }
    if (Math.abs(s.stageZoom - 1) > 0.015) {
      return s.emitStageSignal("resetZoom");
    }
    if (s.activePool.kind === "trash") {
      return s.setActivePool({ kind: "slice", sliceIndex: 0 });
    }
  },

  showToast: (text, tone = "neutral", canUndo = false) => {
    const id = `${Date.now()}_${Math.random().toString(36).slice(2, 6)}`;
    set({ toast: { id, text, tone, canUndo } });
    scheduleToastTimer(id, 3400, get, set);
  },

  setToastHovered: (hovering) => {
    set({ isToastHovered: hovering });
    if (hovering) {
      if (toastTimer) window.clearTimeout(toastTimer);
    } else {
      const curToast = get().toast;
      if (curToast) {
        scheduleToastTimer(curToast.id, 1400, get, set);
      }
    }
  },

  onboardingDemoAction: (kind, isAutoDemo = false) => {
    const lang = get().settings.languageCode;
    const keyLabel =
      kind === "trash" ? "D" : kind === "move" ? "M" : kind === "undo" ? "Z" : "↓";

    if (onboardingKeyTimer !== null) {
      window.clearTimeout(onboardingKeyTimer);
      onboardingKeyTimer = null;
    }
    set((s) => ({
      onboardingPressedKey: keyLabel,
      onboardingUserInteracted: isAutoDemo ? s.onboardingUserInteracted : true,
    }));
    onboardingKeyTimer = window.setTimeout(() => {
      onboardingKeyTimer = null;
      set((s) => (s.onboardingPressedKey === keyLabel ? { onboardingPressedKey: null } : {}));
    }, 140);

    const showDemoToast = (key: string, tone: "danger" | "success" | "neutral") => {
      if (onboardingToastTimer !== null) {
        window.clearTimeout(onboardingToastTimer);
        onboardingToastTimer = null;
      }
      set({ onboardingToastKey: key, onboardingToastTone: tone });
      onboardingToastTimer = window.setTimeout(() => {
        onboardingToastTimer = null;
        set((s) => (s.onboardingToastKey === key ? { onboardingToastKey: null } : {}));
      }, 3600);
    };

    if (kind === "undo") {
      const last = get().onboardingLastDismissed;
      if (!last) return;
      if (onboardingDemoTimer !== null) {
        window.clearTimeout(onboardingDemoTimer);
        onboardingDemoTimer = null;
      }
      set({
        onboardingLastDismissed: null,
        onboardingSampleIndex: last.sampleIndex,
        onboardingFlyDirection: last.direction,
        onboardingVerdict: t("onboarding.verdict.ready", lang),
      });
      showDemoToast("onboarding.toast.restored", "success");
      onboardingDemoTimer = window.setTimeout(() => {
        onboardingDemoTimer = null;
        set({ onboardingFlyDirection: 0 });
      }, 24);
      return;
    }

    if (kind === "next") {
      if (onboardingDemoTimer !== null) {
        window.clearTimeout(onboardingDemoTimer);
        onboardingDemoTimer = null;
      }
      set((s) => ({
        onboardingSampleIndex: (s.onboardingSampleIndex + 1) % 4,
        onboardingFlyDirection: 0,
        onboardingVerdict: t("onboarding.verdict.switched", lang),
      }));
      return;
    }

    const dir = kind === "trash" ? -1 : 1;
    const currentIndex = get().onboardingSampleIndex % 4;
    if (onboardingDemoTimer !== null) {
      window.clearTimeout(onboardingDemoTimer);
      onboardingDemoTimer = null;
    }
    set({
      onboardingLastDismissed: { sampleIndex: currentIndex, direction: dir },
      onboardingFlyDirection: dir,
      onboardingVerdict:
        kind === "trash"
          ? t("onboarding.verdict.trashed", lang)
          : t("onboarding.verdict.switched", lang),
    });
    showDemoToast(
      kind === "trash" ? "onboarding.toast.trashed" : "onboarding.toast.moved",
      kind === "trash" ? "danger" : "neutral"
    );
    onboardingDemoTimer = window.setTimeout(() => {
      onboardingDemoTimer = null;
      set((s) => ({
        onboardingSampleIndex: (s.onboardingSampleIndex + 1) % 4,
        onboardingFlyDirection: 0,
        onboardingVerdict: t("onboarding.verdict.ready", s.settings.languageCode),
      }));
    }, 220);
  },

  openOnboardingOverlay: () => set({ isSettingsOpen: false, isOnboardingOverlayOpen: true }),

  closeOnboardingOverlay: () => set({ isOnboardingOverlayOpen: false }),

  completeOnboarding: async () => {
    const wasCompleted = get().settings.hasCompletedOnboarding;
    set({ isOnboardingOverlayOpen: false });
    if (!wasCompleted) {
      await get().updateSettings({ hasCompletedOnboarding: true });
      void get().triggerScan();
    }
  },
}));

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => window.setTimeout(resolve, ms));
}

async function executeTrashBatch(
  targets: FileItem[],
  actionType: UndoActionType,
  comparisonGroupId: string | undefined,
  bypassCloudWarning: boolean,
  get: () => WorkbenchState,
  set: (
    partial:
      | Partial<WorkbenchState>
      | ((s: WorkbenchState) => Partial<WorkbenchState>)
  ) => void
) {
  if (!isTauriRuntime()) return;
  const state = get();
  if (state.isPerformingBatchDiskAction) return;
  const lang = state.settings.languageCode;
  if (targets.length === 0) return;

  // Cloud-synced file safety warning (respects warnBeforeTrashingCloudFiles even in comparison split!)
  if (!bypassCloudWarning && state.settings.warnBeforeTrashingCloudFiles) {
    const cloudItems = targets.filter((i) => i.cloudStatus !== "local");
    if (cloudItems.length > 0) {
      set({
        pendingCloudTrashItems: targets,
        pendingCloudAction: { items: targets, actionType, comparisonGroupId },
        dontWarnCloudChecked: false,
      });
      return;
    }
  }

  get().flashDockKey(getDisplayKey(state.settings.keyBindings, "trashCurrent"));
  const visible = getVisibleQueueItems(state);
  const curIdx = visible.findIndex((i) => i.id === state.activeItemId);
  const targetIds = new Set(targets.map((i) => i.id));
  const prevHistoryIds = new Set(state.history.map((h) => h.id));
  const totalBytes = targets.reduce((s, i) => s + i.sizeBytes, 0);
  const summary =
    targets.length > 1
      ? `${tf("common.items_count", [targets.length], lang)} (${formatBytes(totalBytes)})`
      : targets[0].name;

  set({ isPerformingBatchDiskAction: true });
  await releasePreviewHandlesBeforeDiskOp(40);

  try {
    const tx = await tauriApi.trashFiles(
      targets.map((i) => ({
        id: i.id,
        path: i.path,
        previousStatus: i.status,
        sizeBytes: i.sizeBytes,
      })),
      actionType,
      summary
    );

    set((s) => ({
      items: s.items.map((it) => (targetIds.has(it.id) ? { ...it, status: "trashed" } : it)),
      history: [tx, ...s.history],
      freedBytes: s.freedBytes + totalBytes,
      tankSurgeSeq: s.tankSurgeSeq + 1,
      lastFreedDeltaBytes: totalBytes,
      pendingCloudTrashItems: null,
      pendingCloudAction: null,
      dontWarnCloudChecked: false,
      comparisonState:
        s.comparisonState.lightboxItemId && targetIds.has(s.comparisonState.lightboxItemId)
          ? { ...s.comparisonState, lightboxItemId: null, focusedItemId: null }
          : s.comparisonState,
    }));

    // Advance comparison group or queue focus cleanly (preserving state.groups so Z undo restores them!)
    if (get().activePool.kind === "comparison") {
      const remainingGroups = getActiveComparisonGroups(get());
      const prevGroupId = get().activeComparisonGroupId;
      const curStillLive = remainingGroups.find((g) => g.id === prevGroupId);
      const nextGroup = curStillLive ?? remainingGroups[0] ?? null;
      const groupChanged = nextGroup?.id !== prevGroupId;
      const gItems = nextGroup
        ? get().items.filter((i) => i.status === "pending" && nextGroup.itemIds.includes(i.id))
        : [];
      const curActiveStillInGroup =
        get().activeItemId && gItems.some((i) => i.id === get().activeItemId);
      const nextFocusedId = curActiveStillInGroup ? get().activeItemId : (gItems[0]?.id ?? null);
      set((s) => ({
        activeComparisonGroupId: nextGroup?.id ?? null,
        activeItemId: nextFocusedId,
        selectedIds: nextFocusedId ? [nextFocusedId] : [],
        selectionAnchorId: nextFocusedId,
        ...(groupChanged ? { comparisonSharedPdfMaxPages: 0 } : {}),
        comparisonState: {
          ...s.comparisonState,
          focusedItemId: nextFocusedId,
          ...(groupChanged
            ? { hiddenItemIds: [], columnWeights: {}, sharedPdfPageIndex: 0 }
            : {}),
        },
      }));
      if (gItems.length > 0) {
        void get().loadComparisonPreviews(gItems);
      }
    } else {
      const nextVisible = getVisibleQueueItems(get());
      const nextItem =
        nextVisible.length > 0
          ? nextVisible[Math.max(0, Math.min(curIdx, nextVisible.length - 1))]
          : null;
      set({
        activeItemId: nextItem?.id ?? null,
        selectedIds: nextItem ? [nextItem.id] : [],
        selectionAnchorId: nextItem?.id ?? null,
        stageZoom: 1,
        ...(!nextItem ? { previewLoadingPath: null } : {}),
      });
      if (nextItem) void get().loadPreviewForItem(nextItem);
    }

    // Recompute comparison groups asynchronously so reclaimable bytes & groups stay exact
    void get().refreshComparisons();

    get().showToast(
      actionType === "trashComparisonSplit"
        ? tf("toast.cleaned_duplicates", [targets.length, formatBytes(totalBytes)], lang)
        : `${t("onboarding.verdict.trashed", lang)} (${formatBytes(totalBytes)})`,
      "danger",
      true
    );
  } catch (err) {
    if (targets.length > 1 && isTauriRuntime()) {
      try {
        const freshHistory = await tauriApi.getActionHistory();
        const newTxs = freshHistory.filter((tx) => !prevHistoryIds.has(tx.id));
        const committedIds = new Set<string>();
        const committedPaths = new Set<string>();
        let partialFreed = 0;
        for (const tx of newTxs) {
          if (!tx.isReverted && tx.actionType.startsWith("trash")) {
            for (const rec of tx.records) {
              committedIds.add(rec.itemId);
              committedPaths.add(normalizePathKey(rec.originalPath));
              partialFreed += rec.sizeBytes;
            }
          }
        }
        const prevActive = get().activeItemId;
        set((s) => ({
          history: freshHistory,
          items:
            committedIds.size > 0
              ? s.items.map((it) =>
                  committedIds.has(it.id) || committedPaths.has(normalizePathKey(it.path))
                    ? { ...it, status: "trashed" }
                    : it
                )
              : s.items,
          freedBytes: s.freedBytes + partialFreed,
          ...(partialFreed > 0
            ? { tankSurgeSeq: s.tankSurgeSeq + 1, lastFreedDeltaBytes: partialFreed }
            : {}),
        }));
        if (committedIds.size > 0) {
          reconcileSelectionAndPreview(get, set, prevActive);
          void get().refreshComparisons();
        }
      } catch {
        // ignore secondary recovery error
      }
    }
    get().showToast(
      localizeBackendError(err, lang),
      String(err).includes("LOCKED_BY:") ? "warning" : "danger"
    );
  } finally {
    set({ isPerformingBatchDiskAction: false });
  }
}

function applyRevertToStore(
  res: RevertResult,
  set: (
    partial:
      | Partial<WorkbenchState>
      | ((s: WorkbenchState) => Partial<WorkbenchState>)
  ) => void,
  get: () => WorkbenchState,
  options?: { stayInTrashIfRemaining?: boolean }
) {
  const { transaction: tx, restoredCount, missingCount } = res;
  const lang = get().settings.languageCode;
  const prevActiveId = get().activeItemId;

  previewCacheEpoch++;

  const restoredIdSet = new Set<string>(
    res.restoredItemIds !== undefined
      ? res.restoredItemIds
      : restoredCount > 0
        ? tx.records.map((r) => r.itemId)
        : []
  );

  const restoredRecords = tx.records.filter((r) => restoredIdSet.has(r.itemId));
  const missingRecords = tx.records.filter((r) => !restoredIdSet.has(r.itemId));

  const invalidPaths = new Set<string>();
  const invalidNormPaths = new Set<string>();
  for (const r of tx.records) {
    if (r.resultingPath) {
      invalidPaths.add(r.resultingPath);
      invalidNormPaths.add(normalizePathKey(r.resultingPath));
      inFlightPreviewPromises.delete(r.resultingPath);
    }
    if (r.originalPath) {
      invalidPaths.add(r.originalPath);
      invalidNormPaths.add(normalizePathKey(r.originalPath));
      inFlightPreviewPromises.delete(r.originalPath);
    }
  }

  const missingIdSet = new Set(missingRecords.map((r) => r.itemId));
  const missingPathSet = new Set<string>();
  for (const r of missingRecords) {
    if (r.resultingPath) missingPathSet.add(normalizePathKey(r.resultingPath));
    if (r.originalPath) missingPathSet.add(normalizePathKey(r.originalPath));
  }

  const restoredById = new Map(restoredRecords.map((r) => [r.itemId, r]));
  const restoredByPath = new Map<string, (typeof restoredRecords)[number]>();
  for (const r of restoredRecords) {
    if (r.resultingPath) restoredByPath.set(normalizePathKey(r.resultingPath), r);
    if (r.originalPath) restoredByPath.set(normalizePathKey(r.originalPath), r);
  }

  const restoredBytes = tx.actionType.startsWith("trash")
    ? restoredRecords.reduce((sum, r) => sum + r.sizeBytes, 0)
    : 0;

  if (missingCount > 0 && restoredCount === 0) {
    // Files were permanently emptied from Windows Recycle Bin externally — purge ghosts from queue!
    set((s) => {
      const nextCache = { ...s.previewCache };
      for (const p of invalidPaths) delete nextCache[p];
      return {
        items: s.items.filter(
          (it) =>
            !missingIdSet.has(it.id) &&
            !missingPathSet.has(normalizePathKey(it.path))
        ),
        history: s.history.map((h) => (h.id === tx.id ? { ...h, isReverted: true } : h)),
        previewCache: nextCache,
        previewCacheOrder: s.previewCacheOrder.filter(
          (p) => !invalidPaths.has(p) && !invalidNormPaths.has(normalizePathKey(p))
        ),
      };
    });
    reconcileSelectionAndPreview(get, set, prevActiveId);
    get().showToast(t("toast.undo_missing_all", lang), "warning");
    void get().refreshComparisons();
    return;
  }

  const matchedRestoredItemIds: string[] = [];

  set((s) => {
    const nextCache = { ...s.previewCache };
    for (const p of invalidPaths) delete nextCache[p];

    const nextItems: FileItem[] = [];
    for (const it of s.items) {
      const normPath = normalizePathKey(it.path);
      if (missingIdSet.has(it.id) || missingPathSet.has(normPath)) {
        // Purge missing ghost records instead of leaving stale rows
        continue;
      }
      const rec = restoredById.get(it.id) ?? restoredByPath.get(normPath);
      if (rec) {
        matchedRestoredItemIds.push(it.id);
        const meta = extractPathMeta(rec.originalPath);
        nextItems.push({
          ...it,
          path: rec.originalPath,
          name: meta.name || it.name,
          extension: meta.extension,
          parentPath: meta.parentPath || it.parentPath,
          parentName: meta.parentName || it.parentName,
          status: rec.previousStatus,
        });
      } else {
        nextItems.push(it);
      }
    }

    return {
      items: nextItems,
      history: s.history.map((h) => (h.id === tx.id ? { ...h, isReverted: true } : h)),
      freedBytes: Math.max(0, s.freedBytes - restoredBytes),
      previewCache: nextCache,
      previewCacheOrder: s.previewCacheOrder.filter(
        (p) => !invalidPaths.has(p) && !invalidNormPaths.has(normalizePathKey(p))
      ),
    };
  });

  // If restored files were no longer in s.items (e.g. Undo after rescan), resync via lightweight scan
  if (restoredRecords.length > 0 && matchedRestoredItemIds.length === 0) {
    reconcileSelectionAndPreview(get, set, prevActiveId);
    if (missingCount > 0) {
      get().showToast(tf("toast.undo_missing_partial", [restoredCount, missingCount], lang), "warning");
    } else {
      get().showToast(`${t("action.undo", lang)}: ${tx.summary}`, "success");
    }
    void get().triggerScan();
    return;
  }

  // Pool & focus reconciliation
  const curPool = get().activePool;
  const firstId = matchedRestoredItemIds[0] ?? restoredRecords[0]?.itemId;
  const restoredItem = firstId ? get().items.find((i) => i.id === firstId) : undefined;

  if (options?.stayInTrashIfRemaining && curPool.kind === "trash") {
    const remainingTrashed = get().items.some((i) => i.status === "trashed");
    if (remainingTrashed) {
      reconcileSelectionAndPreview(get, set, prevActiveId);
    } else {
      set({ activePool: { kind: "slice", sliceIndex: 0 } });
      const visible = getVisibleQueueItems(get());
      const focusItem =
        restoredItem && visible.some((i) => i.id === restoredItem.id)
          ? restoredItem
          : (visible[0] ?? null);
      set({
        activeItemId: focusItem?.id ?? null,
        selectedIds: focusItem ? [focusItem.id] : [],
        selectionAnchorId: focusItem?.id ?? null,
      });
      if (focusItem) void get().loadPreviewForItem(focusItem);
    }
  } else if (restoredItem) {
    if (restoredItem.status === "pending" && curPool.kind === "trash") {
      set({ activePool: { kind: "slice", sliceIndex: 0 } });
    }
    let visible = getVisibleQueueItems(get());
    const poolNow = get().activePool;
    if (
      !visible.some((i) => i.id === restoredItem.id) &&
      restoredItem.status === "pending" &&
      poolNow.kind === "slice" &&
      poolNow.sliceIndex !== 0
    ) {
      // Restored file belongs to a different slice — switch to Slice 0 so the user sees it if not filtered out
      const slice0Visible = getVisibleQueueItems({
        ...get(),
        activePool: { kind: "slice", sliceIndex: 0 },
      });
      if (slice0Visible.some((i) => i.id === restoredItem.id)) {
        set({ activePool: { kind: "slice", sliceIndex: 0 } });
        visible = slice0Visible;
      }
    }
    if (visible.some((i) => i.id === restoredItem.id)) {
      set({
        activeItemId: restoredItem.id,
        selectedIds: [restoredItem.id],
        selectionAnchorId: restoredItem.id,
        stageZoom: 1,
      });
      if (get().activePool.kind !== "comparison") {
        void get().loadPreviewForItem(restoredItem);
      }
    } else {
      reconcileSelectionAndPreview(get, set, prevActiveId);
    }
  } else {
    reconcileSelectionAndPreview(get, set, prevActiveId);
  }

  if (missingCount > 0) {
    get().showToast(tf("toast.undo_missing_partial", [restoredCount, missingCount], lang), "warning");
  } else {
    get().showToast(`${t("action.undo", lang)}: ${tx.summary}`, "success");
  }
  void get().refreshComparisons();
}
