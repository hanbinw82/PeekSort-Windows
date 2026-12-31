import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type {
  ArchiveEntryPreviewContent,
  ComparisonGroup,
  DirectoryEntry,
  EmptyTrashResult,
  EnvironmentSnapshot,
  FileItem,
  FileStatus,
  PersistedSettings,
  PersonaPreset,
  PreviewPayload,
  PreviewRect,
  RevertResult,
  ScanProgress,
  ScanRequest,
  ScanResult,
  UndoActionType,
  UndoTransaction,
  VideoFallbackResult,
  VirtualHexWindow,
  VirtualTextWindow,
} from "../types/peeksort";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function toAssetUrl(localPath: string): string {
  if (!localPath) return "";
  if (/^(https?|data|blob|file):/i.test(localPath)) {
    return localPath;
  }
  if (isTauriRuntime()) {
    try {
      return convertFileSrc(localPath);
    } catch {
      return "";
    }
  }
  const normalized = localPath.replace(/\\/g, "/");
  const isUnc = normalized.startsWith("//");
  const body = isUnc ? normalized.slice(2) : normalized;
  const encoded = body
    .split("/")
    .map((seg, idx) => {
      if (!isUnc && idx === 0 && /^[a-zA-Z]:$/.test(seg)) return seg;
      return encodeURIComponent(seg);
    })
    .join("/");
  return isUnc ? `//${encoded}` : encoded;
}

export interface TrashItemInput {
  id: string;
  path: string;
  previousStatus: FileStatus;
  sizeBytes: number;
}

export const tauriApi = {
  getLaunchArgs: () => invoke<string[]>("get_launch_args"),
  getEnvironment: () => invoke<EnvironmentSnapshot>("get_environment"),
  refreshInstalledApps: () => invoke<number>("refresh_installed_apps"),
  loadSettings: () => invoke<PersistedSettings>("load_settings"),
  saveSettings: (settingsData: PersistedSettings) =>
    invoke<void>("save_settings", { settingsData }),

  startScan: (request: ScanRequest) => invoke<ScanResult>("start_scan", { request }),
  cancelScan: () => invoke<void>("cancel_scan"),
  analyzeComparisons: (items: FileItem[]) =>
    invoke<ComparisonGroup[]>("analyze_comparisons", { items }),
  onScanProgress: (cb: (p: ScanProgress) => void): Promise<UnlistenFn> =>
    listen<ScanProgress>("peeksort://scan-progress", (e) => cb(e.payload)),

  getFilePreview: (path: string) => invoke<PreviewPayload>("get_file_preview", { path }),
  getPersonaPresets: () => invoke<PersonaPreset[]>("get_persona_presets"),
  readVirtualTextWindow: (
    path: string,
    byteOffset: number,
    maxBytes?: number,
    maxLines?: number,
    alignToLineBoundary?: boolean
  ) =>
    invoke<VirtualTextWindow>("read_virtual_text_window", {
      path,
      byteOffset,
      maxBytes: maxBytes ?? null,
      maxLines: maxLines ?? null,
      alignToLineBoundary: alignToLineBoundary ?? true,
    }),
  readVirtualTextWindowAtRatio: (
    path: string,
    ratio: number,
    maxBytes?: number,
    maxLines?: number
  ) =>
    invoke<VirtualTextWindow>("read_virtual_text_window_at_ratio", {
      path,
      ratio,
      maxBytes: maxBytes ?? null,
      maxLines: maxLines ?? null,
    }),
  readVirtualHexWindow: (
    path: string,
    byteOffset: number,
    maxBytes?: number,
    bytesPerRow?: number
  ) =>
    invoke<VirtualHexWindow>("read_virtual_hex_window", {
      path,
      byteOffset,
      maxBytes: maxBytes ?? null,
      bytesPerRow: bytesPerRow ?? null,
    }),
  getShellThumbnail: (path: string, size?: number) =>
    invoke<string | null>("get_shell_thumbnail", { path, size: size ?? null }),
  getArchiveEntryPreview: (
    archivePath: string,
    entryPath: string,
    uncompressedSize: number,
    isEncrypted: boolean,
    sessionId: string
  ) =>
    invoke<ArchiveEntryPreviewContent>("get_archive_entry_preview", {
      archivePath,
      entryPath,
      uncompressedSize,
      isEncrypted,
      sessionId,
    }),
  cleanupArchivePreviewTemp: (sessionId?: string) =>
    invoke<void>("cleanup_archive_preview_temp", { sessionId: sessionId ?? null }),

  hasSystemPreviewHandler: (path: string) =>
    invoke<boolean>("has_system_preview_handler", { path }),
  attachSystemPreview: (path: string, rect: PreviewRect) =>
    invoke<boolean>("attach_system_preview", { path, rect }),
  resizeSystemPreview: (rect: PreviewRect) =>
    invoke<void>("resize_system_preview", { rect }),
  detachSystemPreview: () => invoke<void>("detach_system_preview"),

  extractVideoKeyframes: (path: string, count?: number) =>
    invoke<VideoFallbackResult>("extract_video_keyframes", { path, count: count ?? 6 }),
  transcodeVideoPreview: (path: string, sessionId: string) =>
    invoke<string>("transcode_video_preview", { path, sessionId }),
  cleanupVideoPreviewTemp: (sessionId?: string) =>
    invoke<void>("cleanup_video_preview_temp", { sessionId: sessionId ?? null }),

  trashFiles: (items: TrashItemInput[], actionType: UndoActionType, summary: string) =>
    invoke<UndoTransaction>("trash_files", {
      items,
      actionType,
      summary,
    }),
  archiveFiles: (items: TrashItemInput[], destinationDir: string, summary: string) =>
    invoke<UndoTransaction>("archive_files", { items, destinationDir, summary }),
  renameFile: (item: TrashItemInput, newName: string) =>
    invoke<[UndoTransaction, string]>("rename_file", { item, newName }),
  undoLastAction: () => invoke<RevertResult | null>("undo_last_action"),
  revertAction: (txId: string) => invoke<RevertResult>("revert_action", { txId }),
  restoreTrashedItem: (itemId: string) =>
    invoke<RevertResult | null>("restore_trashed_item", { itemId }),
  emptyPeekSortTrash: () => invoke<EmptyTrashResult>("empty_peeksort_trash"),
  getActionHistory: () => invoke<UndoTransaction[]>("get_action_history"),

  listDirectory: (path: string) => invoke<DirectoryEntry[]>("list_directory", { path }),
  searchDirectories: (query: string, seeds: string[]) =>
    invoke<DirectoryEntry[]>("search_directories", { query, seeds }),
  createDirectory: (parentPath: string, name: string) =>
    invoke<DirectoryEntry>("create_directory", { parentPath, name }),
  revealInExplorer: (path: string) => invoke<void>("reveal_in_explorer", { path }),
  openFileDefault: (path: string) => invoke<void>("open_file_default", { path }),
  copyFilesToClipboard: (paths: string[]) =>
    invoke<void>("copy_files_to_clipboard", { paths }),
  evictCloudFile: (path: string) => invoke<void>("evict_cloud_file", { path }),
  downloadCloudFile: (path: string) => invoke<void>("download_cloud_file", { path }),
  toggleFileTag: (path: string, tag: string) =>
    invoke<string[]>("toggle_file_tag", { path, tag }),

  readLocalFileBytes: (path: string, maxBytes?: number) =>
    invoke<number[]>("read_local_file_bytes", { path, maxBytes: maxBytes ?? null }),
  getLocalFileSize: (path: string) => invoke<number>("get_local_file_size", { path }),
  readLocalFileRange: (path: string, offset: number, length: number) =>
    invoke<ArrayBuffer>("read_local_file_range", { path, offset, length }),
  readLocalFileBinary: (path: string, maxBytes?: number) =>
    invoke<ArrayBuffer>("read_local_file_binary", { path, maxBytes: maxBytes ?? null }),
  prepareOfficePreviewBytes: (path: string, kind: string) =>
    invoke<ArrayBuffer>("prepare_office_preview_bytes", { path, kind }),
  prepare3dPreviewBytes: (path: string) =>
    invoke<ArrayBuffer>("prepare_3d_preview_bytes", { path }),
  readFontPreviewBytes: (path: string) =>
    invoke<ArrayBuffer>("read_font_preview_bytes", { path }),

  pickFolders: async (): Promise<string[]> => {
    if (!isTauriRuntime()) return [];
    try {
      const selected = await openDialog({ directory: true, multiple: true });
      if (!selected) return [];
      return Array.isArray(selected) ? selected : [selected];
    } catch (err) {
      console.error("pickFolders failed:", err);
      return [];
    }
  },

  openExternalUrl: async (url: string) => {
    try {
      if (isTauriRuntime()) {
        await openUrl(url);
      } else {
        window.open(url, "_blank", "noopener,noreferrer");
      }
    } catch (err) {
      console.error("openExternalUrl failed:", err);
    }
  },

  copyText: async (text: string) => {
    if (isTauriRuntime()) {
      await writeText(text);
    } else if (navigator.clipboard) {
      await navigator.clipboard.writeText(text);
    }
  },

  windowControls: {
    minimize: () =>
      isTauriRuntime() ? getCurrentWindow().minimize().catch(() => {}) : Promise.resolve(),
    toggleMaximize: () =>
      isTauriRuntime() ? getCurrentWindow().toggleMaximize().catch(() => {}) : Promise.resolve(),
    isMaximized: () =>
      isTauriRuntime()
        ? getCurrentWindow()
            .isMaximized()
            .catch(() => false)
        : Promise.resolve(false),
    onResized: (cb: () => void): Promise<UnlistenFn> =>
      isTauriRuntime()
        ? getCurrentWindow()
            .onResized(() => cb())
            .catch(() => () => {})
        : Promise.resolve(() => {}),
    close: () =>
      isTauriRuntime() ? getCurrentWindow().close().catch(() => {}) : Promise.resolve(),
    startDragging: () =>
      isTauriRuntime() ? getCurrentWindow().startDragging().catch(() => {}) : Promise.resolve(),
  },
};
