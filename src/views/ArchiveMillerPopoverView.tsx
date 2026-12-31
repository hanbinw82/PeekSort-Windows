import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  ChevronRight,
  Cloud,
  Download,
  ExternalLink,
  FileText,
  Film,
  Folder,
  FolderOpen,
  FolderPlus,
  HardDrive,
  Home,
  Image as ImageIcon,
  Monitor,
  Music,
  Pin,
  PinOff,
  Search,
  X,
} from "lucide-react";
import { PhysicalKeycap } from "../components/DesignPrimitives";
import { getVisibleQueueItems, useWorkbenchStore } from "../store/workbenchStore";
import { isTauriRuntime, tauriApi } from "../services/tauriBridge";
import type { DirectoryEntry, QuickLocation } from "../types/peeksort";
import { formatBytes, localizeBackendError, t, tf } from "../i18n";

interface MillerColumn {
  parentPath: string;
  entries: DirectoryEntry[];
  selectedIndex: number;
}

interface BreadcrumbNode {
  label: string;
  path: string;
  colIndex: number; // -1 for root quick location, 0..N for miller columns
}

function locationIcon(loc: QuickLocation): React.ComponentType<{ size?: number }> {
  const id = (loc.id || "").toLowerCase();
  const icon = (loc.icon || "").toLowerCase();
  if (id.includes("home") || icon.includes("home")) return Home;
  if (id.includes("download") || icon.includes("download")) return Download;
  if (id.includes("desktop") || icon.includes("desktop") || icon.includes("monitor")) return Monitor;
  if (id.includes("doc") || icon.includes("doc")) return FileText;
  if (id.includes("pic") || id.includes("photo") || icon.includes("image")) return ImageIcon;
  if (id.includes("video") || id.includes("movie") || icon.includes("film")) return Film;
  if (id.includes("music") || id.includes("audio") || icon.includes("music")) return Music;
  if (id.includes("cloud") || id.includes("onedrive") || id.includes("dropbox") || icon.includes("cloud")) {
    return Cloud;
  }
  if (id.includes("drive") || id.includes("vol") || icon.includes("drive") || icon.includes("hard")) {
    return HardDrive;
  }
  return Folder;
}

function basenameOf(p: string): string {
  const parts = p.split(/[\\/]/).filter(Boolean);
  if (parts.length === 0) return p;
  return parts[parts.length - 1];
}

function normalizeWinPath(p: string): string {
  if (!p) return "";
  let norm = p.trim().replace(/\//g, "\\").toLowerCase();
  if (/^[a-z]:$/.test(norm)) {
    return `${norm}\\`;
  }
  while (norm.length > 1 && norm.endsWith("\\") && !/^[a-z]:\\$/.test(norm)) {
    norm = norm.slice(0, -1);
  }
  return norm;
}

function abbreviateHome(rawPath: string, homeDir?: string): string {
  if (!rawPath) return "";
  if (!homeDir) return rawPath;
  const normHome = homeDir.replace(/\\/g, "/").replace(/\/+$/, "");
  if (!normHome) return rawPath;
  const normRaw = rawPath.replace(/\\/g, "/");
  const lowerRaw = normRaw.toLowerCase();
  const lowerHome = normHome.toLowerCase();
  if (lowerRaw === lowerHome) return "~";
  if (lowerRaw.startsWith(lowerHome) && normRaw.charAt(normHome.length) === "/") {
    const rest = normRaw.slice(normHome.length + 1).replace(/^\/+/, "");
    return rest ? `~\\${rest.replace(/\//g, "\\")}` : "~";
  }
  return rawPath;
}

function headTruncatedPath(rawPath: string, maxChars = 54): string {
  if (!rawPath || rawPath.length <= maxChars) return rawPath;
  return `…${rawPath.slice(rawPath.length - (maxChars - 1))}`;
}

/**
 * 1:1 port of macOS ArchiveMillerPopoverView.swift:
 * - Wired to store.archiveSignal (no duplicate fighting global capture listener)
 * - 1–9 Quick Slots (pinned vs recent styling + context menu)
 * - `/` Multi-depth async fuzzy directory search via `tauriApi.searchDirectories` with `↑/↓` selection while focused
 * - Clickable Breadcrumb Trail + `N` New Folder inline creator (creates & enters)
 * - Grouped Quick Access Sidebar (Favorites / Locations / Other) navigable via keyboard Column -1
 * - Infinite-depth Miller Columns with vertical & horizontal auto-scroll
 * - Bottom bar: head-truncated destination + Pin Current Directory toggle + `[Esc]` Close + `[Enter]` Archive
 */
export const ArchiveMillerPopoverView: React.FC = () => {
  const isOpen = useWorkbenchStore((s) => s.isArchivePopoverOpen);
  if (!isOpen) return null;
  return <ArchiveMillerPopoverContent />;
};

const ArchiveMillerPopoverContent: React.FC = () => {
  const isOpen = true;
  const env = useWorkbenchStore((s) => s.environment);
  const settings = useWorkbenchStore((s) => s.settings);
  const selectedIds = useWorkbenchStore((s) => s.selectedIds);
  const activeItemId = useWorkbenchStore((s) => s.activeItemId);
  const archiveSignal = useWorkbenchStore((s) => s.archiveSignal);

  const setOpen = useWorkbenchStore((s) => s.setArchivePopoverOpen);
  const archiveToDirectory = useWorkbenchStore((s) => s.archiveToDirectory);
  const togglePinArchivePath = useWorkbenchStore((s) => s.togglePinArchivePath);
  const revealActiveInExplorer = useWorkbenchStore((s) => s.revealActiveInExplorer);
  const showToast = useWorkbenchStore((s) => s.showToast);

  // Target items summary for header & confirm CTA (only computed while popover is mounted/open!)
  const items = useWorkbenchStore((s) => s.items);
  const activeTargets = useMemo(() => {
    const state = useWorkbenchStore.getState();
    const visible = getVisibleQueueItems(state);
    const selectedSet = new Set(selectedIds);
    const list = visible.filter((i) =>
      selectedSet.size > 0 ? selectedSet.has(i.id) : i.id === activeItemId
    );
    if (list.length > 0) return list;
    const fallback = items.find((i) => i.id === activeItemId);
    return fallback ? [fallback] : [];
  }, [items, selectedIds, activeItemId]);

  const isMultiSelect = activeTargets.length > 1;
  const totalSelectedBytes = useMemo(
    () => activeTargets.reduce((sum, it) => sum + it.sizeBytes, 0),
    [activeTargets]
  );

  // Flat ordered sidebar locations & grouped sections
  const groupedSidebar = useMemo(() => {
    const locs = env?.quickLocations ?? [];
    const groups: Array<{ key: "favorites" | "locations" | "others"; titleKey: string; items: QuickLocation[] }> = [
      { key: "favorites", titleKey: "archive.section_favorites", items: [] },
      { key: "locations", titleKey: "archive.section_locations", items: [] },
      { key: "others", titleKey: "archive.section_others", items: [] },
    ];
    for (const loc of locs) {
      const sec = loc.section === "locations" || loc.section === "others" ? loc.section : "favorites";
      const bucket = groups.find((g) => g.key === sec) ?? groups[0];
      bucket.items.push(loc);
    }
    return groups.filter((g) => g.items.length > 0);
  }, [env?.quickLocations]);

  const flatSidebarLocations = useMemo(
    () => groupedSidebar.flatMap((g) => g.items),
    [groupedSidebar]
  );

  const [selectedSidebarIdx, setSelectedSidebarIdx] = useState(0);
  const [columns, setColumns] = useState<MillerColumn[]>([]);
  /** -1 = Quick Access Sidebar focused, 0..N = Miller column focused */
  const [activeColIdx, setActiveColIdx] = useState(0);
  const [searchText, setSearchText] = useState("");
  const [searchResults, setSearchResults] = useState<DirectoryEntry[]>([]);
  const [searchSelectedIdx, setSearchSelectedIdx] = useState(0);
  const [isSearchFocused, setIsSearchFocused] = useState(false);
  const [isCreatingFolder, setIsCreatingFolder] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [slotMenu, setSlotMenu] = useState<{ path: string; x: number; y: number } | null>(null);

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const newFolderInputRef = useRef<HTMLInputElement | null>(null);
  const columnsScrollRef = useRef<HTMLDivElement | null>(null);
  const sidebarContainerRef = useRef<HTMLElement | null>(null);
  const searchListRef = useRef<HTMLDivElement | null>(null);
  const lastSignalSeqRef = useRef<number>(archiveSignal.seq);
  const searchReqSeqRef = useRef<number>(0);
  const rootReqSeqRef = useRef<number>(0);
  const columnReqSeqRef = useRef<number>(0);
  const columnsRef = useRef<MillerColumn[]>(columns);
  columnsRef.current = columns;

  const lang = settings.languageCode;

  const pinnedPathSet = useMemo(
    () => new Set(settings.pinnedArchivePaths.map(normalizeWinPath)),
    [settings.pinnedArchivePaths]
  );

  // Quick slots 1..9 (pinned first, then recent, case-insensitive deduplicated)
  const quickSlots = useMemo(() => {
    const seen = new Set<string>();
    const merged: string[] = [];
    for (const p of [...settings.pinnedArchivePaths, ...settings.recentArchivePaths]) {
      const key = normalizeWinPath(p);
      if (!key || seen.has(key)) continue;
      seen.add(key);
      merged.push(p);
      if (merged.length >= 9) break;
    }
    return merged;
  }, [settings.pinnedArchivePaths, settings.recentArchivePaths]);

  const loadRoot = useCallback(
    async (rootPath: string, focusColumn = false) => {
      const reqId = ++rootReqSeqRef.current;
      columnReqSeqRef.current += 1;
      try {
        const entries = isTauriRuntime() ? await tauriApi.listDirectory(rootPath) : [];
        if (reqId !== rootReqSeqRef.current) return;
        setColumns([
          {
            parentPath: rootPath,
            entries,
            selectedIndex: focusColumn && entries.length > 0 ? 0 : -1,
          },
        ]);
        setActiveColIdx(focusColumn && entries.length > 0 ? 0 : -1);
      } catch {
        if (reqId !== rootReqSeqRef.current) return;
        setColumns([{ parentPath: rootPath, entries: [], selectedIndex: -1 }]);
        setActiveColIdx(-1);
      }
    },
    []
  );

  // Initialize when popover opens
  useEffect(() => {
    if (!isOpen) {
      rootReqSeqRef.current += 1;
      columnReqSeqRef.current += 1;
      setSlotMenu(null);
      return;
    }
    lastSignalSeqRef.current = archiveSignal.seq;
    setSearchText("");
    setSearchResults([]);
    setSearchSelectedIdx(0);
    setIsCreatingFolder(false);
    setNewFolderName("");
    setSlotMenu(null);

    const firstLoc = flatSidebarLocations[0];
    setSelectedSidebarIdx(0);
    const startDir = firstLoc?.path ?? env?.homeDir ?? "";
    if (startDir) {
      void loadRoot(startDir, false);
    }
  }, [isOpen]); // eslint-disable-line react-hooks/exhaustive-deps

  // Focus inline new folder input when toggled open
  useEffect(() => {
    if (isCreatingFolder) {
      window.setTimeout(() => newFolderInputRef.current?.focus(), 0);
    }
  }, [isCreatingFolder]);

  // Dismiss slot context menu on outside click
  useEffect(() => {
    if (!slotMenu) return;
    const dismiss = () => setSlotMenu(null);
    window.addEventListener("mousedown", dismiss);
    return () => window.removeEventListener("mousedown", dismiss);
  }, [slotMenu]);

  // Real async multi-depth fuzzy directory search (debounced 110ms)
  useEffect(() => {
    if (!isOpen) return;
    const query = searchText.trim();
    if (!query) {
      setSearchResults([]);
      setSearchSelectedIdx(0);
      return;
    }

    const reqId = ++searchReqSeqRef.current;
    const timer = window.setTimeout(async () => {
      const currentCols = columnsRef.current;
      const seeds = Array.from(
        new Set([
          ...settings.pinnedArchivePaths,
          ...settings.recentArchivePaths,
          ...flatSidebarLocations.map((l) => l.path),
          ...(currentCols[0]?.parentPath ? [currentCols[0].parentPath] : []),
        ])
      ).filter(Boolean);

      try {
        if (isTauriRuntime()) {
          const matches = await tauriApi.searchDirectories(query, seeds);
          if (reqId !== searchReqSeqRef.current) return;
          setSearchResults(matches);
          setSearchSelectedIdx(0);
        } else {
          // Non-Tauri dev fallback
          const lower = query.toLowerCase();
          const local = currentCols.flatMap((c) => c.entries).filter((e) =>
            e.name.toLowerCase().includes(lower)
          );
          setSearchResults(local);
          setSearchSelectedIdx(0);
        }
      } catch {
        if (reqId !== searchReqSeqRef.current) return;
        setSearchResults([]);
        setSearchSelectedIdx(0);
      }
    }, 110);

    return () => window.clearTimeout(timer);
  }, [isOpen, searchText, settings.pinnedArchivePaths, settings.recentArchivePaths, flatSidebarLocations]);

  /**
   * Peek children of `entry` into column `colIdx + 1` with `selectedIndex: -1` (no auto-selected child).
   * When `focusChild` is false (single-click or Up/Down), `activeColIdx` stays on `colIdx` so
   * `millerTargetDirectory` remains `entry.path`! When `focusChild` is true (ArrowRight), focus moves
   * into the child column and highlights its first entry if available.
   */
  const peekOrEnter = useCallback(
    async (colIdx: number, entry: DirectoryEntry, focusChild: boolean) => {
      const rootId = rootReqSeqRef.current;
      const reqId = ++columnReqSeqRef.current;
      try {
        const children = isTauriRuntime() ? await tauriApi.listDirectory(entry.path) : [];
        if (rootId !== rootReqSeqRef.current || reqId !== columnReqSeqRef.current) return;
        setColumns((prev) => {
          const next = prev.slice(0, colIdx + 1);
          next.push({
            parentPath: entry.path,
            entries: children,
            selectedIndex: focusChild && children.length > 0 ? 0 : -1,
          });
          return next;
        });
        if (focusChild) {
          setActiveColIdx(colIdx + 1);
        }
      } catch {
        if (rootId !== rootReqSeqRef.current || reqId !== columnReqSeqRef.current) return;
        setColumns((prev) => prev.slice(0, colIdx + 1));
      }
    },
    []
  );

  // Scroll horizontal Miller columns to rightmost active column (auto avoids backlog during rapid stepping)
  useEffect(() => {
    const el = columnsScrollRef.current;
    if (!el) return;
    el.scrollTo({ left: el.scrollWidth, behavior: "auto" });
  }, [columns.length, activeColIdx]);

  // Scroll highlighted search result into view only when search index changes
  useEffect(() => {
    const container = searchListRef.current;
    if (!container) return;
    const activeEl = container.querySelector<HTMLElement>("[data-search-active='true']");
    activeEl?.scrollIntoView({ block: "nearest", behavior: "auto" });
  }, [searchSelectedIdx, searchResults.length]);

  // Scroll highlighted sidebar location into view only when selectedSidebarIdx changes
  useEffect(() => {
    const container = sidebarContainerRef.current;
    if (!container) return;
    const activeEl = container.querySelector<HTMLElement>("[data-sidebar-active='true']");
    activeEl?.scrollIntoView({ block: "nearest", behavior: "auto" });
  }, [selectedSidebarIdx]);

  // Scroll highlighted active Miller row into view only when selection changes
  const activeColSelectedRow = activeColIdx >= 0 ? (columns[activeColIdx]?.selectedIndex ?? -1) : -1;
  useEffect(() => {
    if (activeColIdx < 0 || activeColSelectedRow < 0) return;
    const container = columnsScrollRef.current;
    if (!container) return;
    const activeEl = container.querySelector<HTMLElement>("[data-miller-active='true']");
    activeEl?.scrollIntoView({ block: "nearest", behavior: "auto" });
  }, [activeColIdx, activeColSelectedRow]);

  // Compute current target destination directory
  const activeSearchTarget = useMemo(() => {
    if (!searchText.trim() || searchResults.length === 0) return null;
    const idx = Math.min(Math.max(0, searchSelectedIdx), searchResults.length - 1);
    return searchResults[idx]?.path ?? null;
  }, [searchText, searchResults, searchSelectedIdx]);

  const millerTargetDirectory = useMemo(() => {
    if (activeColIdx === -1) {
      return flatSidebarLocations[selectedSidebarIdx]?.path ?? columns[0]?.parentPath ?? env?.homeDir ?? "";
    }
    const col = columns[activeColIdx];
    if (!col) return env?.homeDir ?? "";
    const entry = col.selectedIndex >= 0 ? col.entries[col.selectedIndex] : undefined;
    return entry ? entry.path : col.parentPath;
  }, [activeColIdx, flatSidebarLocations, selectedSidebarIdx, columns, env?.homeDir]);

  const hasSearchQuery = searchText.trim().length > 0;
  const effectiveTargetDirectory: string | null = hasSearchQuery
    ? activeSearchTarget
    : millerTargetDirectory || null;

  // Build clickable breadcrumb nodes
  const breadcrumbs = useMemo<BreadcrumbNode[]>(() => {
    const nodes: BreadcrumbNode[] = [];
    const rootLoc = flatSidebarLocations[selectedSidebarIdx];
    const rootPath = columns[0]?.parentPath ?? rootLoc?.path ?? env?.homeDir ?? "";
    if (!rootPath) return nodes;

    const rootLabel =
      rootLoc && normalizeWinPath(rootLoc.path) === normalizeWinPath(rootPath)
        ? rootLoc.titleKey
          ? t(rootLoc.titleKey, lang)
          : rootLoc.name
        : basenameOf(rootPath);

    nodes.push({ label: rootLabel, path: rootPath, colIndex: -1 });

    // Add each selected folder along the active path (skip trailing peek-only column with selectedIndex === -1)
    for (let i = 0; i <= activeColIdx && i < columns.length; i++) {
      const col = columns[i];
      if (col.selectedIndex >= 0 && col.entries[col.selectedIndex]) {
        const sel = col.entries[col.selectedIndex];
        nodes.push({ label: sel.name, path: sel.path, colIndex: i });
      }
    }
    return nodes;
  }, [flatSidebarLocations, selectedSidebarIdx, columns, activeColIdx, env?.homeDir, lang]);

  const handleCreateFolder = useCallback(async () => {
    const trimmed = newFolderName.trim();
    const parent = millerTargetDirectory || columnsRef.current[Math.max(0, activeColIdx)]?.parentPath;
    if (!parent || !trimmed) {
      setIsCreatingFolder(false);
      setNewFolderName("");
      return;
    }
    try {
      const created = await tauriApi.createDirectory(parent, trimmed);
      // Reload parent column & drill directly into newly created folder (1:1 macOS "创建并进入")
      const siblings = await tauriApi.listDirectory(parent);
      const normCreated = normalizeWinPath(created.path);
      const normParent = normalizeWinPath(parent);
      const createdIdx = Math.max(
        0,
        siblings.findIndex((e) => normalizeWinPath(e.path) === normCreated)
      );

      const prev = columnsRef.current;
      const matchColIdx = prev.findIndex((c) => normalizeWinPath(c.parentPath) === normParent);
      const nextCols: MillerColumn[] =
        matchColIdx >= 0
          ? [
              ...prev.slice(0, matchColIdx),
              { parentPath: parent, entries: siblings, selectedIndex: createdIdx },
              { parentPath: created.path, entries: [], selectedIndex: -1 },
            ]
          : [
              ...prev.slice(0, Math.max(0, activeColIdx) + 1),
              { parentPath: parent, entries: siblings, selectedIndex: createdIdx },
              { parentPath: created.path, entries: [], selectedIndex: -1 },
            ];

      columnReqSeqRef.current += 1;
      setColumns(nextCols);
      setActiveColIdx(nextCols.length - 1);

      setNewFolderName("");
      setIsCreatingFolder(false);
      showToast(tf("archive.created_toast", [trimmed], lang), "success");
    } catch (err) {
      showToast(localizeBackendError(err, lang), "danger");
      setIsCreatingFolder(false);
    }
  }, [newFolderName, millerTargetDirectory, activeColIdx, showToast, lang]);

  // Consume store.archiveSignal (routed cleanly from App.tsx -> router.ts -> emitArchiveSignal)
  useEffect(() => {
    if (!isOpen) return;
    if (archiveSignal.seq === lastSignalSeqRef.current) return;
    lastSignalSeqRef.current = archiveSignal.seq;

    const isSearching = searchText.trim().length > 0;

    switch (archiveSignal.kind) {
      case "focusSearch":
        searchInputRef.current?.focus();
        break;

      case "newFolder":
        setIsCreatingFolder(true);
        break;

      case "quickSlot": {
        const slotNum = archiveSignal.slot ?? 1;
        const target = quickSlots[slotNum - 1];
        if (target) {
          void archiveToDirectory(target);
        } else {
          showToast(tf("archive.no_slot_toast", [slotNum], lang), "neutral");
        }
        break;
      }

      case "up": {
        if (isSearching && searchResults.length > 0) {
          setSearchSelectedIdx((idx) => Math.max(0, idx - 1));
        } else if (activeColIdx === -1) {
          if (flatSidebarLocations.length > 0) {
            const nextIdx = Math.max(0, selectedSidebarIdx - 1);
            setSelectedSidebarIdx(nextIdx);
            void loadRoot(flatSidebarLocations[nextIdx].path, false);
          }
        } else {
          const curCol = columns[activeColIdx];
          if (curCol && curCol.entries.length > 0) {
            const nextRow = Math.max(0, (curCol.selectedIndex < 0 ? 0 : curCol.selectedIndex) - 1);
            setColumns((prev) =>
              prev.slice(0, activeColIdx + 1).map((c, idx) =>
                idx === activeColIdx ? { ...c, selectedIndex: nextRow } : c
              )
            );
            const nextEntry = curCol.entries[nextRow];
            if (nextEntry) void peekOrEnter(activeColIdx, nextEntry, false);
          }
        }
        break;
      }

      case "down": {
        if (isSearching && searchResults.length > 0) {
          setSearchSelectedIdx((idx) => Math.min(searchResults.length - 1, idx + 1));
        } else if (activeColIdx === -1) {
          if (flatSidebarLocations.length > 0) {
            const nextIdx = Math.min(flatSidebarLocations.length - 1, selectedSidebarIdx + 1);
            setSelectedSidebarIdx(nextIdx);
            void loadRoot(flatSidebarLocations[nextIdx].path, false);
          }
        } else {
          const curCol = columns[activeColIdx];
          if (curCol && curCol.entries.length > 0) {
            const nextRow = Math.min(curCol.entries.length - 1, curCol.selectedIndex + 1);
            setColumns((prev) =>
              prev.slice(0, activeColIdx + 1).map((c, idx) =>
                idx === activeColIdx ? { ...c, selectedIndex: nextRow } : c
              )
            );
            const nextEntry = curCol.entries[nextRow];
            if (nextEntry) void peekOrEnter(activeColIdx, nextEntry, false);
          }
        }
        break;
      }

      case "parent": {
        if (activeColIdx > 0) {
          const prevIdx = activeColIdx - 1;
          setActiveColIdx(prevIdx);
          setColumns((prev) =>
            prev.slice(0, prevIdx + 2).map((c, i) =>
              i === prevIdx + 1 ? { ...c, selectedIndex: -1 } : c
            )
          );
        } else if (activeColIdx === 0) {
          setActiveColIdx(-1);
          setColumns((prev) =>
            prev.slice(0, 1).map((c) => ({ ...c, selectedIndex: -1 }))
          );
        }
        break;
      }

      case "child": {
        if (activeColIdx === -1) {
          if (columns[0] && columns[0].entries.length > 0) {
            setActiveColIdx(0);
            setColumns((prev) =>
              prev.slice(0, 1).map((c) => ({ ...c, selectedIndex: 0 }))
            );
            void peekOrEnter(0, columns[0].entries[0], false);
          }
        } else {
          const col = columns[activeColIdx];
          const entry = col && col.selectedIndex >= 0 ? col.entries[col.selectedIndex] : undefined;
          if (entry) {
            const nextCol = columns[activeColIdx + 1];
            if (nextCol && normalizeWinPath(nextCol.parentPath) === normalizeWinPath(entry.path)) {
              if (nextCol.entries.length > 0) {
                setActiveColIdx(activeColIdx + 1);
                setColumns((prev) =>
                  prev.slice(0, activeColIdx + 2).map((c, i) =>
                    i === activeColIdx + 1 ? { ...c, selectedIndex: 0 } : c
                  )
                );
                void peekOrEnter(activeColIdx + 1, nextCol.entries[0], false);
              }
            } else {
              void peekOrEnter(activeColIdx, entry, true);
            }
          }
        }
        break;
      }

      case "confirm": {
        if (isCreatingFolder) {
          void handleCreateFolder();
        } else if (effectiveTargetDirectory) {
          void archiveToDirectory(effectiveTargetDirectory);
        }
        break;
      }
    }
  }, [
    isOpen,
    archiveSignal,
    searchText,
    searchResults,
    activeColIdx,
    flatSidebarLocations,
    selectedSidebarIdx,
    columns,
    quickSlots,
    isCreatingFolder,
    effectiveTargetDirectory,
    archiveToDirectory,
    peekOrEnter,
    loadRoot,
    handleCreateFolder,
    showToast,
    lang,
  ]);

  const isTargetPinned =
    Boolean(millerTargetDirectory) && pinnedPathSet.has(normalizeWinPath(millerTargetDirectory));

  const targetStageTitle = useMemo(() => {
    if (breadcrumbs.length > 0) {
      return breadcrumbs[breadcrumbs.length - 1].label;
    }
    return effectiveTargetDirectory ? basenameOf(effectiveTargetDirectory) : "";
  }, [breadcrumbs, effectiveTargetDirectory]);

  return (
    <div
      className="ck-modal-backdrop fixed inset-0 z-50 flex items-center justify-center p-6"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) setOpen(false);
      }}
    >
      <div className="ck-popover-glass w-[min(920px,calc(100vw-88px))] h-[min(560px,calc(100vh-96px))] rounded-[20px] p-5 flex flex-col gap-3 overflow-hidden relative">
        {/* Row 1: Header Title (File Name / Multi-Select Bytes) + Clean Fuzzy Search Box (1:1 macOS — zero redundant close ×) */}
        <div className="flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-2 min-w-0">
            <FolderPlus size={16} strokeWidth={2} className="shrink-0" style={{ color: "var(--ck-accent)" }} />
            {isMultiSelect ? (
              <div className="flex items-baseline gap-2 min-w-0">
                <span
                  className="text-[14px] font-semibold tabular-nums shrink-0"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  {tf("action.archive_batch", [activeTargets.length], lang)}
                </span>
                <span
                  className="font-mono-ck text-[12px] shrink-0"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  {formatBytes(totalSelectedBytes)}
                </span>
              </div>
            ) : (
              <div className="flex items-baseline gap-2 min-w-0">
                <span
                  className="text-[14px] font-semibold shrink-0"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  {t("action.archive", lang)}
                </span>
                {activeTargets[0] && (
                  <>
                    <span
                      className="text-[12px] shrink-0"
                      style={{ color: "var(--ck-outline)" }}
                    >
                      ·
                    </span>
                    <span
                      className="text-[13px] truncate"
                      style={{ color: "var(--ck-on-surface-variant)" }}
                      title={activeTargets[0].name}
                    >
                      {activeTargets[0].name}
                    </span>
                  </>
                )}
              </div>
            )}
          </div>

          <div
            className="w-[236px] h-[32px] flex items-center gap-1.5 px-2.5 rounded-[8px] shrink-0"
            style={{
              background: "var(--ck-surface-container)",
              border: isSearchFocused
                ? "1px solid color-mix(in srgb, var(--ck-accent) 75%, transparent)"
                : "1px solid var(--ck-outline-variant)",
              boxShadow: isSearchFocused
                ? "0 0 0 3px color-mix(in srgb, var(--ck-accent) 11%, transparent)"
                : "0 1px 2px rgba(0,0,0,0.02)",
              transition: "border-color 120ms ease-out, box-shadow 120ms ease-out",
            }}
          >
            <Search
              size={14}
              strokeWidth={1.75}
              className="shrink-0"
              style={{
                color: isSearchFocused ? "var(--ck-accent)" : "var(--ck-on-surface-muted)",
              }}
            />
            <input
              ref={searchInputRef}
              type="text"
              value={searchText}
              onFocus={() => setIsSearchFocused(true)}
              onBlur={() => setIsSearchFocused(false)}
              onChange={(e) => setSearchText(e.target.value)}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Escape") {
                  e.preventDefault();
                  e.stopPropagation();
                  if (searchText) {
                    setSearchText("");
                  } else {
                    searchInputRef.current?.blur();
                  }
                } else if (e.key === "Enter" && effectiveTargetDirectory) {
                  e.preventDefault();
                  e.stopPropagation();
                  void archiveToDirectory(effectiveTargetDirectory);
                }
              }}
              placeholder={t("archive.filter_placeholder", lang)}
              className="flex-1 min-w-0 bg-transparent outline-none text-[12px]"
              style={{ color: "var(--ck-on-surface)" }}
            />
            {searchText ? (
              <button
                type="button"
                onClick={() => setSearchText("")}
                className="cursor-pointer opacity-70 hover:opacity-100"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                <X size={12} />
              </button>
            ) : (
              !isSearchFocused && (
                <span
                  className="font-mono-ck text-[11px] px-1 opacity-70"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  /
                </span>
              )
            )}
          </div>
        </div>

        {/* Row 2: 1–9 Quick Archive Slots (Pinned vs Recent Distinct Styling) */}
        {quickSlots.length > 0 && (
          <div className="ck-no-scrollbar flex items-center gap-1.5 overflow-x-auto pb-0.5 shrink-0">
            <span
              className="text-[12px] font-medium shrink-0 pr-1"
              style={{ color: "var(--ck-on-surface-muted)" }}
            >
              {t("archive.section_favorites", lang)}
            </span>
            {quickSlots.map((slotPath, idx) => {
              const name = basenameOf(slotPath);
              const isPinned = pinnedPathSet.has(normalizeWinPath(slotPath));
              return (
                <div
                  key={slotPath}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    setSlotMenu({ path: slotPath, x: e.clientX, y: e.clientY });
                  }}
                  title={slotPath}
                  className="inline-flex items-center gap-1.5 px-2 py-1 rounded-[8px] shrink-0 text-[12px] transition-colors"
                  style={{
                    background: isPinned
                      ? "color-mix(in srgb, var(--ck-accent-container) 78%, var(--ck-surface-container))"
                      : "var(--ck-surface-container)",
                    border: isPinned
                      ? "1px solid var(--ck-accent-border)"
                      : "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <button
                    type="button"
                    onClick={() => void archiveToDirectory(slotPath)}
                    className="inline-flex items-center gap-1.5 cursor-pointer"
                    style={{ color: "var(--ck-on-surface)" }}
                  >
                    <PhysicalKeycap
                      label={String(idx + 1)}
                      variant={isPinned ? "accentSoft" : "surface"}
                      size="xs"
                    />
                    {isPinned && (
                      <Pin size={10} style={{ color: "var(--ck-accent)" }} />
                    )}
                    <span className="font-medium max-w-[120px] truncate">{name}</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => void togglePinArchivePath(slotPath)}
                    title={isPinned ? t("archive.unpin_folder", lang) : t("archive.pin_folder", lang)}
                    className="cursor-pointer opacity-60 hover:opacity-100 ml-0.5"
                    style={{
                      color: isPinned ? "var(--ck-accent)" : "var(--ck-on-surface-muted)",
                    }}
                  >
                    {isPinned ? <PinOff size={12} /> : <Pin size={12} />}
                  </button>
                </div>
              );
            })}
          </div>
        )}

        {/* Row 2.5: Multi-Depth Fuzzy Search Results Dropdown */}
        {hasSearchQuery && (
          <div
            className="rounded-[12px] overflow-hidden shrink-0"
            style={{
              background: "var(--ck-surface-container)",
              border: "1px solid var(--ck-accent-border)",
            }}
          >
            {searchResults.length === 0 ? (
              <div className="px-3.5 py-2.5 flex items-center justify-between gap-3">
                <span
                  className="text-[12px] truncate"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  {t("archive.empty_folder", lang)} · “{searchText.trim()}”
                </span>
                <button
                  type="button"
                  onClick={() => {
                    setNewFolderName(searchText.trim());
                    setSearchText("");
                    setIsCreatingFolder(true);
                  }}
                  className="ck-pressable px-2.5 py-1 rounded-full text-[12px] font-semibold shrink-0 cursor-pointer"
                  style={{
                    background: "var(--ck-accent-container)",
                    color: "var(--ck-on-accent-container)",
                  }}
                >
                  + {t("common.create", lang)} “{searchText.trim()}”
                </button>
              </div>
            ) : (
              <div ref={searchListRef} className="ck-quiet-scroll max-h-[164px] overflow-y-auto p-1.5 flex flex-col gap-0.5">
                {searchResults.map((dir, idx) => {
                  const isHighlighted = idx === Math.min(searchSelectedIdx, searchResults.length - 1);
                  const isPinned = pinnedPathSet.has(normalizeWinPath(dir.path));
                  return (
                    <div
                      key={dir.path}
                      data-search-active={isHighlighted ? "true" : undefined}
                      className="flex items-center gap-2 px-2.5 py-1.5 rounded-[8px] transition-colors"
                      style={{
                        background: isHighlighted
                          ? "color-mix(in srgb, var(--ck-accent-container) 65%, transparent)"
                          : "transparent",
                      }}
                    >
                      <button
                        type="button"
                        onClick={() => void archiveToDirectory(dir.path)}
                        onMouseEnter={() => setSearchSelectedIdx(idx)}
                        className="flex-1 flex items-center gap-2 min-w-0 text-left cursor-pointer"
                      >
                        <Folder
                          size={14}
                          strokeWidth={1.75}
                          className="shrink-0"
                          style={{
                            color: isHighlighted
                              ? "var(--ck-accent)"
                              : "var(--ck-on-surface-variant)",
                          }}
                        />
                        <div className="min-w-0 flex-1">
                          <div
                            className="text-[13px] truncate"
                            style={{
                              color: "var(--ck-on-surface)",
                              fontWeight: isHighlighted ? 600 : 400,
                            }}
                          >
                            {dir.name}
                          </div>
                          <div
                            className="font-mono-ck text-[11px] truncate"
                            style={{ color: "var(--ck-on-surface-muted)" }}
                          >
                            {abbreviateHome(dir.path, env?.homeDir)}
                          </div>
                        </div>
                        {isHighlighted && (
                          <span
                            className="font-mono-ck text-[11px] px-2 py-0.5 rounded-full shrink-0"
                            style={{
                              background: "var(--ck-accent-container)",
                              color: "var(--ck-on-accent-container)",
                            }}
                          >
                            Enter
                          </span>
                        )}
                      </button>

                      <button
                        type="button"
                        onClick={() => void togglePinArchivePath(dir.path)}
                        title={
                          isPinned ? t("archive.unpin_folder", lang) : t("archive.pin_folder", lang)
                        }
                        className="w-6 h-6 rounded-[6px] flex items-center justify-center shrink-0 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                        style={{
                          color: isPinned ? "var(--ck-accent)" : "var(--ck-on-surface-muted)",
                        }}
                      >
                        <Pin size={12} />
                      </button>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {/* Integrated Miller Browser Container (Top Breadcrumb Strip + Inline New Folder + Sidebar + Dynamic Columns) */}
        <div
          className="flex-1 min-h-0 flex flex-col rounded-[14px] overflow-hidden"
          style={{
            background: "var(--ck-surface-container)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          {/* Integrated Top Navigation Strip: Clickable Breadcrumb Trail + New Folder [N] */}
          <div
            className="h-[40px] px-3 flex items-center justify-between gap-2 shrink-0"
            style={{
              background: "var(--ck-surface-miller-alt)",
              borderBottom: "1px solid var(--ck-outline-variant)",
            }}
          >
            <div className="ck-no-scrollbar flex items-center gap-1 overflow-x-auto min-w-0">
              {breadcrumbs.map((crumb, idx) => {
                const isLast = idx === breadcrumbs.length - 1;
                return (
                  <React.Fragment key={`${crumb.path}-${idx}`}>
                    {idx > 0 && (
                      <ChevronRight
                        size={12}
                        className="shrink-0 opacity-60"
                        style={{ color: "var(--ck-on-surface-muted)" }}
                      />
                    )}
                    <button
                      type="button"
                      onClick={() => {
                        if (crumb.colIndex === -1) {
                          setActiveColIdx(-1);
                          setColumns((prev) =>
                            prev.slice(0, 1).map((c) => ({ ...c, selectedIndex: -1 }))
                          );
                        } else {
                          setActiveColIdx(crumb.colIndex);
                          setColumns((prev) =>
                            prev.slice(0, crumb.colIndex + 2).map((c, i) =>
                              i === crumb.colIndex + 1 ? { ...c, selectedIndex: -1 } : c
                            )
                          );
                        }
                      }}
                      title={crumb.path}
                      className="inline-flex items-center gap-1.5 px-1.5 py-0.5 rounded-[6px] text-[12px] shrink-0 cursor-pointer hover:bg-[var(--ck-hover-fill)] transition-colors"
                      style={{
                        color: isLast
                          ? "var(--ck-on-accent-container)"
                          : "var(--ck-on-surface-variant)",
                        fontWeight: isLast ? 600 : 400,
                      }}
                    >
                      {idx === 0 && <FolderOpen size={12} strokeWidth={1.75} />}
                      <span>{crumb.label}</span>
                    </button>
                  </React.Fragment>
                );
              })}
            </div>

            <button
              type="button"
              onClick={() => setIsCreatingFolder((v) => !v)}
              className="ck-pressable inline-flex items-center gap-1.5 h-[26px] px-2.5 rounded-[7px] text-[12px] font-medium shrink-0 cursor-pointer"
              style={{
                background: isCreatingFolder
                  ? "var(--ck-accent-container)"
                  : "var(--ck-surface-container)",
                color: isCreatingFolder ? "var(--ck-on-accent-container)" : "var(--ck-on-surface)",
                border: isCreatingFolder
                  ? "1px solid var(--ck-accent-border)"
                  : "1px solid var(--ck-outline-variant)",
              }}
            >
              <FolderPlus size={12} strokeWidth={1.75} />
              <span>{t("common.new", lang)}</span>
              <span
                className="font-mono-ck text-[10px] font-semibold leading-none px-1 py-[2px] rounded-[4px]"
                style={{
                  background: "var(--ck-surface)",
                  color: "var(--ck-on-surface-variant)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                N
              </span>
            </button>
          </div>

          {/* Inline New Folder Bar (seamlessly docked beneath breadcrumb strip) */}
          {isCreatingFolder && (
            <div
              className="px-3 py-2 flex items-center gap-2 shrink-0"
              style={{
                background:
                  "color-mix(in srgb, var(--ck-accent-container) 70%, var(--ck-surface-container))",
                borderBottom: "1px solid var(--ck-accent-border)",
              }}
            >
              <FolderPlus
                size={14}
                className="shrink-0 ml-0.5"
                style={{ color: "var(--ck-accent)" }}
              />
              <input
                ref={newFolderInputRef}
                type="text"
                value={newFolderName}
                onChange={(e) => setNewFolderName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                  if (e.key === "Enter") {
                    e.preventDefault();
                    e.stopPropagation();
                    void handleCreateFolder();
                  } else if (e.key === "Escape") {
                    e.preventDefault();
                    e.stopPropagation();
                    setIsCreatingFolder(false);
                    setNewFolderName("");
                  }
                }}
                placeholder={t("archive.new_folder_placeholder", lang)}
                className="flex-1 text-[12px] h-[30px] px-2.5 rounded-[7px] outline-none"
                style={{
                  background: "var(--ck-surface-container)",
                  border: "1px solid var(--ck-accent)",
                  color: "var(--ck-on-surface)",
                }}
              />
              <button
                type="button"
                onClick={() => void handleCreateFolder()}
                className="ck-pressable h-[30px] px-3 rounded-[7px] text-[12px] font-semibold cursor-pointer"
                style={{ background: "var(--ck-accent)", color: "var(--ck-on-accent)" }}
              >
                {t("common.create", lang)}
              </button>
              <button
                type="button"
                onClick={() => {
                  setIsCreatingFolder(false);
                  setNewFolderName("");
                }}
                className="ck-pressable h-[30px] px-2.5 rounded-[7px] text-[12px] cursor-pointer"
                style={{
                  background: "var(--ck-surface-container)",
                  color: "var(--ck-on-surface-variant)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                {t("common.cancel", lang)}
              </button>
            </div>
          )}

          {/* Main Split: Left Grouped Quick Access Sidebar + Right Dynamic Miller Columns */}
          <div className="flex-1 min-h-0 flex overflow-hidden">
            {/* Left Grouped Quick Access Sidebar (Column -1) */}
            <aside
              ref={sidebarContainerRef}
              className="ck-quiet-scroll w-[216px] shrink-0 overflow-y-auto p-2 flex flex-col gap-0.5"
              style={{
                background: "var(--ck-surface)",
                borderRight: "1px solid var(--ck-outline-variant)",
              }}
            >
              {groupedSidebar.map((group, gIdx) => (
                <React.Fragment key={group.key}>
                  <div
                    className={`px-2.5 pb-1 text-[12px] font-semibold ${
                      gIdx === 0 ? "pt-1" : "pt-3.5"
                    }`}
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {t(group.titleKey, lang)}
                  </div>
                  {group.items.map((loc) => {
                    const flatIdx = flatSidebarLocations.findIndex((x) => x.id === loc.id);
                    const isSelected = flatIdx === selectedSidebarIdx;
                    const isSidebarFocused = activeColIdx === -1;
                    const Icon = locationIcon(loc);
                    const displayName = loc.titleKey ? t(loc.titleKey, lang) : loc.name;
                    return (
                      <button
                        key={loc.id}
                        type="button"
                        data-sidebar-active={isSelected ? "true" : undefined}
                        onClick={() => {
                          setSelectedSidebarIdx(flatIdx);
                          void loadRoot(loc.path, false);
                        }}
                        onDoubleClick={() => void archiveToDirectory(loc.path)}
                        title={loc.path}
                        className="group w-full text-left h-[32px] px-2.5 rounded-[8px] text-[13px] flex items-center justify-between gap-2 cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                        style={{
                          background: isSelected
                            ? isSidebarFocused
                              ? "var(--ck-accent)"
                              : "var(--ck-accent-container)"
                            : undefined,
                          color: isSelected
                            ? isSidebarFocused
                              ? "var(--ck-on-accent)"
                              : "var(--ck-on-accent-container)"
                            : "var(--ck-on-surface)",
                          fontWeight: isSelected ? 600 : 400,
                          boxShadow:
                            isSelected && isSidebarFocused
                              ? "inset 0 1px 0 rgba(255,255,255,0.16)"
                              : undefined,
                        }}
                      >
                        <span className="flex items-center gap-2 min-w-0">
                          <span
                            className="shrink-0 flex items-center"
                            style={{
                              color: isSelected
                                ? isSidebarFocused
                                  ? "var(--ck-on-accent)"
                                  : "var(--ck-on-accent-container)"
                                : "var(--ck-on-surface-variant)",
                            }}
                          >
                            <Icon size={14} />
                          </span>
                          <span className="truncate">{displayName}</span>
                        </span>
                        <ChevronRight
                          size={12}
                          className={`shrink-0 transition-opacity ${
                            isSelected
                              ? "opacity-75"
                              : "opacity-0 group-hover:opacity-50"
                          }`}
                        />
                      </button>
                    );
                  })}
                </React.Fragment>
              ))}
            </aside>

            {/* Right Infinite Horizontal Miller Columns (auto-balanced 2-pane split + serene target stage) */}
            <div
              ref={columnsScrollRef}
              className="ck-quiet-scroll flex-1 flex overflow-x-auto min-w-0"
            >
              {columns.map((col, colIdx) => {
                const isActiveCol = colIdx === activeColIdx;
                const isTwoPaneMode = columns.length <= 2;
                return (
                  <div
                    key={`${colIdx}-${col.parentPath}`}
                    className={`ck-quiet-scroll h-full overflow-y-auto p-2 flex flex-col gap-0.5 ${
                      isTwoPaneMode ? "flex-1 min-w-[240px]" : "w-[256px] shrink-0"
                    }`}
                    style={{
                      background:
                        colIdx % 2 === 0
                          ? "var(--ck-surface-container)"
                          : "var(--ck-surface-miller-alt)",
                      borderRight:
                        colIdx < columns.length - 1 || columns.length <= 1
                          ? "1px solid var(--ck-outline-variant)"
                          : undefined,
                    }}
                  >
                    {col.entries.length === 0 ? (
                      <div
                        className="pt-12 text-center text-[12px]"
                        style={{ color: "var(--ck-on-surface-muted)" }}
                      >
                        {t("archive.empty_folder", lang)}
                      </div>
                    ) : (
                      col.entries.map((entry, rowIdx) => {
                        const isSel = col.selectedIndex === rowIdx;
                        return (
                          <button
                            key={entry.path}
                            type="button"
                            data-miller-active={isSel && isActiveCol ? "true" : undefined}
                            onClick={() => {
                              setActiveColIdx(colIdx);
                              setColumns((prev) =>
                                prev.slice(0, colIdx + 1).map((c, i) =>
                                  i === colIdx ? { ...c, selectedIndex: rowIdx } : c
                                )
                              );
                              void peekOrEnter(colIdx, entry, false);
                            }}
                            onDoubleClick={() => void archiveToDirectory(entry.path)}
                            title={entry.path}
                            className="group w-full text-left h-[32px] px-2.5 rounded-[8px] text-[13px] flex items-center justify-between gap-2 cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                            style={{
                              background: isSel
                                ? isActiveCol
                                  ? "var(--ck-accent)"
                                  : "var(--ck-accent-container)"
                                : undefined,
                              color: isSel
                                ? isActiveCol
                                  ? "var(--ck-on-accent)"
                                  : "var(--ck-on-accent-container)"
                                : "var(--ck-on-surface)",
                              fontWeight: isSel ? 600 : 400,
                              boxShadow:
                                isSel && isActiveCol
                                  ? "inset 0 1px 0 rgba(255,255,255,0.16)"
                                  : undefined,
                            }}
                          >
                            <span className="flex items-center gap-2 min-w-0">
                              <Folder
                                size={14}
                                strokeWidth={1.75}
                                className="shrink-0"
                                style={{
                                  color: isSel
                                    ? isActiveCol
                                      ? "var(--ck-on-accent)"
                                      : "var(--ck-on-accent-container)"
                                    : "var(--ck-on-surface-variant)",
                                }}
                              />
                              <span className="truncate">{entry.name}</span>
                            </span>
                            <ChevronRight
                              size={12}
                              className={`shrink-0 transition-opacity ${
                                isSel
                                  ? "opacity-75"
                                  : entry.hasChildren
                                    ? "opacity-30 group-hover:opacity-65"
                                    : "opacity-0 group-hover:opacity-35"
                              }`}
                            />
                          </button>
                        );
                      })
                    )}
                  </div>
                );
              })}

              {/* Serene Target Stage when only 1 Miller column is open — eliminates harsh dead-white void */}
              {columns.length <= 1 && (
                <div
                  className="flex-1 min-w-[240px] h-full flex flex-col items-center justify-center text-center px-6 gap-2.5 select-none"
                  style={{ background: "var(--ck-surface-miller-alt)" }}
                >
                  <div
                    className="w-11 h-11 rounded-[12px] flex items-center justify-center"
                    style={{
                      background: "var(--ck-surface)",
                      border: "1px solid var(--ck-outline-variant)",
                      color: "var(--ck-on-surface-muted)",
                    }}
                  >
                    <FolderOpen size={20} strokeWidth={1.6} />
                  </div>
                  {targetStageTitle && (
                    <div
                      className="text-[14px] font-semibold max-w-[220px] truncate"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {targetStageTitle}
                    </div>
                  )}
                  <div
                    className="text-[12px] leading-relaxed max-w-[230px]"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {t("archive.target_stage_hint", lang)}
                  </div>
                </div>
              )}
            </div>
          </div>
        </div>

        {/* Row 5: Bottom Footer (Target Path + Weightless Pin Toggle + [Esc] Close + Physical [Enter] Confirm) */}
        <div
          className="pt-2.5 flex items-center justify-between gap-3 shrink-0"
          style={{
            borderTop: "1px solid color-mix(in srgb, var(--ck-outline-variant) 75%, transparent)",
          }}
        >
          <div className="flex items-center gap-2 min-w-0 flex-1">
            <span
              className="text-[12px] font-medium shrink-0"
              style={{ color: "var(--ck-on-surface-muted)" }}
            >
              {t("action.archive", lang)} →
            </span>
            <span
              className="font-mono-ck text-[12px] font-medium px-2 py-0.5 rounded-[6px] truncate"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-accent-container)",
              }}
              title={effectiveTargetDirectory ?? undefined}
            >
              {effectiveTargetDirectory
                ? headTruncatedPath(abbreviateHome(effectiveTargetDirectory, env?.homeDir))
                : "—"}
            </span>

            {millerTargetDirectory && (
              <button
                type="button"
                onClick={() => void togglePinArchivePath(millerTargetDirectory)}
                className="ck-pressable inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[12px] font-medium shrink-0 cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                style={{
                  background: isTargetPinned ? "var(--ck-accent-container)" : "transparent",
                  color: isTargetPinned
                    ? "var(--ck-on-accent-container)"
                    : "var(--ck-on-surface-variant)",
                  border: isTargetPinned
                    ? "1px solid var(--ck-accent-border)"
                    : "1px solid transparent",
                }}
              >
                {isTargetPinned ? <PinOff size={12} /> : <Pin size={12} />}
                <span>
                  {isTargetPinned
                    ? t("archive.unpin_folder", lang)
                    : t("archive.pin_folder", lang)}
                </span>
              </button>
            )}
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={() => setOpen(false)}
              className="ck-pressable inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-[8px] text-[12px] cursor-pointer hover:bg-[var(--ck-hover-fill)]"
              style={{ color: "var(--ck-on-surface-variant)" }}
            >
              <PhysicalKeycap label="Esc" variant="surface" size="xs" />
              <span>{t("common.close", lang)}</span>
            </button>

            <button
              type="button"
              disabled={!effectiveTargetDirectory}
              onClick={() => {
                if (effectiveTargetDirectory) void archiveToDirectory(effectiveTargetDirectory);
              }}
              className="ck-accent-cta inline-flex items-center gap-2 h-[32px] px-4 rounded-[10px] text-[12px] font-semibold cursor-pointer disabled:opacity-40"
            >
              <span className="tabular-nums">
                {isMultiSelect
                  ? tf("action.archive_batch", [activeTargets.length], lang)
                  : t("action.archive", lang)}
              </span>
              <span
                className="font-mono-ck text-[11px] font-semibold leading-none px-1.5 py-[3px] rounded-[5px]"
                style={{
                  background: "rgba(255, 255, 255, 0.22)",
                  color: "var(--ck-on-accent)",
                }}
              >
                Enter
              </span>
            </button>
          </div>
        </div>

        {/* Right-Click Context Menu on 1–9 Quick Slots (Portaled to escape glass backdrop-filter & overflow-hidden) */}
        {slotMenu &&
          createPortal(
            <div
              className="fixed z-[95] min-w-[180px] rounded-[10px] p-1 flex flex-col gap-0.5"
              style={{
                left: Math.max(8, Math.min(slotMenu.x, window.innerWidth - 200)),
                top: Math.max(8, Math.min(slotMenu.y, window.innerHeight - 100)),
                background: "var(--ck-surface-container)",
                border: "1px solid var(--ck-outline)",
                boxShadow: "0 12px 32px rgba(0,0,0,0.2)",
              }}
              onMouseDown={(e) => e.stopPropagation()}
            >
              <button
                type="button"
                onClick={() => {
                  void togglePinArchivePath(slotMenu.path);
                  setSlotMenu(null);
                }}
                className="w-full text-left px-2.5 py-1.5 rounded-[7px] text-[12px] flex items-center gap-2 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                style={{ color: "var(--ck-on-surface)" }}
              >
                <Pin size={12.5} />
                <span>
                  {pinnedPathSet.has(normalizeWinPath(slotMenu.path))
                    ? t("archive.unpin_folder", lang)
                    : t("archive.pin_folder", lang)}
                </span>
              </button>
              <button
                type="button"
                onClick={() => {
                  void revealActiveInExplorer(slotMenu.path);
                  setSlotMenu(null);
                }}
                className="w-full text-left px-2.5 py-1.5 rounded-[7px] text-[12px] flex items-center gap-2 cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                style={{ color: "var(--ck-on-surface)" }}
              >
                <ExternalLink size={12.5} />
                <span>{t("action.reveal_finder", lang)}</span>
              </button>
            </div>,
            document.body
          )}
      </div>
    </div>
  );
};
