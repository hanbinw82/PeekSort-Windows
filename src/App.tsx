import React, { useEffect, useState, useSyncExternalStore } from "react";
import { WindowCaptionButtons } from "./components/WindowTitleBar";
import { PeekSortErrorBoundary } from "./components/ErrorBoundary";
import { MainWorkbenchView } from "./views/MainWorkbenchView";
import { OnboardingWelcomeView } from "./views/OnboardingWelcomeView";
import { SettingsModalView } from "./views/SettingsModalView";
import { ArchiveMillerPopoverView } from "./views/ArchiveMillerPopoverView";
import { OverlaysView } from "./views/OverlaysView";
import { buildSliceTabs, useWorkbenchStore } from "./store/workbenchStore";
import { getDisplayKey, routeKeyboardEvent } from "./keyboard/router";
import {
  ensureLanguageLoaded,
  getLocaleVersion,
  resolveLanguage,
  subscribeLocaleChange,
} from "./i18n";

export const App: React.FC = () => {
  const bootstrap = useWorkbenchStore((s) => s.bootstrap);
  const refreshEnvironment = useWorkbenchStore((s) => s.refreshEnvironment);
  const initialized = useWorkbenchStore((s) => s.initialized);
  const appearanceMode = useWorkbenchStore((s) => s.settings.appearanceMode);
  const languageCode = useWorkbenchStore((s) => s.settings.languageCode);
  const hasCompletedOnboarding = useWorkbenchStore((s) => s.settings.hasCompletedOnboarding);
  const isOnboardingOverlayOpen = useWorkbenchStore((s) => s.isOnboardingOverlayOpen);
  const isSettingsOpen = useWorkbenchStore((s) => s.isSettingsOpen);
  const isArchivePopoverOpen = useWorkbenchStore((s) => s.isArchivePopoverOpen);

  const [systemDark, setSystemDark] = useState(
    () =>
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-color-scheme: dark)").matches
  );

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  // Refresh mounted external drives / installed apps whenever window regains focus
  useEffect(() => {
    const onFocus = () => {
      void refreshEnvironment();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refreshEnvironment]);

  // System dark-mode listener
  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const listener = (e: MediaQueryListEvent) => setSystemDark(e.matches);
    mq.addEventListener("change", listener);
    return () => mq.removeEventListener("change", listener);
  }, []);

  const isDark =
    appearanceMode === "dark" || (appearanceMode === "system" && systemDark);

  useEffect(() => {
    document.documentElement.classList.toggle("dark", isDark);
  }, [isDark]);

  // Subscribe to dynamic locale chunk loads & external overlay updates
  useSyncExternalStore(subscribeLocaleChange, getLocaleVersion, getLocaleVersion);

  // Sync <html lang> with active UI language and lazily load its sharded locale pack
  useEffect(() => {
    document.documentElement.lang = resolveLanguage(languageCode);
    void ensureLanguageLoaded(languageCode);
  }, [languageCode]);

  // Global top-level capture-phase keyboard router (1:1 macOS KeyboardRouter.swift)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      const s = useWorkbenchStore.getState();
      const activeEl = document.activeElement as HTMLElement | null;
      const isInputFocused =
        s.isSearchFocused ||
        s.isRenamingInline ||
        activeEl?.tagName === "INPUT" ||
        activeEl?.tagName === "TEXTAREA" ||
        activeEl?.tagName === "SELECT" ||
        activeEl?.isContentEditable === true;

      const isModalOpen =
        s.isSettingsOpen ||
        s.isEmptyTrashSheetOpen ||
        s.isHelpOverlayOpen ||
        s.isScopePopoverOpen ||
        s.isTypeFilterPopoverOpen ||
        s.comparisonState.isScalePopoverOpen ||
        Boolean(s.comparisonState.lightboxItemId) ||
        Boolean(s.pendingCloudTrashItems) ||
        s.openLocalOverlayCount > 0;

      const isConfirmSheetOpen = Boolean(
        s.isEmptyTrashSheetOpen || (s.pendingCloudTrashItems && s.pendingCloudTrashItems.length > 0)
      );
      const isButtonFocused =
        activeEl?.tagName === "BUTTON" ||
        activeEl?.getAttribute("role") === "button" ||
        activeEl?.tagName === "INPUT";

      const cmd = routeKeyboardEvent(e, {
        isOnboardingOpen: !s.settings.hasCompletedOnboarding || s.isOnboardingOverlayOpen,
        isArchivePopoverOpen: s.isArchivePopoverOpen,
        isModalSheetOpen: isModalOpen,
        isConfirmSheetOpen,
        isHelpOverlayOpen: s.isHelpOverlayOpen,
        isButtonFocused,
        isTextInputFocused: isInputFocused,
        isComparisonMode: s.activePool.kind === "comparison",
        isRebindingKey: s.isRebindingKey,
        keyBindings: s.settings.keyBindings,
      });

      if (!cmd) return;
      // Let Archive Popover search / new-folder inputs handle Esc locally first (clear search / cancel new folder)
      if (
        cmd.type === "dismissOverlay" &&
        s.isArchivePopoverOpen &&
        activeEl?.tagName === "INPUT"
      ) {
        return;
      }
      e.preventDefault();
      e.stopPropagation();

      switch (cmd.type) {
        case "switchSliceIndex": {
          const tabs = buildSliceTabs(s.items, s.settings);
          if (cmd.index < tabs.length) {
            s.setActivePool({ kind: "slice", sliceIndex: cmd.index });
          }
          break;
        }
        case "nextFile":
          if (s.activePool.kind === "comparison") {
            s.stepFocusedComparisonItem(1);
          } else {
            s.stepSelection(1, false, e.repeat);
          }
          break;
        case "previousFile":
          if (s.activePool.kind === "comparison") {
            s.stepFocusedComparisonItem(-1);
          } else {
            s.stepSelection(-1, false, e.repeat);
          }
          break;
        case "selectNextExtend":
          s.stepSelection(1, true, e.repeat);
          break;
        case "selectPreviousExtend":
          s.stepSelection(-1, true, e.repeat);
          break;
        case "selectAllVisible":
          s.selectAllVisible();
          break;
        case "cycleStageTabPrevious":
          if (s.activePool.kind === "comparison" && s.comparisonState.syncPdfPage) {
            s.stepComparisonSharedPdfPage(-1);
          } else {
            s.emitStageSignal("prev");
          }
          break;
        case "cycleStageTabNext":
          if (s.activePool.kind === "comparison" && s.comparisonState.syncPdfPage) {
            s.stepComparisonSharedPdfPage(1);
          } else {
            s.emitStageSignal("next");
          }
          break;
        case "cycleStageTabPreviousFast":
          if (s.activePool.kind === "comparison" && s.comparisonState.syncPdfPage) {
            s.stepComparisonSharedPdfPage(-5);
          } else {
            s.emitStageSignal("prevFast");
          }
          break;
        case "cycleStageTabNextFast":
          if (s.activePool.kind === "comparison" && s.comparisonState.syncPdfPage) {
            s.stepComparisonSharedPdfPage(5);
          } else {
            s.emitStageSignal("nextFast");
          }
          break;
        case "toggleStagePrimaryAction":
          s.emitStageSignal("primary");
          break;
        case "zoomIn":
          if (s.activePool.kind === "comparison") {
            s.adjustComparisonScale(0.15);
          } else {
            s.emitStageSignal("zoomIn");
          }
          break;
        case "zoomOut":
          if (s.activePool.kind === "comparison") {
            s.adjustComparisonScale(-0.15);
          } else {
            s.emitStageSignal("zoomOut");
          }
          break;
        case "resetZoom":
          if (s.activePool.kind === "comparison") {
            s.resetComparisonSizes();
          } else {
            s.emitStageSignal("resetZoom");
          }
          break;
        case "trashCurrent":
          s.flashDockKey(getDisplayKey(s.settings.keyBindings, "trashCurrent"));
          void s.trashSelectedOrCurrent();
          break;
        case "openArchivePicker":
          if (s.activePool.kind !== "trash") {
            s.flashDockKey(getDisplayKey(s.settings.keyBindings, "openArchivePicker"));
            s.setArchivePopoverOpen(true);
          }
          break;
        case "repeatLastArchive":
          if (s.activePool.kind !== "trash") {
            void s.repeatLastArchive();
          }
          break;
        case "undoAtomic":
          s.flashDockKey(getDisplayKey(s.settings.keyBindings, "undoAtomic"));
          void s.undoLast();
          break;
        case "archiveMoveUp":
          s.emitArchiveSignal("up");
          break;
        case "archiveMoveDown":
          s.emitArchiveSignal("down");
          break;
        case "archiveMoveParent":
          s.emitArchiveSignal("parent");
          break;
        case "archiveMoveChild":
          s.emitArchiveSignal("child");
          break;
        case "archiveNewFolder":
          s.emitArchiveSignal("newFolder");
          break;
        case "archiveFocusSearch":
          s.emitArchiveSignal("focusSearch");
          break;
        case "archiveQuickSlot":
          s.emitArchiveSignal("quickSlot", cmd.slot);
          break;
        case "renameCurrent":
          if (s.activeItemId && s.activePool.kind !== "trash" && s.activePool.kind !== "comparison") {
            s.setRenamingInline(true);
          }
          break;
        case "copyFilesToClipboard":
          void s.copySelectedPaths();
          break;
        case "evictCloudDownload":
          void s.evictActiveCloudFile();
          break;
        case "comparisonPrevGroup":
          s.stepComparisonGroup(-1);
          break;
        case "comparisonNextGroup":
          s.stepComparisonGroup(1);
          break;
        case "comparisonToggleKeep": {
          const targetId = s.comparisonState.focusedItemId ?? s.activeItemId;
          if (s.activeComparisonGroupId && targetId) {
            s.toggleComparisonKeep(s.activeComparisonGroupId, targetId);
          }
          break;
        }
        case "comparisonCommitSplit":
          void s.commitComparisonGroupSplit();
          break;
        case "onboardingTrashDemo":
          s.onboardingDemoAction("trash");
          break;
        case "onboardingMoveDemo":
          s.onboardingDemoAction("move");
          break;
        case "onboardingUndoDemo":
          s.onboardingDemoAction("undo");
          break;
        case "onboardingNextSample":
          s.onboardingDemoAction("next");
          break;
        case "onboardingEnterApp":
          if (s.settings.hasCompletedOnboarding) {
            s.closeOnboardingOverlay();
          } else {
            void s.completeOnboarding();
          }
          break;
        case "triggerFullDiskScan":
          void s.triggerFullDiskScan();
          break;
        case "triggerRescan":
          void s.triggerScan();
          break;
        case "focusFilter":
          s.requestSearchFocus();
          break;
        case "openFolderPicker":
          void s.pickCustomFolders();
          break;
        case "openSettings":
          s.setSettingsOpen(true);
          break;
        case "toggleRightList":
          void s.updateSettings({ isRightListCollapsed: !s.settings.isRightListCollapsed });
          break;
        case "toggleHelpOverlay":
          s.setHelpOverlayOpen(!s.isHelpOverlayOpen);
          break;
        case "confirmOverlay":
          if (s.isArchivePopoverOpen) {
            s.emitArchiveSignal("confirm");
          } else if (s.pendingCloudTrashItems && s.pendingCloudTrashItems.length > 0) {
            void s.confirmCloudTrash(s.dontWarnCloudChecked);
          } else if (s.isEmptyTrashSheetOpen) {
            void s.emptyPeekSortTrash();
          } else if (s.isHelpOverlayOpen) {
            s.setHelpOverlayOpen(false);
          }
          break;
        case "dismissOverlay":
          s.dismissTopOverlay();
          break;
        default:
          break;
      }
    };

    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => window.removeEventListener("keydown", onKeyDown, { capture: true });
  }, []);

  if (!initialized) {
    return (
      <div
        className="w-full h-full flex items-center justify-center text-[13px]"
        style={{ background: "var(--ck-surface-container)", color: "var(--ck-on-surface-muted)" }}
      >
        PeekSort…
      </div>
    );
  }

  return (
    <div className="w-full h-full flex flex-col overflow-hidden relative">
      {/* Keep flush Win11 caption buttons outside the inner workbench boundary so minimize/maximize/close always work */}
      <PeekSortErrorBoundary compact>
        <WindowCaptionButtons />
      </PeekSortErrorBoundary>

      <div className="flex-1 min-h-0 flex overflow-hidden relative">
        <PeekSortErrorBoundary>
          <MainWorkbenchView isDark={isDark} />
        </PeekSortErrorBoundary>
      </div>

      {(!hasCompletedOnboarding || isOnboardingOverlayOpen) && (
        <PeekSortErrorBoundary resetKey={isOnboardingOverlayOpen}>
          <OnboardingWelcomeView isDark={isDark} />
        </PeekSortErrorBoundary>
      )}
      <PeekSortErrorBoundary
        resetKey={isArchivePopoverOpen}
        onRecover={() => useWorkbenchStore.getState().setArchivePopoverOpen(false)}
      >
        <ArchiveMillerPopoverView />
      </PeekSortErrorBoundary>
      <PeekSortErrorBoundary
        resetKey={isSettingsOpen}
        onRecover={() => useWorkbenchStore.getState().setSettingsOpen(false)}
      >
        <SettingsModalView />
      </PeekSortErrorBoundary>
      <PeekSortErrorBoundary compact>
        <OverlaysView />
      </PeekSortErrorBoundary>
    </div>
  );
};
