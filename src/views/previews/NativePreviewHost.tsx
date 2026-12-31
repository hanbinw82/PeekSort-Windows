import React, { useCallback, useEffect, useRef, useState } from "react";
import { Loader2, Monitor } from "lucide-react";
import { isTauriRuntime, tauriApi } from "../../services/tauriBridge";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { t } from "../../i18n";
import type { AppLanguage, PreviewRect } from "../../types/peeksort";

export interface NativePreviewHostProps {
  path: string;
  enabled: boolean;
  compact?: boolean;
  inLightbox?: boolean;
  fallback?: React.ReactNode;
  onAvailabilityChange?: (available: boolean) => void;
}

type AttachState = "attaching" | "attached" | "suspended";

interface ProbeState {
  path: string;
  available: boolean;
}

// Bottom clearance reserved when the transient bottom-center toast is visible (bottom: 82px + pill height)
const TOAST_CLEARANCE_BOTTOM_CSS_PX = 138;
// Debounce rapid J/K file switching so holding navigation keys doesn't spawn dozens of COM prevhost.exe surrogates
const NATIVE_PROBE_DEBOUNCE_MS = 120;

function measurePhysicalRect(
  el: HTMLElement | null,
  reserveToastClearance = false
): PreviewRect | null {
  if (!el) return null;
  const rect = el.getBoundingClientRect();
  const dpr =
    typeof window !== "undefined" &&
    Number.isFinite(window.devicePixelRatio) &&
    window.devicePixelRatio > 0
      ? window.devicePixelRatio
      : 1;
  let cssHeight = rect.height;
  if (reserveToastClearance && typeof window !== "undefined") {
    const maxBottomCss = window.innerHeight - TOAST_CLEARANCE_BOTTOM_CSS_PX;
    if (rect.top + cssHeight > maxBottomCss) {
      cssHeight = Math.max(0, maxBottomCss - rect.top);
    }
  }
  const width = Math.round(rect.width * dpr);
  const height = Math.round(cssHeight * dpr);
  if (width < 4 || height < 4) return null;
  return {
    x: Math.round(rect.left * dpr),
    y: Math.round(rect.top * dpr),
    width,
    height,
  };
}

function rectsEqual(a: PreviewRect | null, b: PreviewRect | null): boolean {
  if (!a || !b) return false;
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

export const NativePreviewHost: React.FC<NativePreviewHostProps> = ({
  path,
  enabled,
  compact = false,
  inLightbox = false,
  fallback = null,
  onAvailabilityChange,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const platform = useWorkbenchStore((s) => s.environment?.platform ?? null);

  // Sidebar layout dimensions & stage fly animation state
  const leftSidebarWidth = useWorkbenchStore((s) => s.settings.leftSidebarWidth);
  const rightListWidth = useWorkbenchStore((s) => s.settings.rightListWidth);
  const isLeftSidebarCollapsed = useWorkbenchStore((s) => s.settings.isLeftSidebarCollapsed);
  const isRightListCollapsed = useWorkbenchStore((s) => s.settings.isRightListCollapsed);
  const stageFlyState = useWorkbenchStore((s) => s.stageFlyState);
  const toast = useWorkbenchStore((s) => s.toast);

  // Modal / overlay safety guards: Win32 child HWNDs render above WebView2, so we MUST detach
  // immediately whenever ANY React modal, popover, sheet, lightbox, local menu, or inline rename is open.
  const isSettingsOpen = useWorkbenchStore((s) => s.isSettingsOpen);
  const isArchivePopoverOpen = useWorkbenchStore((s) => s.isArchivePopoverOpen);
  const isScopePopoverOpen = useWorkbenchStore((s) => s.isScopePopoverOpen);
  const isTypeFilterPopoverOpen = useWorkbenchStore((s) => s.isTypeFilterPopoverOpen);
  const isHelpOverlayOpen = useWorkbenchStore((s) => s.isHelpOverlayOpen);
  const isEmptyTrashSheetOpen = useWorkbenchStore((s) => s.isEmptyTrashSheetOpen);
  const isOnboardingOverlayOpen = useWorkbenchStore((s) => s.isOnboardingOverlayOpen);
  const hasCompletedOnboarding = useWorkbenchStore((s) => s.settings.hasCompletedOnboarding);
  const isScanning = useWorkbenchStore((s) => s.isScanning);
  const isPerformingBatchDiskAction = useWorkbenchStore((s) => s.isPerformingBatchDiskAction);
  const hasPendingCloudTrash = useWorkbenchStore(
    (s) => Boolean(s.pendingCloudTrashItems && s.pendingCloudTrashItems.length > 0)
  );
  const isRenamingInline = useWorkbenchStore((s) => s.isRenamingInline);
  const isRebindingKey = useWorkbenchStore((s) => s.isRebindingKey);
  const openLocalOverlayCount = useWorkbenchStore((s) => s.openLocalOverlayCount);
  const hasComparisonOverlay = useWorkbenchStore(
    (s) =>
      (!inLightbox && Boolean(s.comparisonState.lightboxItemId)) ||
      s.comparisonState.isScalePopoverOpen
  );

  const hasAnyModalOpen =
    isSettingsOpen ||
    isArchivePopoverOpen ||
    isScopePopoverOpen ||
    isTypeFilterPopoverOpen ||
    isHelpOverlayOpen ||
    isEmptyTrashSheetOpen ||
    isOnboardingOverlayOpen ||
    !hasCompletedOnboarding ||
    isScanning ||
    isPerformingBatchDiskAction ||
    hasPendingCloudTrash ||
    isRenamingInline ||
    isRebindingKey ||
    openLocalOverlayCount > 0 ||
    hasComparisonOverlay;

  const isStageAnimating = stageFlyState !== "idle";

  const hasToast = Boolean(toast);

  const [isDocumentHidden, setIsDocumentHidden] = useState<boolean>(() => {
    if (typeof document === "undefined") return false;
    return document.hidden;
  });
  const [probeState, setProbeState] = useState<ProbeState | null>(null);
  const [attachState, setAttachState] = useState<AttachState>("attaching");
  const [layoutRetryNonce, setLayoutRetryNonce] = useState<number>(0);

  const hostSlotRef = useRef<HTMLDivElement | null>(null);
  const attachSeqRef = useRef<number>(0);
  const attachedRef = useRef<boolean>(false);
  const lastSentRectRef = useRef<PreviewRect | null>(null);
  const resizeRafRef = useRef<number | null>(null);
  const wantAttachRef = useRef<boolean>(false);
  const hasToastRef = useRef<boolean>(hasToast);
  hasToastRef.current = hasToast;
  const onAvailabilityChangeRef = useRef(onAvailabilityChange);
  onAvailabilityChangeRef.current = onAvailabilityChange;

  const isWindowsTauri =
    isTauriRuntime() && (platform === null || platform === "windows");
  const isOverlayBlocked = hasAnyModalOpen || isDocumentHidden || isStageAnimating;
  const isHandlerReadyForPath = Boolean(
    enabled &&
      path &&
      isWindowsTauri &&
      probeState &&
      probeState.path === path &&
      probeState.available
  );
  const shouldAttachNow = isHandlerReadyForPath && !isOverlayBlocked;
  wantAttachRef.current = shouldAttachNow;

  const safeDetach = useCallback(() => {
    if (resizeRafRef.current !== null) {
      window.cancelAnimationFrame(resizeRafRef.current);
      resizeRafRef.current = null;
    }
    attachedRef.current = false;
    lastSentRectRef.current = null;
    if (isTauriRuntime()) {
      void tauriApi.detachSystemPreview().catch(() => {});
    }
  }, []);

  // Track document visibility & page lifecycle (do NOT detach on window.blur because clicking or
  // scrolling inside the Win32 IPreviewHandler child HWND moves Win32 focus away from WebView2).
  useEffect(() => {
    const onVisibility = () => {
      if (document.hidden) {
        setIsDocumentHidden(true);
        safeDetach();
      } else {
        setIsDocumentHidden(false);
      }
    };
    const onUnload = () => {
      safeDetach();
    };

    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("pagehide", onUnload);
    window.addEventListener("beforeunload", onUnload);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("pagehide", onUnload);
      window.removeEventListener("beforeunload", onUnload);
    };
  }, [safeDetach]);

  // Phase 1: Fast registry probe (debounced on rapid J/K flipping) so files without a Windows handler
  // never flash host chrome and holding J/K never queues dozens of COM prevhost.exe activations.
  useEffect(() => {
    if (!enabled || !path || !isWindowsTauri) {
      setProbeState(null);
      onAvailabilityChangeRef.current?.(false);
      return;
    }

    let cancelled = false;
    const probeTimer = window.setTimeout(() => {
      void (async () => {
        try {
          const available = await tauriApi.hasSystemPreviewHandler(path);
          if (cancelled) return;
          setProbeState({ path, available });
          if (!available) {
            onAvailabilityChangeRef.current?.(false);
          }
        } catch {
          if (cancelled) return;
          setProbeState({ path, available: false });
          onAvailabilityChangeRef.current?.(false);
        }
      })();
    }, NATIVE_PROBE_DEBOUNCE_MS);

    return () => {
      cancelled = true;
      window.clearTimeout(probeTimer);
    };
  }, [enabled, path, isWindowsTauri]);

  // Phase 2: Attach / suspend / detach Win32 child HWND when host slot is mounted & unobstructed.
  useEffect(() => {
    const seq = ++attachSeqRef.current;

    if (!isHandlerReadyForPath) {
      safeDetach();
      return;
    }

    if (isOverlayBlocked) {
      safeDetach();
      setAttachState("suspended");
      return;
    }

    let cancelled = false;
    let retryRaf: number | null = null;
    setAttachState("attaching");

    const runAttach = async (attempt: number) => {
      if (cancelled || attachSeqRef.current !== seq) return;

      const rect = measurePhysicalRect(hostSlotRef.current, hasToastRef.current);
      if (!rect) {
        if (attempt < 5) {
          retryRaf = window.requestAnimationFrame(() => {
            void runAttach(attempt + 1);
          });
        } else {
          // Container has zero size (e.g. collapsed/hidden pane): stop spinning and wait for ResizeObserver
          setAttachState("suspended");
        }
        return;
      }

      try {
        const ok = await tauriApi.attachSystemPreview(path, rect);
        if (cancelled || attachSeqRef.current !== seq || !wantAttachRef.current) {
          if (!wantAttachRef.current) {
            void tauriApi.detachSystemPreview().catch(() => {});
          }
          return;
        }
        if (ok) {
          attachedRef.current = true;
          lastSentRectRef.current = rect;
          setAttachState("attached");
          onAvailabilityChangeRef.current?.(true);
        } else {
          attachedRef.current = false;
          lastSentRectRef.current = null;
          setProbeState({ path, available: false });
          onAvailabilityChangeRef.current?.(false);
        }
      } catch {
        if (cancelled || attachSeqRef.current !== seq) return;
        attachedRef.current = false;
        lastSentRectRef.current = null;
        setProbeState({ path, available: false });
        onAvailabilityChangeRef.current?.(false);
      }
    };

    retryRaf = window.requestAnimationFrame(() => {
      void runAttach(0);
    });

    return () => {
      cancelled = true;
      if (retryRaf !== null) {
        window.cancelAnimationFrame(retryRaf);
      }
      safeDetach();
    };
  }, [path, isHandlerReadyForPath, isOverlayBlocked, layoutRetryNonce, safeDetach]);

  // If suspended solely because the host slot was 0-sized (e.g. collapsed pane), re-trigger attach once it grows
  useEffect(() => {
    if (!shouldAttachNow || attachState !== "suspended") return;
    const el = hostSlotRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const obs = new ResizeObserver(() => {
      if (measurePhysicalRect(el, hasToastRef.current)) {
        setLayoutRetryNonce((n) => n + 1);
      }
    });
    obs.observe(el);
    return () => obs.disconnect();
  }, [shouldAttachNow, attachState]);

  // Synchronize child HWND bounds on ResizeObserver, window resize/scroll, and sidebar layout shifts.
  const syncBounds = useCallback(() => {
    if (!attachedRef.current || !wantAttachRef.current) return;
    if (resizeRafRef.current !== null) return;
    resizeRafRef.current = window.requestAnimationFrame(() => {
      resizeRafRef.current = null;
      if (!attachedRef.current || !wantAttachRef.current) return;
      const rect = measurePhysicalRect(hostSlotRef.current, hasToastRef.current);
      if (!rect) {
        safeDetach();
        setAttachState("suspended");
        return;
      }
      if (rectsEqual(lastSentRectRef.current, rect)) return;
      lastSentRectRef.current = rect;
      void tauriApi.resizeSystemPreview(rect).catch(() => {});
    });
  }, [safeDetach]);

  useEffect(() => {
    if (!shouldAttachNow || attachState !== "attached") return;

    const el = hostSlotRef.current;
    let observer: ResizeObserver | null = null;
    if (el && typeof ResizeObserver !== "undefined") {
      observer = new ResizeObserver(() => syncBounds());
      observer.observe(el);
    }

    window.addEventListener("resize", syncBounds);
    window.addEventListener("scroll", syncBounds, true);
    window.addEventListener("focus", syncBounds);
    syncBounds();

    // Watch PerMonitorV2 DPI scale changes (dragging window between e.g. 150% laptop & 100% monitor)
    let activeMql: MediaQueryList | null = null;
    let dprListener: (() => void) | null = null;
    const armDprWatcher = () => {
      if (activeMql && dprListener) {
        activeMql.removeEventListener("change", dprListener);
      }
      if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
      const dpr = window.devicePixelRatio || 1;
      activeMql = window.matchMedia(`(resolution: ${dpr}dppx)`);
      dprListener = () => {
        syncBounds();
        armDprWatcher();
      };
      activeMql.addEventListener("change", dprListener);
    };
    armDprWatcher();

    // Re-measure after `ck-stage-pop-in` CSS transform finishes so HWND snaps to unscaled bounds
    const settleTimer = window.setTimeout(() => {
      syncBounds();
    }, 240);

    return () => {
      window.clearTimeout(settleTimer);
      if (activeMql && dprListener) {
        activeMql.removeEventListener("change", dprListener);
      }
      observer?.disconnect();
      window.removeEventListener("resize", syncBounds);
      window.removeEventListener("scroll", syncBounds, true);
      window.removeEventListener("focus", syncBounds);
      if (resizeRafRef.current !== null) {
        window.cancelAnimationFrame(resizeRafRef.current);
        resizeRafRef.current = null;
      }
    };
  }, [shouldAttachNow, attachState, syncBounds]);

  // Re-measure when sidebars resize/collapse, toast visibility changes, or stage animation settles.
  useEffect(() => {
    if (!shouldAttachNow || attachState !== "attached") return;
    syncBounds();
    if (stageFlyState === "idle") {
      const timer = window.setTimeout(() => syncBounds(), 60);
      return () => window.clearTimeout(timer);
    }
  }, [
    shouldAttachNow,
    attachState,
    leftSidebarWidth,
    rightListWidth,
    isLeftSidebarCollapsed,
    isRightListCollapsed,
    hasToast,
    stageFlyState,
    syncBounds,
  ]);

  // When disabled, non-Windows, still probing, or no handler registered, show fallback cleanly.
  if (!isHandlerReadyForPath) {
    return <>{fallback}</>;
  }

  return (
    <div
      className={`w-full h-full flex flex-col min-h-0 ${
        compact ? "p-2 gap-1.5" : "px-4 pt-3 pb-24 gap-2"
      }`}
      style={{ background: "var(--ck-surface-container)" }}
      onMouseDown={() => window.focus()}
    >
      {/* Subtle Restrained Graphite & Cobalt status pill bar (strictly above child HWND bounds) */}
      <div className="flex items-center justify-between gap-2 shrink-0 min-h-[26px]">
        <div
          className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px] font-medium select-none"
          style={{
            background:
              attachState === "attached"
                ? "var(--ck-accent-container)"
                : "var(--ck-surface)",
            color:
              attachState === "attached"
                ? "var(--ck-on-accent-container)"
                : "var(--ck-on-surface-variant)",
            border:
              attachState === "attached"
                ? "1px solid var(--ck-accent-border)"
                : "1px solid var(--ck-outline-variant)",
          }}
        >
          {attachState === "attaching" ? (
            <Loader2 size={12} className="animate-spin shrink-0" />
          ) : (
            <Monitor size={12} className="shrink-0" />
          )}
          <span>
            {attachState === "attaching"
              ? t("preview.native_loading", lang)
              : attachState === "suspended"
                ? t("preview.native_paused_for_overlay", lang)
                : t("preview.native_windows_badge", lang)}
          </span>
        </div>
      </div>

      {/* Measured native host slot: Win32 child HWND renders strictly inside these physical bounds */}
      <div
        ref={hostSlotRef}
        className="flex-1 min-h-0 w-full relative rounded-[12px] overflow-hidden"
        style={{
          background: "var(--ck-surface)",
          border: "1px solid var(--ck-outline-variant)",
        }}
      >
        {attachState !== "attached" && (
          <div className="w-full h-full flex items-center justify-center overflow-auto">
            {fallback}
          </div>
        )}
      </div>
    </div>
  );
};
