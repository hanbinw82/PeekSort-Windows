import type {
  KeyBindingConfig,
  KeyboardLayoutKind,
  RebindableAction,
} from "../types/peeksort";

export const REBINDABLE_ACTIONS: RebindableAction[] = [
  "trashCurrent",
  "openArchivePicker",
  "undoAtomic",
  "focusFilter",
  "nextFile",
  "previousFile",
  "cycleStageTabPrevious",
  "cycleStageTabNext",
];

export const DEFAULT_KEY_MAP: Record<RebindableAction, string> = {
  trashCurrent: "d",
  openArchivePicker: "m",
  undoAtomic: "z",
  focusFilter: "/",
  nextFile: "j",
  previousFile: "k",
  cycleStageTabPrevious: "h",
  cycleStageTabNext: "l",
};

const BINDABLE_SYMBOLS = new Set(["[", "]", "/"]);

/** 4-row mini mechanical keyboard rows matching macOS KeyboardLayoutHelper.swift */
export function miniKeyboardRowsForLayout(layout: KeyboardLayoutKind | string = "ansiQWERTY"): string[][] {
  const numRow = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
  switch (layout) {
    case "isoQWERTZ":
      return [
        numRow,
        ["Q", "W", "E", "R", "T", "Z", "U", "I", "O", "P", "[", "]"],
        ["A", "S", "D", "F", "G", "H", "J", "K", "L"],
        ["Y", "X", "C", "V", "B", "N", "M", "/"],
      ];
    case "isoAZERTY":
      return [
        numRow,
        ["A", "Z", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]"],
        ["Q", "S", "D", "F", "G", "H", "J", "K", "L", "M"],
        ["W", "X", "C", "V", "B", "N", "/"],
      ];
    case "jis":
    case "ansiQWERTY":
    default:
      return [
        numRow,
        ["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]"],
        ["A", "S", "D", "F", "G", "H", "J", "K", "L"],
        ["Z", "X", "C", "V", "B", "N", "M", "/"],
      ];
  }
}

export function keyboardLayoutDisplayName(layout: KeyboardLayoutKind | string = "ansiQWERTY"): string {
  switch (layout) {
    case "jis":
      return "JIS (日本語)";
    case "isoQWERTZ":
      return "QWERTZ (DE / CH)";
    case "isoAZERTY":
      return "AZERTY (FR / BE)";
    case "ansiQWERTY":
    default:
      return "QWERTY (ANSI / US)";
  }
}

export function isBindableKey(raw: string): boolean {
  const s = raw.trim().toLowerCase();
  if (s.length !== 1) return false;
  return (s >= "a" && s <= "z") || BINDABLE_SYMBOLS.has(s);
}

export function getActionKey(config: KeyBindingConfig, action: RebindableAction): string {
  return (config.map[action] ?? DEFAULT_KEY_MAP[action]).toLowerCase();
}

export function getDisplayKey(config: KeyBindingConfig, action: RebindableAction): string {
  return getActionKey(config, action).toUpperCase();
}

export function rebindAction(
  config: KeyBindingConfig,
  action: RebindableAction,
  rawKey: string
): KeyBindingConfig {
  const candidate = rawKey.trim().toLowerCase();
  if (!isBindableKey(candidate)) return config;
  const nextMap = { ...config.map };
  const oldKey = getActionKey(config, action);
  if (oldKey === candidate) return config;

  // Automatic conflict swap (1:1 with KeyboardRouter.swift)
  for (const act of REBINDABLE_ACTIONS) {
    if (getActionKey(config, act) === candidate) {
      nextMap[act] = oldKey;
      break;
    }
  }
  nextMap[action] = candidate;
  return { map: nextMap };
}

export function findActionForKey(
  config: KeyBindingConfig,
  lowerKey: string
): RebindableAction | null {
  for (const act of REBINDABLE_ACTIONS) {
    if (getActionKey(config, act) === lowerKey) {
      return act;
    }
  }
  return null;
}

/**
 * Hardware top-row digit detector (1:1 with KeyboardLayoutHelper.hardwareDigit).
 * Fixes French AZERTY unshifted top-row keys (`& é " ' ( - è _ ç à` -> 1..0) where `-` would otherwise parse as Minus!
 */
export function resolveHardwareDigit(e: KeyboardEvent): number | null {
  const code = e.code || "";
  if (code.startsWith("Digit") && code.length === 6) {
    const n = Number(code[5]);
    if (n >= 0 && n <= 9) return n;
  }
  return null;
}

/**
 * IME-immune hardware scan-code translator (1:1 with KeyboardLayoutHelper.swift):
 * When Japanese/Korean/Chinese IME is active, `event.key` is "Process" or composed glyphs,
 * while `event.code` stays physical ("KeyD", "KeyM", "KeyZ", "Slash", "BracketLeft", etc.).
 */
export function resolveLogicalKey(e: KeyboardEvent): string {
  // Prefer clean ASCII event.key for QWERTZ / AZERTY logical letter accuracy when IME isn't blocking
  if (e.key && e.key.length === 1 && e.key !== "Process") {
    const lower = e.key.toLowerCase();
    if (
      (lower >= "a" && lower <= "z") ||
      (lower >= "0" && lower <= "9") ||
      BINDABLE_SYMBOLS.has(lower) ||
      lower === "\\" ||
      lower === "?" ||
      lower === "+" ||
      lower === "=" ||
      lower === "-" ||
      lower === ","
    ) {
      return lower;
    }
  }
  // IME-immune fallback from physical scan code
  const code = e.code || "";
  if (code.startsWith("Key") && code.length === 4) {
    return code[3].toLowerCase();
  }
  if (code.startsWith("Digit") && code.length === 6) {
    return code[5];
  }
  if (code === "Slash") return "/";
  if (code === "BracketLeft") return "[";
  if (code === "BracketRight") return "]";
  if (code === "Backslash") return "\\";
  if (code === "Equal" || code === "NumpadAdd") return "=";
  if (code === "Minus" || code === "NumpadSubtract") return "-";
  if (code === "Numpad0") return "0";
  if (code === "Comma") return ",";
  return (e.key || "").toLowerCase();
}

const REPEATABLE_COMMANDS = new Set<PeekSortCommand["type"]>([
  "nextFile",
  "previousFile",
  "selectNextExtend",
  "selectPreviousExtend",
  "cycleStageTabPrevious",
  "cycleStageTabNext",
  "cycleStageTabPreviousFast",
  "cycleStageTabNextFast",
  "archiveMoveUp",
  "archiveMoveDown",
  "comparisonPrevGroup",
  "comparisonNextGroup",
  "zoomIn",
  "zoomOut",
]);

export type PeekSortCommand =
  | { type: "switchSliceIndex"; index: number }
  | { type: "nextFile" }
  | { type: "previousFile" }
  | { type: "selectNextExtend" }
  | { type: "selectPreviousExtend" }
  | { type: "selectAllVisible" }
  | { type: "cycleStageTabPrevious" }
  | { type: "cycleStageTabNext" }
  | { type: "cycleStageTabPreviousFast" }
  | { type: "cycleStageTabNextFast" }
  | { type: "toggleStagePrimaryAction" }
  | { type: "zoomIn" }
  | { type: "zoomOut" }
  | { type: "resetZoom" }
  | { type: "trashCurrent" }
  | { type: "openArchivePicker" }
  | { type: "repeatLastArchive" }
  | { type: "undoAtomic" }
  | { type: "archiveMoveUp" }
  | { type: "archiveMoveDown" }
  | { type: "archiveMoveParent" }
  | { type: "archiveMoveChild" }
  | { type: "archiveNewFolder" }
  | { type: "archiveQuickSlot"; slot: number }
  | { type: "archiveFocusSearch" }
  | { type: "renameCurrent" }
  | { type: "copyFilesToClipboard" }
  | { type: "evictCloudDownload" }
  | { type: "comparisonPrevGroup" }
  | { type: "comparisonNextGroup" }
  | { type: "comparisonToggleKeep" }
  | { type: "comparisonCommitSplit" }
  | { type: "onboardingTrashDemo" }
  | { type: "onboardingMoveDemo" }
  | { type: "onboardingUndoDemo" }
  | { type: "onboardingNextSample" }
  | { type: "onboardingEnterApp" }
  | { type: "triggerRescan" }
  | { type: "triggerFullDiskScan" }
  | { type: "focusFilter" }
  | { type: "openFolderPicker" }
  | { type: "openSettings" }
  | { type: "toggleRightList" }
  | { type: "toggleHelpOverlay" }
  | { type: "confirmOverlay" }
  | { type: "dismissOverlay" };

export interface KeyboardRouterContext {
  isOnboardingOpen: boolean;
  isArchivePopoverOpen: boolean;
  isModalSheetOpen: boolean;
  isTextInputFocused: boolean;
  isComparisonMode: boolean;
  isRebindingKey: boolean;
  keyBindings: KeyBindingConfig;
  isConfirmSheetOpen?: boolean;
  isHelpOverlayOpen?: boolean;
  isButtonFocused?: boolean;
}

export function routeKeyboardEvent(
  e: KeyboardEvent,
  ctx: KeyboardRouterContext
): PeekSortCommand | null {
  const cmd = routeKeyboardEventRaw(e, ctx);
  if (!cmd) return null;
  // Block OS key-repeat for destructive/toggle/modal/one-shot commands so holding D/M/Z/Delete
  // never accidentally wipes multiple files or flickers popovers, while J/K/arrows/zoom repeat smoothly.
  if (e.repeat && !REPEATABLE_COMMANDS.has(cmd.type)) {
    return null;
  }
  return cmd;
}

function routeKeyboardEventRaw(
  e: KeyboardEvent,
  ctx: KeyboardRouterContext
): PeekSortCommand | null {
  // Never intercept active IME composition (including Escape to cancel candidate list)
  if (e.isComposing || e.keyCode === 229) return null;
  if (ctx.isRebindingKey) return null;

  const mod = e.ctrlKey || e.metaKey;
  const shift = e.shiftKey;
  const alt = e.altKey;
  const key = e.key;
  const logical = resolveLogicalKey(e);
  const hwDigit = resolveHardwareDigit(e);

  // Modal sheets (Settings / Paywall / Empty Trash / Help / Cloud Warning / Lightbox / Local Overlays):
  // Checked BEFORE onboarding and BEFORE system modifier shortcuts so modals are never hijacked.
  if (ctx.isModalSheetOpen) {
    if (key === "Escape") return { type: "dismissOverlay" };
    if (ctx.isTextInputFocused) return null;
    if (mod || alt) return null;
    if (ctx.isHelpOverlayOpen && (key === "?" || (shift && (logical === "/" || e.code === "Slash")))) {
      return { type: "toggleHelpOverlay" };
    }
    if (key === "Enter" && ctx.isConfirmSheetOpen && !ctx.isButtonFocused) {
      return { type: "confirmOverlay" };
    }
    return null;
  }

  // Archive Miller Popover navigation (checked BEFORE onboarding and system shortcuts)
  if (ctx.isArchivePopoverOpen) {
    if (key === "Escape") return { type: "dismissOverlay" };
    if (ctx.isTextInputFocused) {
      if (key === "ArrowUp") return { type: "archiveMoveUp" };
      if (key === "ArrowDown") return { type: "archiveMoveDown" };
      return null;
    }
    if (mod || alt) return null;
    if (key === "ArrowUp") return { type: "archiveMoveUp" };
    if (key === "ArrowDown") return { type: "archiveMoveDown" };
    if (key === "ArrowLeft") return { type: "archiveMoveParent" };
    if (key === "ArrowRight") return { type: "archiveMoveChild" };
    if (key === "Enter") return { type: "confirmOverlay" };
    if (!shift && hwDigit !== null && hwDigit >= 1 && hwDigit <= 9) {
      return { type: "archiveQuickSlot", slot: hwDigit };
    }
    if (!shift && logical >= "1" && logical <= "9") {
      return { type: "archiveQuickSlot", slot: Number(logical) };
    }
    if (logical === "/") return { type: "archiveFocusSearch" };
    if (!shift && logical === "n") return { type: "archiveNewFolder" };
    // Pressing archive key (M) again toggles the popover closed!
    if (!shift && logical === getActionKey(ctx.keyBindings, "openArchivePicker")) {
      return { type: "dismissOverlay" };
    }
    return null;
  }

  // Onboarding welcome demo mode (1:1 with KeyboardRouter.swift)
  if (ctx.isOnboardingOpen) {
    if (key === "Escape" || key === "Enter") return { type: "onboardingEnterApp" };
    if (key === "ArrowDown" || key === " " || e.code === "Space") return { type: "onboardingNextSample" };
    if (logical === "d" || key === "Backspace" || key === "Delete") {
      return { type: "onboardingTrashDemo" };
    }
    if (logical === "m") return { type: "onboardingMoveDemo" };
    if (logical === "z") return { type: "onboardingUndoDemo" };
    return null;
  }

  // Esc always dismisses overlays/inputs
  if (key === "Escape") {
    return { type: "dismissOverlay" };
  }

  // While typing in a text input, block all workbench shortcuts
  if (ctx.isTextInputFocused) {
    return null;
  }

  // System modifier shortcuts (Ctrl on Windows / Cmd on macOS)
  if (mod && !alt) {
    if (logical === "z") return { type: "undoAtomic" };
    if (logical === "o") return { type: "openFolderPicker" };
    if (logical === "r") return { type: "triggerRescan" };
    if (logical === ",") return { type: "openSettings" };
    if (logical === "\\") return { type: "toggleRightList" };
    if (logical === "=" || logical === "+") return { type: "zoomIn" };
    if (logical === "-" || logical === "_") return { type: "zoomOut" };
    if (logical === "0" || hwDigit === 0) return { type: "resetZoom" };
    if (logical === "a" && shift) return { type: "triggerFullDiskScan" };
    if (logical === "a" && !shift) return { type: "selectAllVisible" };
    if (logical === "c") return { type: "copyFilesToClipboard" };
    if (logical === "e" && shift) return { type: "evictCloudDownload" };
    if (logical === "e") return { type: "renameCurrent" };
    return null;
  }

  if (alt) return null;

  // Shift + archive key -> repeat last archive destination (handles rebound '/' via Shift+/ before Help '?')
  const archiveKey = getActionKey(ctx.keyBindings, "openArchivePicker");
  if (
    shift &&
    (logical === archiveKey || (archiveKey === "/" && (e.code === "Slash" || key === "?")))
  ) {
    return { type: "repeatLastArchive" };
  }

  // Help overlay (?)
  if (key === "?" || (shift && (logical === "/" || e.code === "Slash"))) {
    return { type: "toggleHelpOverlay" };
  }

  // 0-9 dynamic sidebar slices (hardware top-row digit check first for AZERTY support!)
  if (!shift && hwDigit !== null) {
    return { type: "switchSliceIndex", index: hwDigit };
  }
  if (!shift && logical >= "0" && logical <= "9") {
    return { type: "switchSliceIndex", index: Number(logical) };
  }

  // F2 in-place rename (Windows native muscle memory)
  if (key === "F2") return { type: "renameCurrent" };

  // Comparison stage special keys
  if (ctx.isComparisonMode) {
    if (shift && key === "ArrowUp") return { type: "comparisonPrevGroup" };
    if (shift && key === "ArrowDown") return { type: "comparisonNextGroup" };
    if (key === " " || e.code === "Space") return { type: "comparisonToggleKeep" };
    if (key === "Enter") return { type: "comparisonCommitSplit" };
  }

  // Arrow navigation & multi-select
  if (key === "ArrowDown") {
    return shift ? { type: "selectNextExtend" } : { type: "nextFile" };
  }
  if (key === "ArrowUp") {
    return shift ? { type: "selectPreviousExtend" } : { type: "previousFile" };
  }
  if (key === "ArrowLeft") {
    return shift ? { type: "cycleStageTabPreviousFast" } : { type: "cycleStageTabPrevious" };
  }
  if (key === "ArrowRight") {
    return shift ? { type: "cycleStageTabNextFast" } : { type: "cycleStageTabNext" };
  }

  // Space primary stage action
  if (key === " " || e.code === "Space") {
    return { type: "toggleStagePrimaryAction" };
  }

  // Backspace / Delete -> Trash
  if (key === "Backspace" || key === "Delete") {
    return { type: "trashCurrent" };
  }

  // 8 customizable single-key actions (D / M / Z / / / J / K / H / L)
  if (!shift) {
    const bound = findActionForKey(ctx.keyBindings, logical);
    if (bound) {
      return { type: bound };
    }
  }

  // Backslash toggles right list
  if (logical === "\\" && !shift) return { type: "toggleRightList" };

  return null;
}
