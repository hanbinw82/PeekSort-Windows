import React, { useEffect, useMemo } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Cloud,
  CloudOff,
  Keyboard,
  Trash2,
  X,
} from "lucide-react";
import { PhysicalKeycap } from "../components/DesignPrimitives";
import { buildSliceTabs, useWorkbenchStore } from "../store/workbenchStore";
import { getDisplayKey } from "../keyboard/router";
import { t, tf } from "../i18n";

const EmptyTrashConfirmSheet: React.FC = () => {
  const isOpen = useWorkbenchStore((s) => s.isEmptyTrashSheetOpen);
  if (!isOpen) return null;
  return <EmptyTrashConfirmSheetContent />;
};

const EmptyTrashConfirmSheetContent: React.FC = () => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const items = useWorkbenchStore((s) => s.items);
  const setEmptyTrashOpen = useWorkbenchStore((s) => s.setEmptyTrashSheetOpen);
  const emptyPeekSortTrash = useWorkbenchStore((s) => s.emptyPeekSortTrash);

  const trashedCount = useMemo(
    () => items.reduce((acc, i) => acc + (i.status === "trashed" ? 1 : 0), 0),
    [items]
  );

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "rgba(0,0,0,0.32)" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) setEmptyTrashOpen(false);
      }}
    >
      <div className="ck-floating-glass w-[360px] max-w-full rounded-[24px] p-6 flex flex-col items-center text-center gap-4">
        <div
          className="w-12 h-12 rounded-[16px] flex items-center justify-center"
          style={{ background: "var(--ck-danger-container)", color: "var(--ck-danger)" }}
        >
          <Trash2 size={20} />
        </div>

        <div>
          <h3 className="text-[15px] font-semibold" style={{ color: "var(--ck-on-surface)" }}>
            {tf("win.empty_trash_confirm", [trashedCount], lang)}
          </h3>
          <p
            className="mt-1.5 text-[12px] leading-relaxed"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            {t("win.empty_trash_scope", lang)}
          </p>
        </div>

        <div className="grid grid-cols-2 gap-2.5 w-full">
          <button
            type="button"
            onClick={() => setEmptyTrashOpen(false)}
            className="ck-pressable py-2 rounded-[12px] text-[12px] font-medium cursor-pointer"
            style={{
              background: "color-mix(in srgb, var(--ck-surface-container) 72%, transparent)",
              color: "var(--ck-on-surface)",
              border: "1px solid color-mix(in srgb, var(--ck-outline) 65%, transparent)",
            }}
          >
            {t("common.cancel", lang)}
          </button>
          <button
            type="button"
            onClick={() => void emptyPeekSortTrash()}
            className="ck-pressable py-2 rounded-[12px] text-[12px] font-semibold cursor-pointer"
            style={{ background: "var(--ck-danger)", color: "var(--ck-on-danger)" }}
          >
            {t("win.empty_trash_btn", lang)}
          </button>
        </div>
      </div>
    </div>
  );
};

const CloudWarningSheet: React.FC = () => {
  const pendingCloud = useWorkbenchStore((s) => s.pendingCloudTrashItems);
  const setDontWarnCloudChecked = useWorkbenchStore((s) => s.setDontWarnCloudChecked);

  useEffect(() => {
    if (!pendingCloud || pendingCloud.length === 0) {
      setDontWarnCloudChecked(false);
    }
  }, [pendingCloud, setDontWarnCloudChecked]);

  if (!pendingCloud || pendingCloud.length === 0) return null;
  return <CloudWarningSheetContent />;
};

const CloudWarningSheetContent: React.FC = () => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const pendingCloud = useWorkbenchStore((s) => s.pendingCloudTrashItems);
  const dontWarnCloudChecked = useWorkbenchStore((s) => s.dontWarnCloudChecked);
  const setDontWarnCloudChecked = useWorkbenchStore((s) => s.setDontWarnCloudChecked);
  const confirmCloudTrash = useWorkbenchStore((s) => s.confirmCloudTrash);
  const evictPendingCloudItems = useWorkbenchStore((s) => s.evictPendingCloudItems);
  const dismissTopOverlay = useWorkbenchStore((s) => s.dismissTopOverlay);

  if (!pendingCloud || pendingCloud.length === 0) return null;

  const canEvictAnyCloud = pendingCloud.some((it) => it.cloudStatus === "synced");
  const cloudProviderName =
    pendingCloud.find((i) => i.cloudStatus && i.cloudStatus !== "local")?.cloudProvider ??
    "Cloud Drive";

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "rgba(0,0,0,0.32)" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) dismissTopOverlay();
      }}
    >
      <div className="ck-opaque-modal w-[460px] max-w-full rounded-[20px] p-[22px] flex flex-col gap-4">
        <div className="flex items-start gap-3">
          <div
            className="w-10 h-10 rounded-[12px] flex items-center justify-center shrink-0"
            style={{ background: "var(--ck-warning-container)", color: "var(--ck-warning)" }}
          >
            <Cloud size={18} />
          </div>
          <div className="min-w-0">
            <h3 className="text-[15px] font-semibold" style={{ color: "var(--ck-on-surface)" }}>
              {t("cloud.warning_title", lang)}
            </h3>
            <p
              className="mt-1 text-[12px] leading-relaxed"
              style={{ color: "var(--ck-on-surface-variant)" }}
            >
              {tf("cloud.warning_body", [cloudProviderName], lang)}
            </p>
          </div>
        </div>

        <label
          className="flex items-center gap-2 text-[12px] cursor-pointer select-none"
          style={{ color: "var(--ck-on-surface-muted)" }}
        >
          <input
            type="checkbox"
            checked={dontWarnCloudChecked}
            onChange={(e) => setDontWarnCloudChecked(e.target.checked)}
            className="accent-[var(--ck-accent)]"
          />
          <span>{t("cloud.dont_warn_again", lang)}</span>
        </label>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => dismissTopOverlay()}
            className="ck-pressable px-3.5 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
            style={{
              background: "var(--ck-surface)",
              color: "var(--ck-on-surface-variant)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            {t("common.cancel", lang)}
          </button>

          <div className="flex-1" />

          {canEvictAnyCloud && (
            <button
              type="button"
              onClick={() => {
                void evictPendingCloudItems();
              }}
              className="ck-pressable inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer"
              style={{ background: "var(--ck-accent)", color: "var(--ck-on-accent)" }}
            >
              <CloudOff size={12} />
              <span>{t("action.evict_cloud", lang)}</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => void confirmCloudTrash(dontWarnCloudChecked)}
            className="ck-pressable px-3.5 py-1.5 rounded-full text-[12px] font-semibold cursor-pointer tabular-nums"
            style={{ background: "var(--ck-danger)", color: "var(--ck-on-danger)" }}
          >
            {pendingCloud.length > 1
              ? `${t("cloud.confirm_trash", lang)} (${pendingCloud.length})`
              : t("cloud.confirm_trash", lang)}
          </button>
        </div>
      </div>
    </div>
  );
};

const ShortcutHelpOverlay: React.FC = () => {
  const isHelpOpen = useWorkbenchStore((s) => s.isHelpOverlayOpen);
  if (!isHelpOpen) return null;
  return <ShortcutHelpOverlayContent />;
};

const ShortcutHelpOverlayContent: React.FC = () => {
  const settings = useWorkbenchStore((s) => s.settings);
  const items = useWorkbenchStore((s) => s.items);
  const setHelpOpen = useWorkbenchStore((s) => s.setHelpOverlayOpen);
  const setSettingsOpen = useWorkbenchStore((s) => s.setSettingsOpen);

  const lang = settings.languageCode;
  const maxSliceKey = useMemo(
    () => Math.max(0, buildSliceTabs(items, settings).length - 1),
    [items, settings]
  );

  const dKey = getDisplayKey(settings.keyBindings, "trashCurrent");
  const mKey = getDisplayKey(settings.keyBindings, "openArchivePicker");
  const zKey = getDisplayKey(settings.keyBindings, "undoAtomic");
  const nextKey = getDisplayKey(settings.keyBindings, "nextFile");
  const prevKey = getDisplayKey(settings.keyBindings, "previousFile");
  const sPrev = getDisplayKey(settings.keyBindings, "cycleStageTabPrevious");
  const sNext = getDisplayKey(settings.keyBindings, "cycleStageTabNext");
  const searchKey = getDisplayKey(settings.keyBindings, "focusFilter");

  const shortcutItems = [
    {
      key: maxSliceKey > 0 ? `0–${maxSliceKey}` : "0",
      label: t("help.switch_slice", lang),
    },
    {
      key: "↑ / ↓",
      label: `${t("action.prev_file", lang)} / ${t("action.next_file", lang)} (${prevKey}/${nextKey} · Shift)`,
    },
    {
      key: "← / →",
      label: `${t("action.stage_prev", lang)} / ${t("action.stage_next", lang)} (${sPrev}/${sNext})`,
    },
    { key: "Space", label: t("help.play_zoom_keep", lang) },
    { key: "F2 / Ctrl+E", label: t("action.rename", lang) },
    { key: "Ctrl+R", label: t("menu.rescan", lang) },
    { key: searchKey, label: t("action.search", lang) },
    { key: "\\", label: t("help.toggle_queue", lang) },
    { key: "Ctrl+± / 0", label: t("help.zoom_stage", lang) },
    { key: "Ctrl+Shift+E", label: t("action.evict_cloud", lang) },
  ];

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "rgba(0,0,0,0.32)" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) setHelpOpen(false);
      }}
    >
      <div className="ck-opaque-modal w-[488px] max-w-full rounded-[20px] p-5 flex flex-col gap-4">
        <div className="flex items-center justify-between">
          <h3 className="text-[15px] font-semibold" style={{ color: "var(--ck-on-surface)" }}>
            {t("win.shortcut_cheatsheet_title", lang)}
          </h3>
          <button
            type="button"
            onClick={() => setHelpOpen(false)}
            title={`${t("common.close", lang)} (Esc)`}
            aria-label={t("common.close", lang)}
            className="ck-pressable w-[26px] h-[26px] rounded-full flex items-center justify-center cursor-pointer"
            style={{ background: "var(--ck-surface)", color: "var(--ck-on-surface-variant)" }}
          >
            <X size={12} />
          </button>
        </div>

        <div className="flex flex-col gap-2">
          <div
            className="text-[11px] font-semibold"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            {t("help.section_core", lang)}
          </div>

          <div className="grid grid-cols-3 gap-2.5">
            <div
              className="rounded-[12px] p-[11px] flex flex-col gap-2"
              style={{
                background: "var(--ck-surface)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <PhysicalKeycap label={dKey} variant="danger" size="md" />
              <div className="min-w-0">
                <div
                  className="text-[13px] font-semibold truncate"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  {t("action.trash", lang)}
                </div>
                <div
                  className="text-[11px] truncate"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  Backspace / Del
                </div>
              </div>
            </div>

            <div
              className="rounded-[12px] p-[11px] flex flex-col gap-2"
              style={{
                background: "var(--ck-surface)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <PhysicalKeycap label={mKey} variant="accent" size="md" />
              <div className="min-w-0">
                <div
                  className="text-[13px] font-semibold truncate"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  {t("action.archive", lang)}
                </div>
                <div
                  className="text-[11px] truncate"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  {tf("help.repeat_archive", [mKey], lang)}
                </div>
              </div>
            </div>

            <div
              className="rounded-[12px] p-[11px] flex flex-col gap-2"
              style={{
                background: "var(--ck-surface)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              <PhysicalKeycap label={zKey} variant="surface" size="md" />
              <div className="min-w-0">
                <div
                  className="text-[13px] font-semibold truncate"
                  style={{ color: "var(--ck-on-surface)" }}
                >
                  {t("action.undo", lang)}
                </div>
                <div
                  className="text-[11px] truncate"
                  style={{ color: "var(--ck-on-surface-muted)" }}
                >
                  {t("help.atomic_undo", lang)}
                </div>
              </div>
            </div>
          </div>
        </div>

        <div className="h-[1px] w-full" style={{ background: "var(--ck-outline-variant)" }} />

        <div className="flex flex-col gap-2">
          <div
            className="text-[11px] font-semibold"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            {t("help.section_nav", lang)}
          </div>

          <div className="grid grid-cols-2 gap-x-3.5 gap-y-2">
            {shortcutItems.map((it) => (
              <div key={it.key} className="flex items-center gap-2 min-w-0">
                <span
                  className="font-mono-ck text-[10px] font-semibold px-1.5 py-[3px] rounded-[6px] min-w-[58px] text-center shrink-0"
                  style={{
                    background: "var(--ck-surface)",
                    color: "var(--ck-on-surface)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  {it.key}
                </span>
                <span
                  className="text-[12px] truncate"
                  style={{ color: "var(--ck-on-surface-variant)" }}
                >
                  {it.label}
                </span>
              </div>
            ))}
          </div>
        </div>

        <div className="flex items-center justify-between pt-0.5">
          <button
            type="button"
            onClick={() => {
              setHelpOpen(false);
              setSettingsOpen(true, "shortcuts");
            }}
            className="inline-flex items-center gap-1.5 text-[12px] font-medium cursor-pointer hover:underline"
            style={{ color: "var(--ck-accent)" }}
          >
            <Keyboard size={12} />
            <span>{t("help.customize_shortcuts", lang)}</span>
          </button>
        </div>
      </div>
    </div>
  );
};

const ToastBanner: React.FC = () => {
  const toast = useWorkbenchStore((s) => s.toast);
  const isArchivePopoverOpen = useWorkbenchStore((s) => s.isArchivePopoverOpen);
  if (!toast || isArchivePopoverOpen) return null;
  return <ToastBannerContent />;
};

const ToastBannerContent: React.FC = () => {
  const toast = useWorkbenchStore((s) => s.toast);
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const keyBindings = useWorkbenchStore((s) => s.settings.keyBindings);
  const isLeftCollapsed = useWorkbenchStore((s) => s.settings.isLeftSidebarCollapsed);
  const isRightCollapsed = useWorkbenchStore((s) => s.settings.isRightListCollapsed);
  const leftWidth = useWorkbenchStore((s) => s.settings.leftSidebarWidth);
  const rightWidth = useWorkbenchStore((s) => s.settings.rightListWidth);
  const undoLast = useWorkbenchStore((s) => s.undoLast);
  const setToastHovered = useWorkbenchStore((s) => s.setToastHovered);

  if (!toast) return null;

  const zKey = getDisplayKey(keyBindings, "undoAtomic");
  const leftInset = isLeftCollapsed ? 0 : leftWidth;
  const rightInset = isRightCollapsed ? 0 : rightWidth;

  return (
    <div
      className="fixed bottom-[82px] z-40 pointer-events-none flex justify-center px-4"
      style={{ left: leftInset, right: rightInset }}
    >
      <div
        onMouseEnter={() => setToastHovered(true)}
        onMouseLeave={() => setToastHovered(false)}
        className="pointer-events-auto flex items-center gap-2.5 px-4 py-[9px] rounded-full text-[12px] font-medium"
        style={{
          background: "var(--ck-pro-card-surface)",
          color: "var(--ck-on-pro-card)",
          border: "1px solid color-mix(in srgb, var(--ck-on-pro-card) 14%, transparent)",
          boxShadow: "0 8px 20px rgba(0,0,0,0.24)",
        }}
      >
        {toast.tone === "danger" ? (
          <Trash2 size={14} className="shrink-0" style={{ color: "var(--ck-danger)" }} />
        ) : toast.tone === "warning" ? (
          <AlertTriangle size={14} className="shrink-0" style={{ color: "var(--ck-warning)" }} />
        ) : (
          <CheckCircle2
            size={14}
            className="shrink-0"
            style={{
              color:
                toast.tone === "success"
                  ? "var(--ck-on-pro-card-success)"
                  : "var(--ck-on-pro-card-muted)",
            }}
          />
        )}

        <span className="max-w-[420px] truncate">{toast.text}</span>

        {toast.canUndo && (
          <button
            type="button"
            onClick={() => void undoLast()}
            className="ck-pressable inline-flex items-center gap-1.5 rounded-full cursor-pointer shrink-0"
            style={{
              padding:
                toast.tone === "danger" || toast.tone === "warning" ? "3px 8px" : "2px 5px",
              background:
                toast.tone === "danger" || toast.tone === "warning"
                  ? "rgba(255,255,255,0.14)"
                  : "transparent",
              color: "var(--ck-on-pro-card)",
            }}
          >
            <span
              className="font-mono-ck text-[11px] font-semibold px-1.5 py-[1px] rounded-[4px]"
              style={{
                background:
                  toast.tone === "danger" || toast.tone === "warning"
                    ? "rgba(255,255,255,0.28)"
                    : "rgba(255,255,255,0.18)",
              }}
            >
              {zKey}
            </span>
            <span className="text-[11px] font-semibold">{t("action.undo", lang)}</span>
          </button>
        )}
      </div>
    </div>
  );
};

export const OverlaysView: React.FC = () => (
  <>
    <EmptyTrashConfirmSheet />
    <CloudWarningSheet />
    <ShortcutHelpOverlay />
    <ToastBanner />
  </>
);
