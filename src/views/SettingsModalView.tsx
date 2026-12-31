import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  Check,
  CheckCircle2,
  Circle,
  Code2,
  ExternalLink,
  FileText,
  Film,
  Folder,
  FolderOpen,
  FolderPlus,
  Image as ImageIcon,
  Keyboard,
  Music,
  Package,
  Palette,
  PenTool,
  RotateCcw,
  ScanSearch,
  Settings,
  Shield,
  SlidersHorizontal,
  Sparkles,
  X,
} from "lucide-react";
import {
  ALL_SCAN_FILE_TYPES,
  CANONICAL_PERSONA_PRESETS,
  DEFAULT_ENABLED_TYPES,
  FILE_TYPE_EXTENSIONS_SUMMARY,
  type AppAppearanceMode,
  type PersonaPreset,
  type RebindableAction,
  type ScanFileType,
} from "../types/peeksort";
import { isTauriRuntime, tauriApi } from "../services/tauriBridge";
import { buildSliceTabs, useWorkbenchStore } from "../store/workbenchStore";
import {
  DEFAULT_KEY_MAP,
  getActionKey,
  getDisplayKey,
  isBindableKey,
  keyboardLayoutDisplayName,
  miniKeyboardRowsForLayout,
  REBINDABLE_ACTIONS,
  resolveLogicalKey,
} from "../keyboard/router";
import { LANGUAGE_OPTIONS, t, tf } from "../i18n";
import { PhysicalKeycap } from "../components/DesignPrimitives";

const ACTION_LABEL_KEYS: Record<RebindableAction, string> = {
  trashCurrent: "action.trash",
  openArchivePicker: "action.archive",
  undoAtomic: "action.undo",
  focusFilter: "action.search",
  nextFile: "action.next_file",
  previousFile: "action.prev_file",
  cycleStageTabPrevious: "action.stage_prev",
  cycleStageTabNext: "action.stage_next",
};

const ACTION_SHORT_KEYS: Record<RebindableAction, string> = {
  trashCurrent: "keyshort.trash",
  openArchivePicker: "keyshort.archive",
  undoAtomic: "keyshort.undo",
  focusFilter: "keyshort.search",
  nextFile: "keyshort.next_file",
  previousFile: "keyshort.prev_file",
  cycleStageTabPrevious: "keyshort.stage_prev",
  cycleStageTabNext: "keyshort.stage_next",
};

function fileTypeIcon(ft: ScanFileType): React.ComponentType<{ size?: number }> {
  switch (ft) {
    case "images":
      return ImageIcon;
    case "videos":
      return Film;
    case "audio":
      return Music;
    case "documents":
      return FileText;
    case "archives":
      return Archive;
    case "installers":
      return Package;
    case "design":
      return PenTool;
    case "plainText":
      return Code2;
    case "other":
    default:
      return Folder;
  }
}

function abbreviatePath(rawPath: string | undefined, homeDir: string | undefined): string {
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

/**
 * 1:1 port of macOS SettingsModalView.swift:
 * - Opaque Calm Surface 960×640 shell with grouped 224px left rail + 2-step Reset Defaults
 * - 5 tabs with 100% t()/tf() localization (zero hardcoded English)
 * - 4-row layout-aware mini keyboard (including 0–9 active slices), restrained Graphite & Cobalt colors,
 *   always-selected action + IME-immune rebinding + 12-item Fixed Shortcuts Reference Card
 */
export const SettingsModalView: React.FC = () => {
  const isOpen = useWorkbenchStore((s) => s.isSettingsOpen);
  const setRebindingKey = useWorkbenchStore((s) => s.setRebindingKey);
  const triggerScan = useWorkbenchStore((s) => s.triggerScan);
  const pendingRescanRef = useRef(false);
  const wasOpenRef = useRef(false);

  // Flush deferred file-type rescan when Settings closes (1:1 macOS flushPendingFileTypeRescan)
  useEffect(() => {
    if (wasOpenRef.current && !isOpen) {
      setRebindingKey(false);
      if (pendingRescanRef.current) {
        pendingRescanRef.current = false;
        void triggerScan();
      }
    }
    wasOpenRef.current = isOpen;
  }, [isOpen, setRebindingKey, triggerScan]);

  if (!isOpen) return null;
  return <SettingsModalContent pendingRescanRef={pendingRescanRef} />;
};

const SettingsModalContent: React.FC<{
  pendingRescanRef: React.MutableRefObject<boolean>;
}> = ({ pendingRescanRef }) => {
  const isOpen = true;
  const activeTab = useWorkbenchStore((s) => s.settingsTab);
  const settings = useWorkbenchStore((s) => s.settings);
  const items = useWorkbenchStore((s) => s.items);
  const env = useWorkbenchStore((s) => s.environment);
  const history = useWorkbenchStore((s) => s.history);
  const activeRebindAction = useWorkbenchStore((s) => s.activeRebindAction);
  const isRebindingKey = useWorkbenchStore((s) => s.isRebindingKey);

  const setOpen = useWorkbenchStore((s) => s.setSettingsOpen);
  const updateSettings = useWorkbenchStore((s) => s.updateSettings);
  const resetAllSettingsToDefault = useWorkbenchStore((s) => s.resetAllSettingsToDefault);
  const rebindShortcut = useWorkbenchStore((s) => s.rebindShortcut);
  const resetShortcuts = useWorkbenchStore((s) => s.resetShortcuts);
  const setRebindingKey = useWorkbenchStore((s) => s.setRebindingKey);
  const setActiveRebindAction = useWorkbenchStore((s) => s.setActiveRebindAction);
  const pickCustomFolders = useWorkbenchStore((s) => s.pickCustomFolders);
  const removeCustomScanRoot = useWorkbenchStore((s) => s.removeCustomScanRoot);
  const pickExcludeFolders = useWorkbenchStore((s) => s.pickExcludeFolders);
  const revealActiveInExplorer = useWorkbenchStore((s) => s.revealActiveInExplorer);
  const revertTransaction = useWorkbenchStore((s) => s.revertTransaction);
  const openOnboardingOverlay = useWorkbenchStore((s) => s.openOnboardingOverlay);
  const showToast = useWorkbenchStore((s) => s.showToast);

  const [newExclusion, setNewExclusion] = useState("");
  const [newCustomExt, setNewCustomExt] = useState("");
  const [isConfirmingReset, setIsConfirmingReset] = useState(false);
  const [personaPresets, setPersonaPresets] = useState<PersonaPreset[]>(CANONICAL_PERSONA_PRESETS);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    void tauriApi
      .getPersonaPresets()
      .then((presets) => {
        if (active && Array.isArray(presets) && presets.length > 0) {
          setPersonaPresets(presets);
        }
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  const resetTimerRef = useRef<number | null>(null);

  const lang = settings.languageCode;

  useEffect(() => {
    return () => {
      if (resetTimerRef.current) window.clearTimeout(resetTimerRef.current);
    };
  }, []);

  // Clear capture state if switching away from shortcuts tab
  useEffect(() => {
    if (activeTab !== "shortcuts") {
      if (isRebindingKey) setRebindingKey(false);
    }
  }, [activeTab, isRebindingKey, setRebindingKey]);

  // IME-immune direct physical key rebinding while on Shortcuts tab
  useEffect(() => {
    if (!isOpen || activeTab !== "shortcuts" || !isRebindingKey) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      const target = e.target as HTMLElement | null;
      if (
        target?.tagName === "INPUT" ||
        target?.tagName === "TEXTAREA" ||
        target?.isContentEditable
      ) {
        return;
      }

      if (e.key === "Escape") {
        if (isRebindingKey) {
          e.preventDefault();
          e.stopPropagation();
          setRebindingKey(false);
        }
        return;
      }

      if (!isRebindingKey) return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;

      const resolved = resolveLogicalKey(e);
      const rawChar = e.key && e.key.length === 1 ? e.key : "";
      const isBindableSymbol =
        rawChar === "[" || rawChar === "]" || rawChar === "/" ||
        (!e.shiftKey && (resolved === "[" || resolved === "]" || resolved === "/"));
      const isPlainLetter = !e.shiftKey && resolved.length === 1 && resolved >= "a" && resolved <= "z";
      const candidate =
        rawChar === "[" || rawChar === "]" || rawChar === "/" ? rawChar : resolved;

      if ((isPlainLetter || isBindableSymbol) && isBindableKey(candidate)) {
        e.preventDefault();
        e.stopPropagation();
        void rebindShortcut(activeRebindAction, candidate);
        setRebindingKey(false);
      }
    };

    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => window.removeEventListener("keydown", onKeyDown, { capture: true });
  }, [isOpen, activeTab, activeRebindAction, isRebindingKey, rebindShortcut, setRebindingKey]);

  const sliceTabs = useMemo(() => buildSliceTabs(items, settings), [items, settings]);
  const maxSliceKey = useMemo(
    () => Math.min(9, Math.max(0, sliceTabs.length - 1)),
    [sliceTabs]
  );

  const isCustomizedKeys = useMemo(
    () =>
      REBINDABLE_ACTIONS.some(
        (act) => getActionKey(settings.keyBindings, act) !== DEFAULT_KEY_MAP[act]
      ),
    [settings.keyBindings]
  );

  const miniKeyboardRows = useMemo(
    () => miniKeyboardRowsForLayout(env?.keyboardLayout),
    [env?.keyboardLayout]
  );

  const workflowTabs: Array<{
    id: typeof activeTab;
    titleKey: string;
    icon: React.ComponentType<{ size?: number }>;
  }> = [
    { id: "shortcuts", titleKey: "settings.tab.keys", icon: Keyboard },
    { id: "scan", titleKey: "settings.tab.scan", icon: ScanSearch },
    { id: "types", titleKey: "settings.tab.fileTypes", icon: SlidersHorizontal },
    { id: "safety", titleKey: "settings.tab.safety", icon: Shield },
  ];

  const preferenceTabs: Array<{
    id: typeof activeTab;
    titleKey: string;
    icon: React.ComponentType<{ size?: number }>;
  }> = [
    { id: "appearance", titleKey: "settings.tab.general", icon: Palette },
  ];

  const allTabs = [...workflowTabs, ...preferenceTabs];
  const currentTabMeta = allTabs.find((x) => x.id === activeTab) ?? workflowTabs[0];

  const handleResetAllTap = () => {
    if (isConfirmingReset) {
      if (resetTimerRef.current) window.clearTimeout(resetTimerRef.current);
      setIsConfirmingReset(false);
      pendingRescanRef.current = false;
      void resetAllSettingsToDefault();
    } else {
      setIsConfirmingReset(true);
      if (resetTimerRef.current) window.clearTimeout(resetTimerRef.current);
      resetTimerRef.current = window.setTimeout(() => {
        setIsConfirmingReset(false);
      }, 3000);
    }
  };

  const toggleScanType = (ft: ScanFileType) => {
    const cur = settings.enabledScanTypes;
    if (cur.includes(ft) && cur.length <= 1) {
      showToast(t("settings.min_one_type_toast", lang), "warning");
      return;
    }
    const next = cur.includes(ft) ? cur.filter((x) => x !== ft) : [...cur, ft];
    pendingRescanRef.current = true;
    void updateSettings({ enabledScanTypes: next }, false);
  };

  const applyRecommendedTypes = () => {
    pendingRescanRef.current = true;
    void updateSettings({ enabledScanTypes: [...DEFAULT_ENABLED_TYPES] }, false);
  };

  const selectAllTypes = () => {
    pendingRescanRef.current = true;
    void updateSettings({ enabledScanTypes: [...ALL_SCAN_FILE_TYPES] }, false);
  };

  const applyPersonaPreset = (preset: PersonaPreset) => {
    pendingRescanRef.current = true;
    void updateSettings({ enabledScanTypes: [...preset.enabledScanTypes] }, false);
  };

  const isPersonaPresetActive = (preset: PersonaPreset): boolean =>
    settings.enabledScanTypes.length === preset.enabledScanTypes.length &&
    preset.enabledScanTypes.every((ft) => settings.enabledScanTypes.includes(ft));

  const localizePresetTitle = (preset: PersonaPreset): string => {
    const key = `settings.preset.${preset.id}.title`;
    const translated = t(key, lang);
    if (translated !== key) return translated;
    return lang === "zh-Hans" || lang === "zh-Hant" ? preset.titleZh : preset.titleEn;
  };

  const localizePresetDesc = (preset: PersonaPreset): string => {
    const key = `settings.preset.${preset.id}.desc`;
    const translated = t(key, lang);
    if (translated !== key) return translated;
    return lang === "zh-Hans" || lang === "zh-Hant" ? preset.descriptionZh : preset.descriptionEn;
  };

  const commitCustomExtensions = () => {
    const tokens = newCustomExt
      .split(/[\s,;]+/)
      .map((s) => s.replace(/^\.+/, "").trim().toLowerCase())
      .filter((s) => s.length > 0 && /^[a-z0-9_-]+$/i.test(s));
    if (tokens.length === 0) return;
    const next = Array.from(new Set([...settings.customScanExtensions, ...tokens]));
    setNewCustomExt("");
    pendingRescanRef.current = true;
    void updateSettings({ customScanExtensions: next }, false);
  };

  const commitExclusion = () => {
    const v = newExclusion.trim();
    if (!v) return;
    setNewExclusion("");
    if (settings.excludedPatterns.includes(v)) {
      showToast(tf("toast.excluded_exists", [v], lang), "neutral");
      return;
    }
    void updateSettings({ excludedPatterns: [...settings.excludedPatterns, v] }, true);
    showToast(tf("toast.excluded_added", [v], lang), "success");
  };

  const togglePresetHotspot = (id: string) => {
    if (settings.scanMode === "allPresets") {
      // Switch from allPresets to preset with all other presets enabled
      const allIds = (env?.presets ?? []).map((p) => p.id).filter((pid) => pid !== id);
      if (allIds.length === 0) return;
      void updateSettings({ scanMode: "preset", enabledHotSpotIds: allIds }, true);
      return;
    }
    const cur = settings.enabledHotSpotIds;
    const next = cur.includes(id)
      ? cur.length > 1
        ? cur.filter((x) => x !== id)
        : cur
      : [...cur, id];
    void updateSettings({ scanMode: "preset", enabledHotSpotIds: next }, true);
  };

  const archiveKeyDisplay = getDisplayKey(settings.keyBindings, "openArchivePicker");
  const sliceShortcutRange = maxSliceKey > 0 ? `0–${maxSliceKey}` : "0";
  const fixedShortcutRows: Array<{ id: string; key: string; label: string }> = [
    { id: "slices", key: sliceShortcutRange, label: t("help.switch_slice", lang) },
    {
      id: "repeat_archive",
      key: `Shift+${archiveKeyDisplay}`,
      label: tf("help.repeat_archive", [archiveKeyDisplay], lang),
    },
    {
      id: "nav",
      key: "↑ / ↓",
      label: `${t("action.prev_file", lang)} / ${t("action.next_file", lang)}`,
    },
    {
      id: "step",
      key: "← / →",
      label: `${t("action.stage_prev", lang)} / ${t("action.stage_next", lang)}`,
    },
    { id: "space", key: "Space", label: t("help.play_zoom_keep", lang) },
    {
      id: "del_undo",
      key: "Del / Ctrl+Z",
      label: `${t("action.trash", lang)} / ${t("action.undo", lang)}`,
    },
    { id: "rename", key: "Ctrl+E / F2", label: t("action.rename", lang) },
    { id: "rescan", key: "Ctrl+R", label: t("menu.rescan", lang) },
    { id: "list", key: "\\ / Ctrl+\\", label: t("help.toggle_queue", lang) },
    { id: "zoom", key: "Ctrl± / Ctrl+0", label: t("help.zoom_stage", lang) },
    {
      id: "copy_all",
      key: "Ctrl+C / Ctrl+A",
      label: `${t("action.copy_files", lang)} / ${t("common.select_all", lang)}`,
    },
    { id: "cloud", key: "Ctrl+Shift+E", label: t("action.evict_cloud", lang) },
  ];

  const isRecommendedTypes =
    settings.enabledScanTypes.length === DEFAULT_ENABLED_TYPES.length &&
    DEFAULT_ENABLED_TYPES.every((ft) => settings.enabledScanTypes.includes(ft));
  const isAllTypesSelected = settings.enabledScanTypes.length === ALL_SCAN_FILE_TYPES.length;
  const customSliceTab = sliceTabs.find((tb) => tb.isCustom);

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-6"
      style={{ background: "rgba(0,0,0,0.42)" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) setOpen(false);
      }}
    >
      <div
        className="w-[960px] max-w-[calc(100vw-48px)] h-[640px] max-h-[calc(100vh-48px)] rounded-[20px] flex overflow-hidden"
        style={{
          background: "var(--ck-surface-container)",
          border: "1px solid var(--ck-outline)",
          boxShadow: "0 24px 64px rgba(0,0,0,0.24)",
        }}
      >
        {/* Left Navigation Rail (224px Opaque Calm Surface) */}
        <aside
          className="w-[224px] shrink-0 flex flex-col justify-between"
          style={{
            background: "var(--ck-surface)",
            borderRight: "1px solid var(--ck-outline-variant)",
          }}
        >
          <div className="flex flex-col">
            <div className="px-4 pt-5 pb-4 flex items-center gap-2">
              <Settings size={15} style={{ color: "var(--ck-accent)" }} />
              <span
                className="text-[14px] font-semibold tracking-tight"
                style={{ color: "var(--ck-on-surface)" }}
              >
                {t("settings.title", lang)}
              </span>
            </div>

            <div className="px-2.5 flex flex-col gap-0.5">
              <div
                className="px-2.5 pb-1 text-[11px] font-medium"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                {t("settings.section.workflow", lang)}
              </div>
              {workflowTabs.map((tab) => {
                const Icon = tab.icon;
                const active = activeTab === tab.id;
                return (
                  <button
                    key={tab.id}
                    type="button"
                    onClick={() => setOpen(true, tab.id)}
                    className="w-full text-left px-2.5 py-2 rounded-[9px] text-[13px] flex items-center gap-2.5 cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                    style={{
                      background: active ? "var(--ck-accent-container)" : undefined,
                      color: active ? "var(--ck-on-accent-container)" : "var(--ck-on-surface-variant)",
                      fontWeight: active ? 600 : 400,
                    }}
                  >
                    <Icon size={14} />
                    <span className="truncate">{t(tab.titleKey, lang)}</span>
                  </button>
                );
              })}

              <div
                className="px-2.5 pt-3.5 pb-1 text-[11px] font-medium"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                {t("settings.section.preferences", lang)}
              </div>
              {preferenceTabs.map((tab) => {
                const Icon = tab.icon;
                const active = activeTab === tab.id;
                return (
                  <button
                    key={tab.id}
                    type="button"
                    onClick={() => setOpen(true, tab.id)}
                    className="w-full text-left px-2.5 py-2 rounded-[9px] text-[13px] flex items-center gap-2.5 cursor-pointer transition-colors hover:bg-[var(--ck-hover-fill)]"
                    style={{
                      background: active ? "var(--ck-accent-container)" : undefined,
                      color: active ? "var(--ck-on-accent-container)" : "var(--ck-on-surface-variant)",
                      fontWeight: active ? 600 : 400,
                    }}
                  >
                    <Icon size={14} />
                    <span className="truncate">{t(tab.titleKey, lang)}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {/* Left Rail Footer: Two-Step Reset Defaults */}
          <div className="px-3.5 pb-3.5 flex flex-col gap-2.5">
            <div className="h-[1px]" style={{ background: "var(--ck-outline-variant)" }} />
            <button
              type="button"
              onClick={handleResetAllTap}
              className="w-full px-2.5 py-1.5 rounded-[8px] text-[12px] flex items-center gap-1.5 cursor-pointer transition-colors"
              style={{
                background: isConfirmingReset
                  ? "var(--ck-warning-container)"
                  : "var(--ck-surface-container)",
                color: isConfirmingReset
                  ? "var(--ck-on-warning-container)"
                  : "var(--ck-on-surface-variant)",
                border: isConfirmingReset
                  ? "1px solid color-mix(in srgb, var(--ck-warning) 60%, transparent)"
                  : "1px solid var(--ck-outline-variant)",
                fontWeight: isConfirmingReset ? 600 : 500,
              }}
            >
              <RotateCcw size={11.5} className="shrink-0" />
              <span className="truncate">
                {isConfirmingReset ? t("settings.reset_confirm", lang) : t("settings.reset", lang)}
              </span>
            </button>
          </div>
        </aside>

        {/* Right Main Content Canvas */}
        <div className="flex-1 flex flex-col min-w-0">
          {/* Header with Title + Close */}
          <div className="px-7 pt-5 pb-3.5 flex items-center justify-between gap-3 shrink-0">
            <h2
              className="text-[17px] font-semibold tracking-tight leading-tight min-w-0 truncate"
              style={{ color: "var(--ck-on-surface)" }}
            >
              {t(currentTabMeta.titleKey, lang)}
            </h2>
            <button
              type="button"
              onClick={() => setOpen(false)}
              title={`${t("common.close", lang)} (Esc)`}
              className="w-7 h-7 rounded-full flex items-center justify-center shrink-0 cursor-pointer transition-colors hover:bg-[var(--ck-surface-container-high)]"
              style={{ background: "var(--ck-surface)", color: "var(--ck-on-surface-variant)" }}
            >
              <X size={13.5} />
            </button>
          </div>

          {/* Scrollable Body */}
          <div className="flex-1 overflow-y-auto px-7 pt-1 pb-5">
            {/* ==================== TAB 1: SHORTCUTS ==================== */}
            {activeTab === "shortcuts" && (
              <div className="flex flex-col gap-3.5">
                {/* Layout Pill + Reset Keys */}
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <div
                      className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px] font-medium"
                      style={{
                        background: "var(--ck-surface)",
                        color: "var(--ck-on-surface-variant)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      <Keyboard size={11.5} />
                      <span>
                        {tf(
                          "settings.keyboard_layout",
                          [keyboardLayoutDisplayName(env?.keyboardLayout)],
                          lang
                        )}
                      </span>
                    </div>

                    {isRebindingKey && (
                      <span
                        className="inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11px] font-semibold"
                        style={{
                          background: "var(--ck-accent-container)",
                          color: "var(--ck-on-accent-container)",
                          border: "1px solid var(--ck-accent-border)",
                        }}
                      >
                        <span>{t("help.press_any_key", lang)}</span>
                      </span>
                    )}
                  </div>

                  <button
                    type="button"
                    disabled={!isCustomizedKeys}
                    onClick={() => void resetShortcuts()}
                    className="ck-pressable inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px] font-medium cursor-pointer disabled:opacity-50 disabled:cursor-default"
                    style={{
                      background: isCustomizedKeys
                        ? "var(--ck-accent-container)"
                        : "var(--ck-surface)",
                      color: isCustomizedKeys
                        ? "var(--ck-accent)"
                        : "var(--ck-on-surface-muted)",
                      border: isCustomizedKeys
                        ? "1px solid var(--ck-accent-border)"
                        : "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    <RotateCcw size={10.5} />
                    <span>{t("settings.keys_reset", lang)}</span>
                  </button>
                </div>

                {/* 4×2 Compact Action Selector Grid ABOVE Mini Keyboard (1:1 macOS) */}
                <div className="grid grid-cols-4 gap-2">
                  {REBINDABLE_ACTIONS.map((action) => {
                    const active = activeRebindAction === action;
                    const capturing = active && isRebindingKey;
                    const keyLabel = getDisplayKey(settings.keyBindings, action);
                    const keycapVariant =
                      action === "trashCurrent"
                        ? "danger"
                        : action === "openArchivePicker"
                          ? "accent"
                          : "surface";

                    return (
                      <button
                        key={action}
                        type="button"
                        onClick={() => {
                          if (active && isRebindingKey) {
                            setRebindingKey(false);
                          } else {
                            setActiveRebindAction(action);
                            setRebindingKey(true);
                          }
                        }}
                        className="flex items-center gap-2 px-2 py-1.5 rounded-[9px] text-left cursor-pointer transition-colors"
                        style={{
                          background: active ? "var(--ck-accent-container)" : "var(--ck-surface)",
                          border: active
                            ? "1.5px solid var(--ck-accent)"
                            : "1px solid var(--ck-outline-variant)",
                        }}
                      >
                        <PhysicalKeycap
                          label={capturing ? "…" : keyLabel}
                          variant={capturing ? "accent" : keycapVariant}
                          size="sm"
                        />
                        <span
                          className="text-[12px] truncate flex-1"
                          style={{
                            color: active
                              ? "var(--ck-on-accent-container)"
                              : "var(--ck-on-surface)",
                            fontWeight: active ? 600 : 500,
                          }}
                        >
                          {t(ACTION_LABEL_KEYS[action], lang)}
                        </span>
                      </button>
                    );
                  })}
                </div>

                {/* 4-Row Visual Mini Keyboard (Row 1 = 0..9 active slices, Rows 2..4 = layout letters + [ ] /) */}
                <div
                  className="rounded-[12px] p-3.5 flex flex-col gap-1.5"
                  style={{
                    background: "var(--ck-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {miniKeyboardRows.map((row, rIdx) => (
                    <div key={rIdx} className="flex items-center gap-1.5 w-full">
                      {row.map((k) => {
                        const lower = k.toLowerCase();
                        const digit = /^\d$/.test(k) ? Number(k) : null;
                        const isActiveSliceDigit = digit !== null && digit <= maxSliceKey;
                        const bindable = isBindableKey(lower);
                        const boundAction = bindable
                          ? REBINDABLE_ACTIONS.find(
                              (a) => getActionKey(settings.keyBindings, a) === lower
                            )
                          : undefined;
                        const isSelectedActionKey =
                          boundAction !== undefined && boundAction === activeRebindAction;

                        // Restrained Graphite & Cobalt styling (1:1 macOS miniKeyStyle)
                        let bg = "color-mix(in srgb, var(--ck-surface-container) 78%, transparent)";
                        let fg = "var(--ck-on-surface-muted)";
                        let border = "var(--ck-outline-variant)";

                        if (boundAction === "trashCurrent") {
                          bg = "var(--ck-danger)";
                          fg = "var(--ck-on-danger)";
                          border = "var(--ck-danger)";
                        } else if (boundAction === "openArchivePicker") {
                          bg = "var(--ck-accent)";
                          fg = "var(--ck-on-accent)";
                          border = "var(--ck-accent)";
                        } else if (boundAction) {
                          bg = "var(--ck-surface-container)";
                          fg = "var(--ck-on-surface)";
                          border = "var(--ck-outline)";
                        } else if (isActiveSliceDigit) {
                          bg = "var(--ck-accent-container)";
                          fg = "var(--ck-on-accent-container)";
                          border = "var(--ck-accent-border)";
                        }

                        return (
                          <button
                            key={k}
                            type="button"
                            disabled={!bindable}
                            onClick={() => {
                              if (!bindable) return;
                              void rebindShortcut(activeRebindAction, lower);
                              setRebindingKey(false);
                            }}
                            className={`flex-1 h-[44px] rounded-[8px] flex flex-col items-center justify-center gap-0.5 transition-all ${
                              bindable
                                ? "ck-pressable cursor-pointer hover:ring-1 hover:ring-[var(--ck-accent)]"
                                : "cursor-default"
                            }`}
                            style={{
                              background: bg,
                              color: fg,
                              border: `1px solid ${border}`,
                              boxShadow: isSelectedActionKey
                                ? "0 1.5px 0 rgba(0,0,0,0.08), 0 0 0 2px var(--ck-surface), 0 0 0 4px var(--ck-accent)"
                                : "0 1.5px 0 rgba(0,0,0,0.08)",
                            }}
                          >
                            <span className="font-mono-ck text-[12px] font-semibold leading-none">
                              {k}
                            </span>
                            {boundAction && (
                              <span className="text-[9px] font-medium opacity-90 truncate max-w-full px-0.5 leading-none">
                                {t(ACTION_SHORT_KEYS[boundAction], lang)}
                              </span>
                            )}
                          </button>
                        );
                      })}
                    </div>
                  ))}
                </div>

                {/* 12-Item Fixed Navigation & System Shortcuts Reference Card */}
                <div className="flex flex-col gap-2">
                  <div
                    className="text-[11px] font-semibold"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {t("settings.keys_fixed_section", lang)}
                  </div>
                  <div
                    className="rounded-[12px] p-3 grid grid-cols-2 gap-x-3.5 gap-y-2"
                    style={{
                      background: "var(--ck-surface)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    {fixedShortcutRows.map((row) => (
                      <div key={row.id} className="flex items-center gap-2 min-w-0">
                        <span
                          className="font-mono-ck text-[11px] font-semibold px-1.5 py-0.5 rounded-[5px] min-w-[78px] text-center shrink-0"
                          style={{
                            background: "var(--ck-surface-container)",
                            color: "var(--ck-on-surface)",
                            border: "1px solid var(--ck-outline-variant)",
                          }}
                        >
                          {row.key}
                        </span>
                        <span
                          className="text-[12px] truncate"
                          style={{ color: "var(--ck-on-surface-variant)" }}
                        >
                          {row.label}
                        </span>
                      </div>
                    ))}
                  </div>
                </div>
              </div>
            )}

            {/* ==================== TAB 2: SCAN & EXCLUSIONS ==================== */}
            {activeTab === "scan" && (
              <div className="flex flex-col gap-4">
                {/* Scan Mode Segmented Pill */}
                <div className="flex items-center justify-between gap-3">
                  <div
                    className="text-[13px] font-semibold"
                    style={{ color: "var(--ck-on-surface)" }}
                  >
                    {t("settings.scan_mode", lang)}
                  </div>
                  <div
                    className="inline-flex items-center gap-0.5 p-0.5 rounded-full"
                    style={{
                      background: "var(--ck-surface)",
                      border: "1px solid var(--ck-outline-variant)",
                    }}
                  >
                    {(
                      [
                        { id: "fullDisk", labelKey: "scope.full_disk" },
                        { id: "allPresets", labelKey: "scope.all_presets" },
                        { id: "preset", labelKey: "scope.preset_folders" },
                        { id: "customFolder", labelKey: "scope.custom_folder" },
                      ] as const
                    ).map((m) => {
                      const active = settings.scanMode === m.id;
                      return (
                        <button
                          key={m.id}
                          type="button"
                          onClick={() => {
                            if (m.id === "customFolder") {
                              void pickCustomFolders();
                            } else {
                              void updateSettings({ scanMode: m.id }, true);
                            }
                          }}
                          className="ck-pressable px-3 py-1 rounded-full text-[12px] cursor-pointer transition-colors"
                          style={{
                            background: active ? "var(--ck-accent)" : "transparent",
                            color: active ? "var(--ck-on-accent)" : "var(--ck-on-surface-variant)",
                            fontWeight: active ? 600 : 400,
                          }}
                        >
                          {t(m.labelKey, lang)}
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Full-Disk Inclusions Switch Card (hides IM/Cloud when 0 detected; only rescans if scanMode === fullDisk) */}
                <div
                  className="rounded-[12px] overflow-hidden"
                  style={{
                    background: "var(--ck-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {[
                    ...((env?.imApps.length ?? 0) > 0
                      ? [
                          {
                            id: "im",
                            title: tf("scope.include_im", [env?.imApps.length ?? 0], lang),
                            subtitle: env!.imApps.map((a) => a.name).join(" · "),
                            checked: settings.fullScanIncludeIm,
                            onToggle: () =>
                              void updateSettings(
                                { fullScanIncludeIm: !settings.fullScanIncludeIm },
                                settings.scanMode === "fullDisk"
                              ),
                          },
                        ]
                      : []),
                    ...((env?.cloudDrives.length ?? 0) > 0
                      ? [
                          {
                            id: "cloud",
                            title: tf("scope.include_cloud", [env?.cloudDrives.length ?? 0], lang),
                            subtitle: env!.cloudDrives.map((c) => c.name).join(" · "),
                            checked: settings.fullScanIncludeCloudDrives,
                            onToggle: () =>
                              void updateSettings(
                                { fullScanIncludeCloudDrives: !settings.fullScanIncludeCloudDrives },
                                settings.scanMode === "fullDisk"
                              ),
                          },
                        ]
                      : []),
                    {
                      id: "ext",
                      title: tf("scope.include_external", [env?.externalVolumes.length ?? 0], lang),
                      subtitle:
                        env && env.externalVolumes.length > 0
                          ? env.externalVolumes.join(" · ")
                          : undefined,
                      checked: settings.fullScanIncludeExternalVolumes,
                      onToggle: () =>
                        void updateSettings(
                          {
                            fullScanIncludeExternalVolumes:
                              !settings.fullScanIncludeExternalVolumes,
                          },
                          settings.scanMode === "fullDisk"
                        ),
                    },
                  ].map((row, idx) => (
                    <React.Fragment key={row.id}>
                      {idx > 0 && (
                        <div
                          className="h-[1px] mx-4"
                          style={{ background: "var(--ck-outline-variant)" }}
                        />
                      )}
                      <div className="px-4 py-3 flex items-center justify-between gap-4">
                        <div className="min-w-0">
                          <div
                            className="text-[13px] font-medium"
                            style={{ color: "var(--ck-on-surface)" }}
                          >
                            {row.title}
                          </div>
                          {row.subtitle && (
                            <div
                              className="font-mono-ck text-[11px] truncate mt-0.5"
                              style={{ color: "var(--ck-on-surface-muted)" }}
                            >
                              {row.subtitle}
                            </div>
                          )}
                        </div>
                        <ToggleSwitch checked={row.checked} onChange={row.onToggle} />
                      </div>
                    </React.Fragment>
                  ))}
                </div>

                {/* Preset Directories */}
                <div className="flex flex-col gap-2">
                  <div className="flex items-center justify-between">
                    <span
                      className="text-[13px] font-semibold"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {tf("settings.detected_dirs", [env?.presets.length ?? 0], lang)}
                    </span>
                    <button
                      type="button"
                      onClick={() => void pickCustomFolders()}
                      className="ck-pressable inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[12px] font-semibold cursor-pointer"
                      style={{
                        background: "var(--ck-accent-container)",
                        color: "var(--ck-on-accent-container)",
                      }}
                    >
                      <FolderPlus size={12} />
                      <span>{t("settings.add_custom_folder", lang)}</span>
                    </button>
                  </div>
                  <div className="grid grid-cols-2 gap-2">
                    {(env?.presets ?? []).map((p) => {
                      const isOn =
                        settings.scanMode === "allPresets" ||
                        (settings.scanMode === "preset" &&
                          settings.enabledHotSpotIds.includes(p.id));
                      return (
                        <button
                          key={p.id}
                          type="button"
                          onClick={() => togglePresetHotspot(p.id)}
                          className="flex items-center gap-2.5 px-3 py-2.5 rounded-[11px] text-left cursor-pointer transition-colors"
                          style={{
                            background: isOn
                              ? "color-mix(in srgb, var(--ck-accent-container) 60%, var(--ck-surface))"
                              : "var(--ck-surface)",
                            border: isOn
                              ? "1px solid var(--ck-accent-border)"
                              : "1px solid var(--ck-outline-variant)",
                          }}
                        >
                          {isOn ? (
                            <CheckCircle2
                              size={15}
                              className="shrink-0"
                              style={{ color: "var(--ck-accent)" }}
                            />
                          ) : (
                            <Circle
                              size={15}
                              className="shrink-0"
                              style={{ color: "var(--ck-outline)" }}
                            />
                          )}
                          <div className="min-w-0 flex-1">
                            <div
                              className="text-[13px] font-medium truncate"
                              style={{ color: "var(--ck-on-surface)" }}
                            >
                              {t(p.titleKey, lang)}
                            </div>
                            <div
                              className="font-mono-ck text-[11px] truncate"
                              style={{ color: "var(--ck-on-surface-muted)" }}
                            >
                              {abbreviatePath(p.paths[0], env?.homeDir)}
                            </div>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Custom Scan Roots History List (1:1 macOS) */}
                {settings.customScanRootPaths.length > 0 && (
                  <div className="flex flex-col gap-2">
                    <div
                      className="text-[13px] font-semibold"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {t("settings.custom_roots", lang)}
                    </div>
                    <div
                      className="rounded-[12px] overflow-hidden"
                      style={{
                        background: "var(--ck-surface)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      {settings.customScanRootPaths.map((rootPath, idx) => {
                        const isCurrent =
                          settings.scanMode === "customFolder" &&
                          settings.activeCustomFolderPaths.includes(rootPath);
                        const folderName =
                          rootPath.split(/[\\/]/).filter(Boolean).pop() ?? rootPath;
                        return (
                          <React.Fragment key={rootPath}>
                            {idx > 0 && (
                              <div
                                className="h-[1px]"
                                style={{ background: "var(--ck-outline-variant)" }}
                              />
                            )}
                            <div className="px-3 py-2 flex items-center gap-2">
                              <button
                                type="button"
                                onClick={() =>
                                  void updateSettings(
                                    { scanMode: "customFolder", activeCustomFolderPaths: [rootPath] },
                                    true
                                  )
                                }
                                className="flex-1 flex items-center gap-2.5 min-w-0 text-left cursor-pointer"
                              >
                                <FolderOpen
                                  size={14}
                                  className="shrink-0"
                                  style={{
                                    color: isCurrent
                                      ? "var(--ck-accent)"
                                      : "var(--ck-on-surface-variant)",
                                  }}
                                />
                                <div className="min-w-0 flex-1">
                                  <div className="flex items-center gap-1.5">
                                    <span
                                      className="text-[13px] font-medium truncate"
                                      style={{ color: "var(--ck-on-surface)" }}
                                    >
                                      {folderName}
                                    </span>
                                    {isCurrent && (
                                      <span
                                        className="text-[10px] font-semibold px-1.5 py-0.5 rounded-full shrink-0"
                                        style={{
                                          background: "var(--ck-accent-container)",
                                          color: "var(--ck-on-accent-container)",
                                        }}
                                      >
                                        {t("settings.current_badge", lang)}
                                      </span>
                                    )}
                                  </div>
                                  <div
                                    className="font-mono-ck text-[11px] truncate"
                                    style={{ color: "var(--ck-on-surface-muted)" }}
                                  >
                                    {abbreviatePath(rootPath, env?.homeDir)}
                                  </div>
                                </div>
                              </button>

                              <button
                                type="button"
                                onClick={() => void revealActiveInExplorer(rootPath)}
                                title={t("action.reveal_finder", lang)}
                                className="w-6 h-6 rounded-[6px] flex items-center justify-center cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                                style={{ color: "var(--ck-on-surface-muted)" }}
                              >
                                <ExternalLink size={12} />
                              </button>
                              <button
                                type="button"
                                onClick={() => void removeCustomScanRoot(rootPath)}
                                title={t("common.clear", lang)}
                                className="w-6 h-6 rounded-[6px] flex items-center justify-center cursor-pointer hover:bg-[var(--ck-hover-fill)]"
                                style={{ color: "var(--ck-on-surface-muted)" }}
                              >
                                <X size={12} />
                              </button>
                            </div>
                          </React.Fragment>
                        );
                      })}
                    </div>
                  </div>
                )}

                <div className="h-[1px]" style={{ background: "var(--ck-outline-variant)" }} />

                {/* Exclusion Whitelist (Native Folder Picker + Inline Pattern Input) */}
                <div className="flex flex-col gap-2.5">
                  <div className="flex items-center justify-between gap-2">
                    <span
                      className="text-[13px] font-semibold"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {t("settings.excluded_patterns", lang)}
                    </span>
                    <button
                      type="button"
                      onClick={() => void pickExcludeFolders()}
                      className="ck-pressable inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[12px] font-semibold cursor-pointer"
                      style={{
                        background: "var(--ck-accent-container)",
                        color: "var(--ck-on-accent-container)",
                      }}
                    >
                      <FolderPlus size={12} />
                      <span>{t("settings.pick_exclude_folders", lang)}</span>
                    </button>
                  </div>

                  {settings.excludedPatterns.length > 0 && (
                    <div className="flex flex-wrap gap-1.5">
                      {settings.excludedPatterns.map((pat) => (
                        <span
                          key={pat}
                          className="font-mono-ck text-[11px] inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full"
                          style={{
                            background: "var(--ck-surface)",
                            color: "var(--ck-on-surface)",
                            border: "1px solid var(--ck-outline-variant)",
                          }}
                        >
                          <span>{pat}</span>
                          <button
                            type="button"
                            onClick={() =>
                              void updateSettings(
                                {
                                  excludedPatterns: settings.excludedPatterns.filter(
                                    (x) => x !== pat
                                  ),
                                },
                                true
                              )
                            }
                            className="cursor-pointer opacity-60 hover:opacity-100"
                          >
                            <X size={10} />
                          </button>
                        </span>
                      ))}
                    </div>
                  )}

                  <div className="flex gap-2">
                    <input
                      type="text"
                      value={newExclusion}
                      onChange={(e) => setNewExclusion(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                        if (e.key === "Enter") {
                          e.preventDefault();
                          commitExclusion();
                        }
                      }}
                      placeholder={t("settings.excluded_placeholder", lang)}
                      className="flex-1 font-mono-ck text-[12px] px-3 py-1.5 rounded-[8px] outline-none"
                      style={{
                        background: "var(--ck-surface)",
                        border: "1px solid var(--ck-outline)",
                        color: "var(--ck-on-surface)",
                      }}
                    />
                    <button
                      type="button"
                      onClick={commitExclusion}
                      className="ck-pressable px-3.5 py-1.5 rounded-[8px] text-[12px] font-semibold cursor-pointer"
                      style={{ background: "var(--ck-accent)", color: "var(--ck-on-accent)" }}
                    >
                      {t("common.add", lang)}
                    </button>
                  </div>
                </div>
              </div>
            )}

            {/* ==================== TAB 3: FILE TYPES ==================== */}
            {activeTab === "types" && (
              <div className="flex flex-col gap-4">
                {/* Summary Bar + Recommended / Select All Quick Presets */}
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2 font-mono-ck text-[13px] font-semibold">
                    <span style={{ color: "var(--ck-on-surface)" }}>
                      {settings.enabledScanTypes.length} / {ALL_SCAN_FILE_TYPES.length}
                    </span>
                    {settings.customScanExtensions.length > 0 && (
                      <span
                        className="text-[11px] font-medium px-2 py-0.5 rounded-full"
                        style={{
                          background: "var(--ck-accent-container)",
                          color: "var(--ck-on-accent-container)",
                        }}
                      >
                        +{settings.customScanExtensions.length} {t("slice.custom", lang)}
                      </span>
                    )}
                  </div>

                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={applyRecommendedTypes}
                      className="ck-pressable px-2.5 py-1 rounded-full text-[12px] cursor-pointer"
                      style={{
                        background: isRecommendedTypes
                          ? "var(--ck-accent-container)"
                          : "var(--ck-surface)",
                        color: isRecommendedTypes
                          ? "var(--ck-on-accent-container)"
                          : "var(--ck-on-surface-variant)",
                        border: isRecommendedTypes
                          ? "1px solid var(--ck-accent-border)"
                          : "1px solid var(--ck-outline-variant)",
                        fontWeight: isRecommendedTypes ? 600 : 500,
                      }}
                    >
                      {t("settings.recommended_types", lang)}
                    </button>
                    <button
                      type="button"
                      onClick={selectAllTypes}
                      className="ck-pressable px-2.5 py-1 rounded-full text-[12px] cursor-pointer"
                      style={{
                        background: isAllTypesSelected
                          ? "var(--ck-accent-container)"
                          : "var(--ck-surface)",
                        color: isAllTypesSelected
                          ? "var(--ck-on-accent-container)"
                          : "var(--ck-on-surface-variant)",
                        border: isAllTypesSelected
                          ? "1px solid var(--ck-accent-border)"
                          : "1px solid var(--ck-outline-variant)",
                        fontWeight: isAllTypesSelected ? 600 : 500,
                      }}
                    >
                      {t("settings.select_all_types", lang)}
                    </button>
                  </div>
                </div>

                {/* 5 One-Click Persona Presets (1:1 SharedPreviewEngine/formats.json & macOS) */}
                <div
                  className="rounded-[12px] p-3 flex flex-col gap-2"
                  style={{
                    background: "var(--ck-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span
                      className="text-[11px] font-semibold uppercase tracking-wide"
                      style={{ color: "var(--ck-on-surface-muted)" }}
                    >
                      {t("settings.persona_presets", lang)}
                    </span>
                    {(() => {
                      const activePreset = personaPresets.find(isPersonaPresetActive);
                      if (!activePreset) return null;
                      return (
                        <span
                          className="text-[11px] truncate max-w-[420px]"
                          style={{ color: "var(--ck-on-surface-muted)" }}
                        >
                          {localizePresetDesc(activePreset)}
                        </span>
                      );
                    })()}
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    {personaPresets.map((preset) => {
                      const active = isPersonaPresetActive(preset);
                      return (
                        <button
                          key={preset.id}
                          type="button"
                          title={localizePresetDesc(preset)}
                          onClick={(e) => {
                            e.currentTarget.blur();
                            applyPersonaPreset(preset);
                          }}
                          className="ck-pressable inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[12px] cursor-pointer transition-colors"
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
                          <span>{localizePresetTitle(preset)}</span>
                          <span
                            className="font-mono-ck tabular-nums text-[10px] opacity-75"
                          >
                            {preset.enabledScanTypes.length}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* 3×3 Grid with Category Icons & Dynamic 1–9 Sidebar Shortcut Badges */}
                <div className="grid grid-cols-3 gap-2">
                  {ALL_SCAN_FILE_TYPES.map((ft) => {
                    const enabled = settings.enabledScanTypes.includes(ft);
                    const Icon = fileTypeIcon(ft);
                    const sliceTab = sliceTabs.find((tb) => tb.fileType === ft);
                    return (
                      <button
                        key={ft}
                        type="button"
                        onClick={() => toggleScanType(ft)}
                        className="text-left px-3 py-2.5 rounded-[11px] flex flex-col gap-1.5 cursor-pointer transition-colors"
                        style={{
                          background: enabled
                            ? "color-mix(in srgb, var(--ck-accent-container) 72%, var(--ck-surface))"
                            : "var(--ck-surface)",
                          border: enabled
                            ? "1.25px solid color-mix(in srgb, var(--ck-accent) 60%, transparent)"
                            : "1px solid var(--ck-outline-variant)",
                        }}
                      >
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex items-center gap-1.5 min-w-0">
                            <span
                              style={{
                                color: enabled
                                  ? "var(--ck-accent)"
                                  : "var(--ck-on-surface-variant)",
                              }}
                            >
                              <Icon size={13.5} />
                            </span>
                            <span
                              className="text-[13px] font-semibold truncate"
                              style={{ color: "var(--ck-on-surface)" }}
                            >
                              {t(`type.${ft}`, lang)}
                            </span>
                          </div>

                          {enabled ? (
                            sliceTab ? (
                              <span
                                className="font-mono-ck text-[10px] font-semibold w-[18px] h-[18px] rounded-[5px] flex items-center justify-center shrink-0"
                                style={{
                                  background: "var(--ck-accent)",
                                  color: "var(--ck-on-accent)",
                                }}
                              >
                                {sliceTab.index}
                              </span>
                            ) : (
                              <CheckCircle2
                                size={14}
                                className="shrink-0"
                                style={{ color: "var(--ck-accent)" }}
                              />
                            )
                          ) : (
                            <Circle
                              size={14}
                              className="shrink-0"
                              style={{ color: "var(--ck-outline)" }}
                            />
                          )}
                        </div>
                        <span
                          className="font-mono-ck text-[10px] truncate"
                          style={{
                            color: enabled
                              ? "var(--ck-on-accent-container)"
                              : "var(--ck-on-surface-muted)",
                          }}
                        >
                          {FILE_TYPE_EXTENSIONS_SUMMARY[ft]}
                        </span>
                      </button>
                    );
                  })}
                </div>

                <div className="h-[1px]" style={{ background: "var(--ck-outline-variant)" }} />

                {/* Custom Extensions (Comma/Space Multi-Entry + Dynamic Shortcut Badge) */}
                <div className="flex flex-col gap-2.5">
                  <div className="flex items-center gap-2">
                    <span
                      className="text-[13px] font-semibold"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {t("settings.custom_extensions", lang)}
                    </span>
                    {customSliceTab && (
                      <span
                        className="font-mono-ck text-[11px] font-semibold px-2 py-0.5 rounded-full"
                        style={{
                          background: "var(--ck-accent-container)",
                          color: "var(--ck-on-accent-container)",
                        }}
                      >
                        #{customSliceTab.index}
                      </span>
                    )}
                  </div>

                  <div className="flex gap-2">
                    <input
                      type="text"
                      value={newCustomExt}
                      onChange={(e) => setNewCustomExt(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                        if (e.key === "Enter") {
                          e.preventDefault();
                          commitCustomExtensions();
                        }
                      }}
                      placeholder={t("settings.custom_ext_placeholder", lang)}
                      className="flex-1 font-mono-ck text-[12px] px-3 py-1.5 rounded-[8px] outline-none"
                      style={{
                        background: "var(--ck-surface)",
                        border: "1px solid var(--ck-outline)",
                        color: "var(--ck-on-surface)",
                      }}
                    />
                    <button
                      type="button"
                      onClick={commitCustomExtensions}
                      className="ck-pressable px-3.5 py-1.5 rounded-[8px] text-[12px] font-semibold cursor-pointer"
                      style={{ background: "var(--ck-accent)", color: "var(--ck-on-accent)" }}
                    >
                      {t("common.add", lang)}
                    </button>
                  </div>

                  {settings.customScanExtensions.length > 0 && (
                    <div className="flex flex-wrap gap-1.5">
                      {settings.customScanExtensions.map((ext) => (
                        <span
                          key={ext}
                          className="font-mono-ck text-[11px] inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full"
                          style={{
                            background: "var(--ck-accent-container)",
                            color: "var(--ck-on-accent-container)",
                            border: "1px solid var(--ck-accent-border)",
                          }}
                        >
                          <span>.{ext}</span>
                          <button
                            type="button"
                            onClick={() => {
                              pendingRescanRef.current = true;
                              void updateSettings(
                                {
                                  customScanExtensions: settings.customScanExtensions.filter(
                                    (x) => x !== ext
                                  ),
                                },
                                false
                              );
                            }}
                            className="cursor-pointer opacity-75 hover:opacity-100"
                          >
                            <X size={10} />
                          </button>
                        </span>
                      ))}
                    </div>
                  )}
                </div>
              </div>
            )}

            {/* ==================== TAB 4: SAFETY & PRIVACY ==================== */}
            {activeTab === "safety" && (
              <div className="flex flex-col gap-5">
                <div
                  className="rounded-[12px] overflow-hidden"
                  style={{
                    background: "var(--ck-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {/* Minimum File Size Filter (Instant In-Memory) */}
                  <div className="px-4 py-3.5 flex items-center justify-between gap-4">
                    <span
                      className="text-[13px] font-medium"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {t("settings.min_file_size", lang)}
                    </span>
                    <div
                      className="inline-flex items-center gap-0.5 p-0.5 rounded-full"
                      style={{
                        background: "var(--ck-surface-container)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      {[0, 1, 10, 50, 100].map((mb) => {
                        const active = settings.minSizeMb === mb;
                        return (
                          <button
                            key={mb}
                            type="button"
                            onClick={() => void updateSettings({ minSizeMb: mb }, false)}
                            className="ck-pressable font-mono-ck text-[11px] px-2.5 py-1 rounded-full cursor-pointer"
                            style={{
                              background: active ? "var(--ck-accent)" : "transparent",
                              color: active
                                ? "var(--ck-on-accent)"
                                : "var(--ck-on-surface-variant)",
                              fontWeight: active ? 600 : 400,
                            }}
                          >
                            {mb === 0 ? t("common.all", lang) : `≥${mb} MB`}
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <div
                    className="h-[1px] mx-4"
                    style={{ background: "var(--ck-outline-variant)" }}
                  />

                  {/* Warn Before Trashing Cloud Files */}
                  <div className="px-4 py-3.5 flex items-center justify-between gap-4">
                    <span
                      className="text-[13px] font-medium"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {t("settings.cloud_warn_row", lang)}
                    </span>
                    <ToggleSwitch
                      checked={settings.warnBeforeTrashingCloudFiles}
                      onChange={() =>
                        void updateSettings({
                          warnBeforeTrashingCloudFiles: !settings.warnBeforeTrashingCloudFiles,
                        })
                      }
                    />
                  </div>
                </div>

                {/* Atomic Session Transaction Log */}
                <div className="flex flex-col gap-2">
                  <div
                    className="text-[12px] font-semibold"
                    style={{ color: "var(--ck-on-surface-muted)" }}
                  >
                    {tf("settings.session_log", [history.length], lang)}
                  </div>
                  {history.length === 0 ? (
                    <div
                      className="text-[12px] p-4 rounded-[11px]"
                      style={{
                        background: "var(--ck-surface)",
                        color: "var(--ck-on-surface-muted)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      {t("settings.session_log_empty", lang)}
                    </div>
                  ) : (
                    <div
                      className="rounded-[12px] overflow-hidden"
                      style={{
                        background: "var(--ck-surface)",
                        border: "1px solid var(--ck-outline-variant)",
                      }}
                    >
                      {history.slice(0, 15).map((tx, idx) => (
                        <React.Fragment key={tx.id}>
                          {idx > 0 && (
                            <div
                              className="h-[1px]"
                              style={{ background: "var(--ck-outline-variant)" }}
                            />
                          )}
                          <div className="flex items-center justify-between px-3.5 py-2.5 text-[12px] gap-3">
                            <span
                              className="truncate"
                              style={{
                                color: tx.isReverted
                                  ? "var(--ck-on-surface-muted)"
                                  : "var(--ck-on-surface)",
                              }}
                            >
                              {tx.summary}
                            </span>
                            {tx.isReverted ? (
                              <span
                                className="text-[11px] shrink-0"
                                style={{ color: "var(--ck-on-surface-muted)" }}
                              >
                                {t("common.reverted", lang)}
                              </span>
                            ) : (
                              <button
                                type="button"
                                onClick={() => void revertTransaction(tx.id)}
                                className="ck-pressable px-2.5 py-1 rounded-full text-[11px] font-semibold shrink-0 cursor-pointer"
                                style={{
                                  background: "var(--ck-success-container)",
                                  color: "var(--ck-on-success-container)",
                                }}
                              >
                                {t("common.restore", lang)}
                              </button>
                            )}
                          </div>
                        </React.Fragment>
                      ))}
                    </div>
                  )}
                </div>
              </div>
            )}

            {/* ==================== TAB 5: APPEARANCE & LANGUAGE ==================== */}
            {activeTab === "appearance" && (
              <div className="flex flex-col gap-5">
                {/* Appearance Mode Cards (System 50/50 split, Light, Dark) */}
                <div className="flex flex-col gap-2.5">
                  <div
                    className="text-[13px] font-semibold"
                    style={{ color: "var(--ck-on-surface)" }}
                  >
                    {t("settings.appearance", lang)}
                  </div>
                  <div className="grid grid-cols-3 gap-3">
                    {(["system", "light", "dark"] as AppAppearanceMode[]).map((mode) => {
                      const active = settings.appearanceMode === mode;
                      return (
                        <button
                          key={mode}
                          type="button"
                          onClick={() => void updateSettings({ appearanceMode: mode })}
                          className="p-2.5 rounded-[12px] flex flex-col gap-2.5 text-left cursor-pointer transition-colors"
                          style={{
                            background: active
                              ? "color-mix(in srgb, var(--ck-accent-container) 65%, var(--ck-surface))"
                              : "var(--ck-surface)",
                            border: active
                              ? "1.5px solid var(--ck-accent)"
                              : "1px solid var(--ck-outline-variant)",
                          }}
                        >
                          <MiniWorkbenchThumbnail mode={mode} />
                          <div className="flex items-center justify-between px-0.5">
                            <span
                              className="text-[13px]"
                              style={{
                                color: active
                                  ? "var(--ck-on-accent-container)"
                                  : "var(--ck-on-surface)",
                                fontWeight: active ? 600 : 500,
                              }}
                            >
                              {t(`appearance.${mode}`, lang)}
                            </span>
                            {active ? (
                              <CheckCircle2 size={14} style={{ color: "var(--ck-accent)" }} />
                            ) : (
                              <Circle size={14} style={{ color: "var(--ck-outline)" }} />
                            )}
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Language & Welcome Screen Card */}
                <div
                  className="rounded-[12px] overflow-hidden"
                  style={{
                    background: "var(--ck-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <div className="p-4 flex flex-col gap-3">
                    <div
                      className="text-[13px] font-medium"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {t("settings.language", lang)}
                    </div>

                    <div className="grid grid-cols-4 gap-2">
                      {LANGUAGE_OPTIONS.map((opt) => {
                        const active = settings.languageCode === opt.code;
                        return (
                          <button
                            key={opt.code}
                            type="button"
                            onClick={() => void updateSettings({ languageCode: opt.code })}
                            className="ck-pressable px-2.5 py-2 rounded-[9px] text-[12px] font-medium cursor-pointer flex items-center justify-center gap-1.5"
                            style={{
                              background: active
                                ? "var(--ck-accent)"
                                : "var(--ck-surface-container)",
                              color: active ? "var(--ck-on-accent)" : "var(--ck-on-surface)",
                              border: active
                                ? "1px solid transparent"
                                : "1px solid var(--ck-outline-variant)",
                            }}
                          >
                            {active && <Check size={12} />}
                            <span>
                              {opt.code === "system"
                                ? t("settings.lang.system", lang)
                                : opt.nativeName}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <div
                    className="h-[1px] mx-4"
                    style={{ background: "var(--ck-outline-variant)" }}
                  />

                  <div className="px-4 py-3 flex items-center justify-between gap-4">
                    <span
                      className="text-[13px] font-medium"
                      style={{ color: "var(--ck-on-surface)" }}
                    >
                      {t("settings.welcome_row", lang)}
                    </span>
                    <button
                      type="button"
                      onClick={() => {
                        setOpen(false);
                        openOnboardingOverlay();
                      }}
                      className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-[12px] font-medium cursor-pointer"
                      style={{
                        background: "var(--ck-surface-container)",
                        color: "var(--ck-on-surface)",
                        border: "1px solid var(--ck-outline)",
                      }}
                    >
                      <Sparkles size={11.5} />
                      <span>{t("common.open", lang)}</span>
                    </button>
                  </div>
                </div>
              </div>
            )}
          </div>

          {/* Bottom Footer Action Bar with Done Pill */}
          <div
            className="px-7 py-3.5 flex items-center justify-end shrink-0"
            style={{ borderTop: "1px solid var(--ck-outline-variant)" }}
          >
            <button
              type="button"
              onClick={() => setOpen(false)}
              className="ck-pressable px-5 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer"
              style={{ background: "var(--ck-accent)", color: "var(--ck-on-accent)" }}
            >
              {t("common.done", lang)}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};

/** Styled Toggle Switch matching macOS .toggleStyle(.switch) with Cobalt tint */
const ToggleSwitch: React.FC<{ checked: boolean; onChange: () => void }> = ({
  checked,
  onChange,
}) => (
  <button
    type="button"
    role="switch"
    aria-checked={checked}
    onClick={onChange}
    className="w-[34px] h-[20px] rounded-full p-[2px] flex items-center shrink-0 cursor-pointer transition-colors"
    style={{
      background: checked ? "var(--ck-accent)" : "var(--ck-outline)",
      justifyContent: checked ? "flex-end" : "flex-start",
    }}
  >
    <span
      className="w-[16px] h-[16px] rounded-full block transition-transform"
      style={{
        background: "#FFFFFF",
        boxShadow: "0 1px 2px rgba(0,0,0,0.22)",
      }}
    />
  </button>
);

/** 3-Column Windows Mini Workbench Appearance Thumbnail (System renders 50/50 Light/Dark split) */
const MiniWorkbenchThumbnail: React.FC<{ mode: AppAppearanceMode }> = ({ mode }) => {
  const renderPane = (isDark: boolean) => {
    const titleBarBg = isDark ? "#18181D" : "#FAFAFA";
    const sidebarBg = isDark ? "#16161A" : "#F4F4F5";
    const centerBg = isDark ? "#111114" : "#FFFFFF";
    const cardBg = isDark ? "#1E1E24" : "#F4F4F5";
    const lineBg = isDark ? "#2A2A32" : "#E4E4E7";
    const captionInk = isDark ? "#71717A" : "#A1A1AA";
    const accent = isDark ? "#3B82F6" : "#2563EB";
    const tankGreen = isDark ? "rgba(52,211,153,0.34)" : "rgba(16,185,129,0.28)";

    return (
      <div className="w-full h-full flex flex-col">
        {/* Authentic Windows minimalist title bar with top-right graphite caption dashes (— □ ×) */}
        <div
          className="h-[11px] px-1.5 flex items-center justify-between shrink-0"
          style={{ background: titleBarBg, borderBottom: `1px solid ${lineBg}` }}
        >
          <div className="w-4 h-1 rounded-[1px]" style={{ background: lineBg }} />
          <div className="flex items-center gap-1" style={{ color: captionInk }}>
            <span className="block w-[5px] h-[1px]" style={{ background: captionInk }} />
            <span
              className="block w-[4.5px] h-[4.5px]"
              style={{ border: `0.75px solid ${captionInk}` }}
            />
            <span className="text-[8px] leading-none font-medium">×</span>
          </div>
        </div>

        <div className="flex-1 flex min-h-0">
          {/* Left sidebar */}
          <div
            className="w-[24%] h-full p-1.5 flex flex-col justify-between"
            style={{ background: sidebarBg }}
          >
            <div className="flex flex-col gap-1">
              <div
                className="w-full h-1.5 rounded-[2px]"
                style={{ background: `${accent}38` }}
              />
              <div className="w-4/5 h-1 rounded-[2px]" style={{ background: lineBg }} />
            </div>
            <div className="w-full h-3 rounded-[3px]" style={{ background: tankGreen }} />
          </div>

          {/* Center canvas + floating keycap dock */}
          <div
            className="flex-1 h-full p-1.5 flex flex-col justify-between gap-1"
            style={{ background: centerBg }}
          >
            <div className="flex-1 rounded-[4px]" style={{ background: cardBg }} />
            <div
              className="self-center flex items-center gap-1 px-1.5 py-0.5 rounded-full"
              style={{ background: sidebarBg }}
            >
              <span className="w-1.5 h-1 rounded-[1px]" style={{ background: captionInk }} />
              <span className="w-1.5 h-1 rounded-[1px]" style={{ background: accent }} />
              <span className="w-1.5 h-1 rounded-[1px]" style={{ background: captionInk }} />
            </div>
          </div>

          {/* Right queue */}
          <div
            className="w-[22%] h-full p-1.5 flex flex-col gap-1"
            style={{ background: sidebarBg, opacity: 0.78 }}
          >
            <div className="w-full h-2 rounded-[2px]" style={{ background: `${accent}33` }} />
            <div className="w-full h-1.5 rounded-[2px]" style={{ background: lineBg }} />
            <div className="w-3/4 h-1.5 rounded-[2px]" style={{ background: lineBg }} />
          </div>
        </div>
      </div>
    );
  };

  return (
    <div
      className="h-[74px] rounded-[8px] overflow-hidden relative"
      style={{ border: "1px solid var(--ck-outline-variant)" }}
    >
      {mode === "system" ? (
        <>
          <div className="absolute inset-0">{renderPane(false)}</div>
          <div
            className="absolute inset-0"
            style={{ clipPath: "inset(0 0 0 50%)" }}
          >
            {renderPane(true)}
          </div>
          <div
            className="absolute top-0 bottom-0 left-1/2 w-[1px]"
            style={{ background: "var(--ck-outline)" }}
          />
        </>
      ) : (
        renderPane(mode === "dark")
      )}
    </div>
  );
};
