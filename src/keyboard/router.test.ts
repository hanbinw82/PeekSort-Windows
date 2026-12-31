import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_KEY_MAP,
  getActionKey,
  miniKeyboardRowsForLayout,
  rebindAction,
  routeKeyboardEvent,
  type KeyboardRouterContext,
} from "./router";
import { formatBytes, localizeBackendError, preloadAllLanguages, t, tf } from "../i18n";
import { useWorkbenchStore } from "../store/workbenchStore";

function makeKeyEvent(init: Partial<KeyboardEvent>): KeyboardEvent {
  return {
    key: "",
    code: "",
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    altKey: false,
    ...init,
  } as KeyboardEvent;
}

const baseCtx: KeyboardRouterContext = {
  isOnboardingOpen: false,
  isArchivePopoverOpen: false,
  isModalSheetOpen: false,
  isTextInputFocused: false,
  isComparisonMode: false,
  isRebindingKey: false,
  keyBindings: { map: { ...DEFAULT_KEY_MAP } },
};

describe("KeyboardRouter & IME / AZERTY Immunity", () => {
  it("handles Japanese/Korean IME Process events via hardware scan code", () => {
    const cmd = routeKeyboardEvent(
      makeKeyEvent({ key: "Process", code: "KeyD" }),
      baseCtx
    );
    expect(cmd).toEqual({ type: "trashCurrent" });

    const cmdMove = routeKeyboardEvent(
      makeKeyEvent({ key: "Process", code: "KeyM" }),
      baseCtx
    );
    expect(cmdMove).toEqual({ type: "openArchivePicker" });
  });

  it("handles French AZERTY unshifted top-row digits including Digit6 ('-')", () => {
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "-", code: "Digit6" }), baseCtx)
    ).toEqual({ type: "switchSliceIndex", index: 6 });

    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "é", code: "Digit2" }), baseCtx)
    ).toEqual({ type: "switchSliceIndex", index: 2 });
  });

  it("supports F2 and Ctrl+E rename, Shift+M repeat archive, Ctrl+Shift+E cloud evict", () => {
    expect(routeKeyboardEvent(makeKeyEvent({ key: "F2", code: "F2" }), baseCtx)).toEqual({
      type: "renameCurrent",
    });
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "e", code: "KeyE", ctrlKey: true }), baseCtx)
    ).toEqual({ type: "renameCurrent" });
    expect(
      routeKeyboardEvent(
        makeKeyEvent({ key: "E", code: "KeyE", ctrlKey: true, shiftKey: true }),
        baseCtx
      )
    ).toEqual({ type: "evictCloudDownload" });
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "M", code: "KeyM", shiftKey: true }), baseCtx)
    ).toEqual({ type: "repeatLastArchive" });
  });

  it("toggles archive popover closed on M and allows ArrowUp/Down in archive search input", () => {
    const archiveCtx = { ...baseCtx, isArchivePopoverOpen: true };
    expect(routeKeyboardEvent(makeKeyEvent({ key: "m", code: "KeyM" }), archiveCtx)).toEqual({
      type: "dismissOverlay",
    });
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "ArrowDown", code: "ArrowDown" }), {
        ...archiveCtx,
        isTextInputFocused: true,
      })
    ).toEqual({ type: "archiveMoveDown" });
  });

  it("blocks everything when isRebindingKey is true and blocks ? inside modals", () => {
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "Escape", code: "Escape" }), {
        ...baseCtx,
        isRebindingKey: true,
      })
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "?", code: "Slash", shiftKey: true }), {
        ...baseCtx,
        isModalSheetOpen: true,
      })
    ).toBeNull();
  });

  it("swaps conflicting keys automatically on rebind and provides 4-row mini keyboard", () => {
    const updated = rebindAction({ map: { ...DEFAULT_KEY_MAP } }, "trashCurrent", "m");
    expect(getActionKey(updated, "trashCurrent")).toBe("m");
    expect(getActionKey(updated, "openArchivePicker")).toBe("d");
    expect(miniKeyboardRowsForLayout("ansiQWERTY")).toHaveLength(4);
    expect(miniKeyboardRowsForLayout("isoAZERTY")[1][0]).toBe("A");
  });

  it("routes 0-9 slices and respects text input focus guard", () => {
    expect(routeKeyboardEvent(makeKeyEvent({ key: "3", code: "Digit3" }), baseCtx)).toEqual({
      type: "switchSliceIndex",
      index: 3,
    });
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "d", code: "KeyD" }), {
        ...baseCtx,
        isTextInputFocused: true,
      })
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "Escape", code: "Escape" }), {
        ...baseCtx,
        isTextInputFocused: true,
      })
    ).toEqual({ type: "dismissOverlay" });
  });

  it("distinguishes Ctrl+Shift+A (Full Disk Scan) from Ctrl+A (Select All)", () => {
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "A", code: "KeyA", ctrlKey: true, shiftKey: true }), baseCtx)
    ).toEqual({ type: "triggerFullDiskScan" });
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "a", code: "KeyA", ctrlKey: true }), baseCtx)
    ).toEqual({ type: "selectAllVisible" });
  });

  it("blocks Escape and shortcuts during active IME composition (isComposing / keyCode 229)", () => {
    expect(
      routeKeyboardEvent(
        makeKeyEvent({ key: "Escape", code: "Escape", isComposing: true }),
        baseCtx
      )
    ).toBeNull();
    expect(
      routeKeyboardEvent(
        makeKeyEvent({ key: "d", code: "KeyD", isComposing: true }),
        baseCtx
      )
    ).toBeNull();
    expect(
      routeKeyboardEvent(
        makeKeyEvent({ key: "Escape", code: "Escape", keyCode: 229 }),
        { ...baseCtx, isModalSheetOpen: true }
      )
    ).toBeNull();
    expect(
      routeKeyboardEvent(
        makeKeyEvent({ key: "Process", code: "KeyM", keyCode: 229 }),
        baseCtx
      )
    ).toBeNull();
  });

  it("blocks Ctrl+Z/Ctrl+R/Ctrl+O/Ctrl+Shift+A/Ctrl+, and onboarding keys when modal or archive popover is open", () => {
    const modalOverOnboarding: KeyboardRouterContext = {
      ...baseCtx,
      isModalSheetOpen: true,
      isOnboardingOpen: true,
    };
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "z", code: "KeyZ", ctrlKey: true }), modalOverOnboarding)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "r", code: "KeyR", ctrlKey: true }), modalOverOnboarding)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "o", code: "KeyO", ctrlKey: true }), modalOverOnboarding)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "A", code: "KeyA", ctrlKey: true, shiftKey: true }), modalOverOnboarding)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: ",", code: "Comma", ctrlKey: true }), modalOverOnboarding)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: " ", code: "Space" }), modalOverOnboarding)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "d", code: "KeyD" }), modalOverOnboarding)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "Escape", code: "Escape" }), modalOverOnboarding)
    ).toEqual({ type: "dismissOverlay" });

    const archiveCtx: KeyboardRouterContext = {
      ...baseCtx,
      isArchivePopoverOpen: true,
    };
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "z", code: "KeyZ", ctrlKey: true }), archiveCtx)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "r", code: "KeyR", ctrlKey: true }), archiveCtx)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "o", code: "KeyO", ctrlKey: true }), archiveCtx)
    ).toBeNull();
  });

  it("gates confirmOverlay on Enter in modals to isConfirmSheetOpen && !isButtonFocused", () => {
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "Enter", code: "Enter" }), {
        ...baseCtx,
        isModalSheetOpen: true,
        isConfirmSheetOpen: true,
        isButtonFocused: true,
      })
    ).toBeNull();

    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "Enter", code: "Enter" }), {
        ...baseCtx,
        isModalSheetOpen: true,
        isConfirmSheetOpen: true,
        isButtonFocused: false,
      })
    ).toEqual({ type: "confirmOverlay" });

    // Non-confirm modals (e.g. Settings / Paywall) let Enter pass through naturally
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "Enter", code: "Enter" }), {
        ...baseCtx,
        isModalSheetOpen: true,
        isConfirmSheetOpen: false,
        isButtonFocused: false,
      })
    ).toBeNull();
  });

  it("toggles Help Overlay closed on ? when isHelpOverlayOpen is true", () => {
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "?", code: "Slash", shiftKey: true }), {
        ...baseCtx,
        isModalSheetOpen: true,
        isHelpOverlayOpen: true,
      })
    ).toEqual({ type: "toggleHelpOverlay" });
  });

  it("triggers repeatLastArchive on Shift+/ when openArchivePicker is rebound to /", () => {
    const rebound = rebindAction({ map: { ...DEFAULT_KEY_MAP } }, "openArchivePicker", "/");
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "?", code: "Slash", shiftKey: true }), {
        ...baseCtx,
        keyBindings: rebound,
      })
    ).toEqual({ type: "repeatLastArchive" });
  });

  it("blocks OS key-repeat for destructive/toggle commands while keeping J/K/arrows/zoom repeatable", () => {
    // Blocked on repeat
    expect(routeKeyboardEvent(makeKeyEvent({ key: "d", code: "KeyD", repeat: true }), baseCtx)).toBeNull();
    expect(routeKeyboardEvent(makeKeyEvent({ key: "Delete", code: "Delete", repeat: true }), baseCtx)).toBeNull();
    expect(routeKeyboardEvent(makeKeyEvent({ key: "Backspace", code: "Backspace", repeat: true }), baseCtx)).toBeNull();
    expect(routeKeyboardEvent(makeKeyEvent({ key: "m", code: "KeyM", repeat: true }), baseCtx)).toBeNull();
    expect(routeKeyboardEvent(makeKeyEvent({ key: "M", code: "KeyM", shiftKey: true, repeat: true }), baseCtx)).toBeNull();
    expect(routeKeyboardEvent(makeKeyEvent({ key: "z", code: "KeyZ", repeat: true }), baseCtx)).toBeNull();
    expect(routeKeyboardEvent(makeKeyEvent({ key: "z", code: "KeyZ", ctrlKey: true, repeat: true }), baseCtx)).toBeNull();
    expect(routeKeyboardEvent(makeKeyEvent({ key: " ", code: "Space", repeat: true }), baseCtx)).toBeNull();
    expect(routeKeyboardEvent(makeKeyEvent({ key: "F2", code: "F2", repeat: true }), baseCtx)).toBeNull();
    expect(routeKeyboardEvent(makeKeyEvent({ key: "r", code: "KeyR", ctrlKey: true, repeat: true }), baseCtx)).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "Enter", code: "Enter", repeat: true }), {
        ...baseCtx,
        isComparisonMode: true,
      })
    ).toBeNull();

    // Allowed on repeat
    expect(routeKeyboardEvent(makeKeyEvent({ key: "j", code: "KeyJ", repeat: true }), baseCtx)).toEqual({
      type: "nextFile",
    });
    expect(routeKeyboardEvent(makeKeyEvent({ key: "k", code: "KeyK", repeat: true }), baseCtx)).toEqual({
      type: "previousFile",
    });
    expect(routeKeyboardEvent(makeKeyEvent({ key: "ArrowDown", code: "ArrowDown", repeat: true }), baseCtx)).toEqual({
      type: "nextFile",
    });
    expect(routeKeyboardEvent(makeKeyEvent({ key: "ArrowUp", code: "ArrowUp", shiftKey: true, repeat: true }), baseCtx)).toEqual({
      type: "selectPreviousExtend",
    });
    expect(routeKeyboardEvent(makeKeyEvent({ key: "ArrowRight", code: "ArrowRight", repeat: true }), baseCtx)).toEqual({
      type: "cycleStageTabNext",
    });
    expect(routeKeyboardEvent(makeKeyEvent({ key: "=", code: "Equal", ctrlKey: true, repeat: true }), baseCtx)).toEqual({
      type: "zoomIn",
    });
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "ArrowDown", code: "ArrowDown", repeat: true }), {
        ...baseCtx,
        isArchivePopoverOpen: true,
      })
    ).toEqual({ type: "archiveMoveDown" });
  });

  it("ignores Windows AltGr (Ctrl+Alt) chords and supports Ctrl+Numpad zoom", () => {
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "e", code: "KeyE", ctrlKey: true, altKey: true }), baseCtx)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "z", code: "KeyZ", ctrlKey: true, altKey: true }), baseCtx)
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "+", code: "NumpadAdd", ctrlKey: true }), baseCtx)
    ).toEqual({ type: "zoomIn" });
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "-", code: "NumpadSubtract", ctrlKey: true }), baseCtx)
    ).toEqual({ type: "zoomOut" });
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "0", code: "Numpad0", ctrlKey: true }), baseCtx)
    ).toEqual({ type: "resetZoom" });
  });

  it("lets Enter pass through to focused search input even in comparison mode and preserves IME composition", () => {
    const focusedSearchCtx: KeyboardRouterContext = {
      ...baseCtx,
      isTextInputFocused: true,
      isComparisonMode: true,
    };
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "Enter", code: "Enter" }), focusedSearchCtx)
    ).toBeNull();
    expect(
      routeKeyboardEvent(
        makeKeyEvent({ key: "Escape", code: "Escape", isComposing: true }),
        focusedSearchCtx
      )
    ).toBeNull();
    expect(
      routeKeyboardEvent(
        makeKeyEvent({ key: "Escape", code: "Escape", keyCode: 229 }),
        focusedSearchCtx
      )
    ).toBeNull();
    expect(
      routeKeyboardEvent(makeKeyEvent({ key: "Escape", code: "Escape" }), focusedSearchCtx)
    ).toEqual({ type: "dismissOverlay" });
  });
});

describe("Search Input Quick Blur via dismissTopOverlay", () => {
  const originalDocument = globalThis.document;

  afterEach(() => {
    if (originalDocument === undefined) {
      delete (globalThis as { document?: Document }).document;
    } else {
      Object.defineProperty(globalThis, "document", {
        value: originalDocument,
        configurable: true,
        writable: true,
      });
    }
    useWorkbenchStore.setState({
      isSearchFocused: false,
      searchQuery: "",
      searchBlurSeq: 0,
      extensionFilters: [],
      extensionFilter: null,
      screenshotOnlyFilter: false,
      tagFilter: null,
      isTypeFilterPopoverOpen: false,
      isRenamingInline: false,
      isArchivePopoverOpen: false,
      openLocalOverlayCount: 0,
    });
  });

  function mockFocusedSearchInput() {
    const blur = vi.fn();
    const fakeInput = {
      tagName: "INPUT",
      getAttribute: (name: string) =>
        name === "data-peeksort-search-input" ? "true" : null,
      blur,
    };
    Object.defineProperty(globalThis, "document", {
      value: { activeElement: fakeInput },
      configurable: true,
      writable: true,
    });
    return { blur, fakeInput };
  }

  it("blurs empty focused search input on Esc without clearing extension/screenshot/tag filters, then clears filters on second Esc", () => {
    const { blur } = mockFocusedSearchInput();
    useWorkbenchStore.setState({
      isSearchFocused: true,
      searchQuery: "",
      searchBlurSeq: 0,
      extensionFilters: ["pdf"],
      extensionFilter: "pdf",
      screenshotOnlyFilter: true,
      tagFilter: "Red",
    });

    // 1st Esc: blur search input only, keep right-pane facet filters intact
    useWorkbenchStore.getState().dismissTopOverlay();
    let s = useWorkbenchStore.getState();
    expect(blur).toHaveBeenCalledTimes(1);
    expect(s.isSearchFocused).toBe(false);
    expect(s.searchBlurSeq).toBe(1);
    expect(s.extensionFilters).toEqual(["pdf"]);
    expect(s.screenshotOnlyFilter).toBe(true);
    expect(s.tagFilter).toBe("Red");

    // Simulate DOM focus leaving input after blur()
    Object.defineProperty(globalThis, "document", {
      value: { activeElement: null },
      configurable: true,
      writable: true,
    });

    // 2nd Esc: now unfocused, clears all right filters
    useWorkbenchStore.getState().dismissTopOverlay();
    s = useWorkbenchStore.getState();
    expect(s.extensionFilters).toEqual([]);
    expect(s.screenshotOnlyFilter).toBe(false);
    expect(s.tagFilter).toBeNull();
  });

  it("clears searchQuery and blurs non-empty focused search input on Esc without clearing other filters", () => {
    const { blur } = mockFocusedSearchInput();
    useWorkbenchStore.setState({
      isSearchFocused: true,
      searchQuery: "invoice",
      searchBlurSeq: 0,
      extensionFilters: ["png"],
      extensionFilter: "png",
      screenshotOnlyFilter: true,
      tagFilter: "Blue",
    });

    useWorkbenchStore.getState().dismissTopOverlay();
    const s = useWorkbenchStore.getState();
    expect(blur).toHaveBeenCalledTimes(1);
    expect(s.searchQuery).toBe("");
    expect(s.isSearchFocused).toBe(false);
    expect(s.searchBlurSeq).toBe(1);
    expect(s.extensionFilters).toEqual(["png"]);
    expect(s.screenshotOnlyFilter).toBe(true);
    expect(s.tagFilter).toBe("Blue");
  });

  it("blurs focused DOM search input even if isSearchFocused flag was out of sync", () => {
    const { blur } = mockFocusedSearchInput();
    useWorkbenchStore.setState({
      isSearchFocused: false,
      searchQuery: "draft",
      extensionFilters: ["docx"],
      extensionFilter: "docx",
    });

    useWorkbenchStore.getState().dismissTopOverlay();
    const s = useWorkbenchStore.getState();
    expect(blur).toHaveBeenCalledTimes(1);
    expect(s.searchQuery).toBe("");
    expect(s.isSearchFocused).toBe(false);
    expect(s.extensionFilters).toEqual(["docx"]);
  });

  it("dismisses higher-priority popovers/rename/archive before touching focused search input", () => {
    const { blur } = mockFocusedSearchInput();
    useWorkbenchStore.setState({
      isSearchFocused: true,
      searchQuery: "keep-me",
      isTypeFilterPopoverOpen: true,
    });

    useWorkbenchStore.getState().dismissTopOverlay();
    const s = useWorkbenchStore.getState();
    expect(s.isTypeFilterPopoverOpen).toBe(false);
    expect(s.isSearchFocused).toBe(true);
    expect(s.searchQuery).toBe("keep-me");
    expect(blur).not.toHaveBeenCalled();
  });
});

describe("7-Language i18n, Formatting & Windows Terminology", () => {
  beforeAll(async () => {
    await preloadAllLanguages();
  });

  it("resolves all 7 overseas languages and Windows terms cleanly", () => {
    expect(t("action.reveal_finder", "en")).toBe("Show in Explorer");
    expect(t("action.reveal_finder", "ja")).toBe("エクスプローラーで表示");
    expect(t("action.reveal_finder", "ko")).toBe("탐색기에서 보기");
    expect(t("action.reveal_finder", "de")).toBe("Im Explorer zeigen");
    expect(t("action.reveal_finder", "fr")).toBe("Afficher dans l'Explorateur");
    expect(t("action.reveal_finder", "zh-Hant")).toBe("在檔案總管中顯示");
    expect(t("action.reveal_finder", "zh-Hans")).toBe("在资源管理器中定位");
    expect(tf("win.empty_trash_confirm", [5], "en")).toBe("Permanently delete these 5 items?");
    expect(formatBytes(1024 * 1024 * 12.5)).toBe("12.5 MB");
    expect(localizeBackendError("LOCKED_BY:WINWORD.EXE", "en")).toContain("WINWORD.EXE");
    expect(localizeBackendError("ERR:INVALID_FILENAME", "en")).not.toBe("ERR:INVALID_FILENAME");
  });
});
