import React, { useEffect, useRef, useState } from "react";
import {
  ChevronDown,
  FolderOpen,
  HardDrive,
  HelpCircle,
  Loader2,
  Minus,
  RefreshCw,
  Settings,
  Sparkles,
  Square,
  StopCircle,
  X,
} from "lucide-react";
import { PeekSortAppLogo } from "./DesignPrimitives";
import { tauriApi } from "../services/tauriBridge";
import { useWorkbenchStore } from "../store/workbenchStore";
import { t } from "../i18n";

const RestoreWindowIcon: React.FC = () => (
  <svg width="11" height="11" viewBox="0 0 12 12" fill="none" aria-hidden="true">
    <rect x="3.25" y="1.25" width="7.5" height="7.5" rx="1" stroke="currentColor" strokeWidth="1.15" />
    <path
      d="M8.75 8.75V9.75C8.75 10.3023 8.30228 10.75 7.75 10.75H2.25C1.69772 10.75 1.25 10.3023 1.25 9.75V4.25C1.25 3.69772 1.69772 3.25 2.25 3.25H3.25"
      stroke="currentColor"
      strokeWidth="1.15"
    />
  </svg>
);

/** Shared window drag & double-click maximize handler for integrated full-bleed headers */
export function handleWindowDragMouseDown(e: React.MouseEvent): void {
  if (e.button !== 0) return;
  const target = e.target as HTMLElement | null;
  if (!target) return;
  if (target.closest("button, input, textarea, select, a, [data-app-menu], [data-no-drag]")) {
    return;
  }
  // Let Tauri v2's native data-tauri-drag-region listener handle direct hits without double-firing
  if (target.hasAttribute("data-tauri-drag-region")) return;
  if (e.detail === 2) {
    void tauriApi.windowControls.toggleMaximize();
  } else {
    void tauriApi.windowControls.startDragging();
  }
}

/** Flush top-right Windows 11 Minimize / Maximize / Close caption buttons (always mounted above error boundaries) */
export const WindowCaptionButtons: React.FC = () => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const [isMaximized, setIsMaximized] = useState(false);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const syncMaximized = () => {
      void tauriApi.windowControls.isMaximized().then((maxed) => {
        if (!disposed) setIsMaximized(maxed);
      });
    };
    syncMaximized();
    void tauriApi.windowControls.onResized(syncMaximized).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });
    return () => {
      disposed = true;
      if (unlisten) unlisten();
    };
  }, []);

  return (
    <div
      data-no-drag
      className="fixed top-0 right-0 h-[32px] flex items-stretch select-none z-[60]"
    >
      <button
        type="button"
        onClick={() => void tauriApi.windowControls.minimize()}
        aria-label={t("common.minimize", lang)}
        title={t("common.minimize", lang)}
        className="ck-win-caption-btn"
      >
        <Minus size={13} strokeWidth={1.6} />
      </button>
      <button
        type="button"
        onClick={() => {
          void tauriApi.windowControls
            .toggleMaximize()
            .then(() => tauriApi.windowControls.isMaximized())
            .then(setIsMaximized);
        }}
        aria-label={isMaximized ? t("common.restore", lang) : t("common.maximize", lang)}
        title={isMaximized ? t("common.restore", lang) : t("common.maximize", lang)}
        className="ck-win-caption-btn"
      >
        {isMaximized ? <RestoreWindowIcon /> : <Square size={10.5} strokeWidth={1.6} />}
      </button>
      <button
        type="button"
        onClick={() => void tauriApi.windowControls.close()}
        aria-label={t("common.close", lang)}
        title={t("common.close", lang)}
        className="ck-win-caption-btn ck-win-caption-close"
      >
        <X size={13.5} strokeWidth={1.6} />
      </button>
    </div>
  );
};

export const TitleBarScanPill: React.FC<{
  scanSourceTitle: string;
  lang: Parameters<typeof t>[1];
  onCancel: () => void;
}> = ({ scanSourceTitle, lang, onCancel }) => {
  const scannedItems = useWorkbenchStore((s) => s.scanProgress?.scannedItems ?? 0);
  return (
    <div
      data-no-drag
      className="h-[24px] pl-2.5 pr-1 rounded-full flex items-center gap-1.5 max-w-[280px] min-w-0"
      style={{
        background: "var(--ck-surface)",
        border: "1px solid var(--ck-outline-variant)",
      }}
    >
      <Loader2
        size={11.5}
        strokeWidth={1.75}
        className="animate-spin shrink-0"
        style={{ color: "var(--ck-accent)" }}
      />
      <span
        className="text-[12px] font-medium truncate"
        style={{ color: "var(--ck-on-surface)" }}
      >
        {scanSourceTitle}
      </span>
      {scannedItems > 0 && (
        <span
          className="font-mono-ck text-[11px] tabular-nums shrink-0"
          style={{ color: "var(--ck-on-surface-muted)" }}
        >
          {scannedItems.toLocaleString()}
        </span>
      )}
      <button
        type="button"
        onClick={onCancel}
        title={`${t("win.cancel_scan", lang)} (Esc)`}
        aria-label={t("win.cancel_scan", lang)}
        className="ck-pressable w-[18px] h-[18px] rounded-full flex items-center justify-center cursor-pointer shrink-0 hover:bg-[var(--ck-warning-container)]"
        style={{ color: "var(--ck-warning)" }}
      >
        <StopCircle size={11.5} strokeWidth={1.6} />
      </button>
    </div>
  );
};

/** Compact brand wordmark + dropdown App Menu (1:1 macOS leftSidebar header) */
export const BrandAppMenu: React.FC<{ isDark: boolean; compact?: boolean }> = ({
  isDark,
}) => {
  const settings = useWorkbenchStore((s) => s.settings);
  const triggerScan = useWorkbenchStore((s) => s.triggerScan);
  const triggerFullDiskScan = useWorkbenchStore((s) => s.triggerFullDiskScan);
  const pickCustomFolders = useWorkbenchStore((s) => s.pickCustomFolders);
  const setSettingsOpen = useWorkbenchStore((s) => s.setSettingsOpen);
  const setHelpOverlayOpen = useWorkbenchStore((s) => s.setHelpOverlayOpen);
  const openOnboardingOverlay = useWorkbenchStore((s) => s.openOnboardingOverlay);
  const registerLocalOverlay = useWorkbenchStore((s) => s.registerLocalOverlay);
  const closeLocalOverlaysToken = useWorkbenchStore((s) => s.closeLocalOverlaysToken);

  const [isAppMenuOpen, setIsAppMenuOpen] = useState(false);

  useEffect(() => {
    if (!isAppMenuOpen) return;
    return registerLocalOverlay();
  }, [isAppMenuOpen, registerLocalOverlay]);

  const lastCloseTokenRef = useRef(closeLocalOverlaysToken);
  useEffect(() => {
    if (closeLocalOverlaysToken === lastCloseTokenRef.current) return;
    lastCloseTokenRef.current = closeLocalOverlaysToken;
    setIsAppMenuOpen(false);
  }, [closeLocalOverlaysToken]);

  const lang = settings.languageCode;

  return (
    <div className="flex items-center gap-1.5 relative shrink-0" data-app-menu>
      <button
        type="button"
        onClick={() => setIsAppMenuOpen((v) => !v)}
        aria-expanded={isAppMenuOpen}
        aria-haspopup="menu"
        className="ck-pressable ck-titlebar-brand flex items-center gap-1.5 px-1.5 py-1 -ml-1.5 rounded-[7px] cursor-pointer"
      >
        <PeekSortAppLogo size={17} dark={isDark} />
        <span className="text-[13px] font-semibold tracking-[-0.02em] leading-none">
          PeekSort
        </span>
        <ChevronDown size={11} strokeWidth={1.7} className="ck-titlebar-brand-chevron -ml-0.5" />
      </button>

      {isAppMenuOpen && (
        <>
          <div
            className="fixed inset-0 z-[79]"
            onMouseDown={() => setIsAppMenuOpen(false)}
          />
          <div
            role="menu"
            className="ck-floating-glass absolute left-0 top-full mt-1.5 w-[256px] rounded-[12px] p-1.5 z-[80] flex flex-col gap-0.5 text-[13px]"
          >
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setIsAppMenuOpen(false);
                void triggerFullDiskScan();
              }}
              className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center justify-between gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
              style={{ color: "var(--ck-on-surface)" }}
            >
              <span className="flex items-center gap-2 min-w-0">
                <HardDrive
                  size={13.5}
                  strokeWidth={1.6}
                  style={{ color: "var(--ck-accent)" }}
                  className="shrink-0"
                />
                <span className="truncate">{t("menu.full_scan", lang)}</span>
              </span>
              <span
                className="font-mono-ck text-[11px] shrink-0"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                Ctrl+Shift+A
              </span>
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setIsAppMenuOpen(false);
                void pickCustomFolders();
              }}
              className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center justify-between gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
              style={{ color: "var(--ck-on-surface)" }}
            >
              <span className="flex items-center gap-2 min-w-0">
                <FolderOpen
                  size={13.5}
                  strokeWidth={1.6}
                  style={{ color: "var(--ck-on-surface-variant)" }}
                  className="shrink-0"
                />
                <span className="truncate">{t("menu.choose_folder", lang)}</span>
              </span>
              <span
                className="font-mono-ck text-[11px] shrink-0"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                Ctrl+O
              </span>
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setIsAppMenuOpen(false);
                void triggerScan();
              }}
              className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center justify-between gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
              style={{ color: "var(--ck-on-surface)" }}
            >
              <span className="flex items-center gap-2 min-w-0">
                <RefreshCw
                  size={13}
                  strokeWidth={1.6}
                  style={{ color: "var(--ck-on-surface-variant)" }}
                  className="shrink-0"
                />
                <span className="truncate">{t("menu.rescan", lang)}</span>
              </span>
              <span
                className="font-mono-ck text-[11px] shrink-0"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                Ctrl+R
              </span>
            </button>

            <div
              className="h-[1px] my-0.5 mx-1"
              style={{ background: "var(--ck-outline-variant)" }}
            />

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setIsAppMenuOpen(false);
                setHelpOverlayOpen(true);
              }}
              className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center justify-between gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
              style={{ color: "var(--ck-on-surface)" }}
            >
              <span className="flex items-center gap-2 min-w-0">
                <HelpCircle
                  size={13.5}
                  strokeWidth={1.6}
                  style={{ color: "var(--ck-on-surface-variant)" }}
                  className="shrink-0"
                />
                <span className="truncate">{t("win.shortcut_cheatsheet_title", lang)}</span>
              </span>
              <span
                className="font-mono-ck text-[11px] shrink-0"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                ?
              </span>
            </button>

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setIsAppMenuOpen(false);
                openOnboardingOverlay();
              }}
              className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center justify-between gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
              style={{ color: "var(--ck-on-surface)" }}
            >
              <span className="flex items-center gap-2 min-w-0">
                <Sparkles
                  size={13.5}
                  strokeWidth={1.6}
                  style={{ color: "var(--ck-on-surface-variant)" }}
                  className="shrink-0"
                />
                <span className="truncate">{t("menu.welcome", lang)}</span>
              </span>
            </button>

            <div
              className="h-[1px] my-0.5 mx-1"
              style={{ background: "var(--ck-outline-variant)" }}
            />

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setIsAppMenuOpen(false);
                setSettingsOpen(true);
              }}
              className="w-full px-2.5 py-1.5 rounded-[7px] flex items-center justify-between gap-2 hover:bg-[var(--ck-hover-fill)] cursor-pointer text-left"
              style={{ color: "var(--ck-on-surface)" }}
            >
              <span className="flex items-center gap-2 min-w-0">
                <Settings
                  size={13.5}
                  strokeWidth={1.6}
                  style={{ color: "var(--ck-on-surface-variant)" }}
                  className="shrink-0"
                />
                <span className="truncate">{t("menu.settings", lang)}</span>
              </span>
              <span
                className="font-mono-ck text-[11px] shrink-0"
                style={{ color: "var(--ck-on-surface-muted)" }}
              >
                Ctrl+,
              </span>
            </button>
          </div>
        </>
      )}
    </div>
  );
};
