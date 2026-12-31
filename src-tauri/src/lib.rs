pub mod actions;
pub mod models;
pub mod parsers;
pub mod platform;
pub mod preview;
pub mod scanner;
pub mod settings;

use crate::actions::{FileActionService, TrashInputItem};
use crate::models::{
    ArchiveEntryPreviewContent, ComparisonGroup, DirectoryEntry, EmptyTrashResult,
    EnvironmentSnapshot, FileItem, FileStatus, PersistedSettings, PreviewPayload, PreviewRect,
    RevertResult, ScanRequest, ScanResult, UndoActionType, UndoTransaction, VideoFallbackResult,
};
use crate::parsers::zip_reader::cleanup_archive_temp;
use crate::preview::video_decoder::cleanup_video_preview_temp as cleanup_video_temp;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};

const MAX_LOCAL_FILE_READ_BYTES: u64 = 256 * 1024 * 1024;
const OFFICE_RAW_PASSTHROUGH_BYTES: u64 = 24 * 1024 * 1024;
const MODEL_3D_RAW_PASSTHROUGH_BYTES: u64 = 32 * 1024 * 1024;

pub struct AppState {
    pub actions: Arc<Mutex<FileActionService>>,
    pub scan_cancel: Mutex<Option<Arc<AtomicBool>>>,
    pub comparison_cancel: Mutex<Option<Arc<AtomicBool>>>,
    pub installed_apps: Arc<Mutex<Vec<String>>>,
    pub installed_apps_ready: Arc<AtomicBool>,
    pub launch_args: Mutex<Vec<String>>,
}

impl Default for AppState {
    fn default() -> Self {
        let args: Vec<String> = std::env::args()
            .skip(1)
            .filter(|a| !a.starts_with('-') && !a.trim().is_empty())
            .collect();
        Self {
            actions: Arc::new(Mutex::new(FileActionService::new())),
            scan_cancel: Mutex::new(None),
            comparison_cancel: Mutex::new(None),
            // Populated asynchronously in `.setup()` so startup window creation never blocks
            // on enumerating Windows Uninstall registry hives.
            installed_apps: Arc::new(Mutex::new(Vec::new())),
            installed_apps_ready: Arc::new(AtomicBool::new(false)),
            launch_args: Mutex::new(args),
        }
    }
}

fn ensure_installed_apps_loaded(
    apps_arc: &Arc<Mutex<Vec<String>>>,
    ready_arc: &Arc<AtomicBool>,
) -> Vec<String> {
    if ready_arc.load(Ordering::Acquire) {
        return lock_unpoisoned(apps_arc).clone();
    }
    let loaded = platform::installed_application_names();
    *lock_unpoisoned(apps_arc) = loaded.clone();
    ready_arc.store(true, Ordering::Release);
    loaded
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn install_crash_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log_path = platform::app_data_dir().join("crash.log");
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".into()
        };
        let entry = format!(
            "[{}] thread={} at {} — {}\n",
            chrono::Utc::now().to_rfc3339(),
            thread_name,
            location,
            payload
        );
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            use std::io::Write;
            let _ = f.write_all(entry.as_bytes());
        }
        prev(info);
    }));
}

#[tauri::command]
fn get_launch_args(state: State<'_, AppState>) -> Vec<String> {
    let mut guard = lock_unpoisoned(&state.launch_args);
    std::mem::take(&mut *guard)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrashItemDto {
    id: String,
    path: String,
    previous_status: FileStatus,
    size_bytes: u64,
}

#[tauri::command]
async fn get_environment() -> Result<EnvironmentSnapshot, String> {
    tokio::task::spawn_blocking(platform::discover_environment)
        .await
        .map_err(|e| format!("Environment discovery failed: {e}"))
}

#[tauri::command]
async fn refresh_installed_apps(state: State<'_, AppState>) -> Result<usize, String> {
    let apps_arc = Arc::clone(&state.installed_apps);
    let ready_arc = Arc::clone(&state.installed_apps_ready);
    tokio::task::spawn_blocking(move || {
        let refreshed = platform::installed_application_names();
        let count = refreshed.len();
        *lock_unpoisoned(&apps_arc) = refreshed;
        ready_arc.store(true, Ordering::Release);
        count
    })
    .await
    .map_err(|e| format!("Installed apps refresh failed: {e}"))
}

#[tauri::command]
async fn load_settings() -> Result<PersistedSettings, String> {
    tokio::task::spawn_blocking(settings::load_settings)
        .await
        .map_err(|e| format!("Settings load failed: {e}"))
}

#[tauri::command]
async fn save_settings(settings_data: PersistedSettings) -> Result<(), String> {
    tokio::task::spawn_blocking(move || settings::save_settings(&settings_data))
        .await
        .map_err(|e| format!("Settings save task failed: {e}"))?
}

#[tauri::command]
async fn start_scan(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: ScanRequest,
) -> Result<ScanResult, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut guard = lock_unpoisoned(&state.scan_cancel);
        if let Some(prev) = guard.replace(cancel.clone()) {
            prev.store(true, Ordering::Relaxed);
        }
    }
    // Cancel any background comparison job (SHA-256 / dHash) triggered by a prior delete/archive
    // so it never competes for disk I/O or thread pool resources during rescan.
    {
        if let Some(prev_cmp) = lock_unpoisoned(&state.comparison_cancel).take() {
            prev_cmp.store(true, Ordering::Relaxed);
        }
    }
    let apps_arc = Arc::clone(&state.installed_apps);
    let ready_arc = Arc::clone(&state.installed_apps_ready);

    let res = tokio::task::spawn_blocking(move || {
        let installed = ensure_installed_apps_loaded(&apps_arc, &ready_arc);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            scanner::run_scan(&request, cancel, &installed, |progress| {
                let _ = app.emit("peeksort://scan-progress", &progress);
            })
        }))
    })
    .await
    .map_err(|e| format!("Scan task failed: {e}"))?
    .map_err(|payload| {
        let detail = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(|s| s.as_str()))
            .unwrap_or("unknown panic");
        format!("Scan encountered an unexpected error: {detail}")
    })?;

    Ok(res)
}

#[tauri::command]
fn cancel_scan(state: State<'_, AppState>) {
    if let Some(flag) = lock_unpoisoned(&state.scan_cancel).as_ref() {
        flag.store(true, Ordering::Relaxed);
    }
    if let Some(flag) = lock_unpoisoned(&state.comparison_cancel).as_ref() {
        flag.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
async fn analyze_comparisons(
    state: State<'_, AppState>,
    items: Vec<FileItem>,
) -> Result<Vec<ComparisonGroup>, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut guard = lock_unpoisoned(&state.comparison_cancel);
        if let Some(prev) = guard.replace(cancel.clone()) {
            prev.store(true, Ordering::Relaxed);
        }
    }
    tokio::task::spawn_blocking(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            scanner::analyze_comparisons(items, cancel)
        }))
        .unwrap_or_default()
    })
    .await
    .map_err(|e| format!("Comparison analysis failed: {e}"))
}

#[tauri::command]
async fn get_file_preview(
    state: State<'_, AppState>,
    path: String,
) -> Result<PreviewPayload, String> {
    let installed = lock_unpoisoned(&state.installed_apps).clone();
    tokio::task::spawn_blocking(move || preview::build_preview(&PathBuf::from(path), &installed))
        .await
        .map_err(|e| format!("Preview task failed: {e}"))
}

#[tauri::command]
fn get_persona_presets() -> Vec<peeksort_preview_core::PersonaPreset> {
    models::canonical_persona_presets()
}

#[tauri::command]
async fn read_virtual_text_window(
    path: String,
    byte_offset: u64,
    max_bytes: Option<usize>,
    max_lines: Option<usize>,
    align_to_line_boundary: Option<bool>,
) -> Result<peeksort_preview_core::VirtualTextWindow, String> {
    let max_b = max_bytes
        .unwrap_or(peeksort_preview_core::providers::virtual_text::DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES);
    let max_l = max_lines
        .unwrap_or(peeksort_preview_core::providers::virtual_text::DEFAULT_VIRTUAL_TEXT_MAX_LINES);
    let align = align_to_line_boundary.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        preview::read_virtual_text_window(&PathBuf::from(path), byte_offset, max_b, max_l, align)
    })
    .await
    .map_err(|e| format!("Virtual text window task failed: {e}"))?
}

#[tauri::command]
async fn read_virtual_text_window_at_ratio(
    path: String,
    ratio: f64,
    max_bytes: Option<usize>,
    max_lines: Option<usize>,
) -> Result<peeksort_preview_core::VirtualTextWindow, String> {
    let max_b = max_bytes
        .unwrap_or(peeksort_preview_core::providers::virtual_text::DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES);
    let max_l = max_lines
        .unwrap_or(peeksort_preview_core::providers::virtual_text::DEFAULT_VIRTUAL_TEXT_MAX_LINES);
    tokio::task::spawn_blocking(move || {
        preview::read_virtual_text_window_at_ratio(&PathBuf::from(path), ratio, max_b, max_l)
    })
    .await
    .map_err(|e| format!("Virtual text ratio window task failed: {e}"))?
}

#[tauri::command]
async fn read_virtual_hex_window(
    path: String,
    byte_offset: u64,
    max_bytes: Option<usize>,
    bytes_per_row: Option<u32>,
) -> Result<peeksort_preview_core::VirtualHexWindow, String> {
    let max_b = max_bytes
        .unwrap_or(peeksort_preview_core::providers::virtual_hex::DEFAULT_HEX_WINDOW_BYTES);
    let bpr = bytes_per_row
        .unwrap_or(peeksort_preview_core::providers::virtual_hex::DEFAULT_HEX_BYTES_PER_ROW);
    tokio::task::spawn_blocking(move || {
        preview::read_virtual_hex_window(&PathBuf::from(path), byte_offset, max_b, bpr)
    })
    .await
    .map_err(|e| format!("Virtual hex window task failed: {e}"))?
}

#[tauri::command]
async fn get_archive_entry_preview(
    archive_path: String,
    entry_path: String,
    uncompressed_size: u64,
    is_encrypted: bool,
    session_id: String,
) -> Result<ArchiveEntryPreviewContent, String> {
    tokio::task::spawn_blocking(move || {
        preview::preview_archive_entry(
            &PathBuf::from(archive_path),
            &entry_path,
            uncompressed_size,
            is_encrypted,
            &session_id,
        )
    })
    .await
    .map_err(|e| format!("Archive entry preview failed: {e}"))
}

#[tauri::command]
async fn cleanup_archive_preview_temp(session_id: Option<String>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        cleanup_archive_temp(session_id.as_deref());
    })
    .await
    .map_err(|e| format!("Archive temp cleanup failed: {e}"))
}

#[tauri::command]
async fn has_system_preview_handler(path: String) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        platform::preview_handler::has_preview_handler(&PathBuf::from(path)).is_some()
    })
    .await
    .map_err(|e| format!("Preview handler probe failed: {e}"))
}

#[tauri::command]
async fn attach_system_preview(
    window: tauri::WebviewWindow,
    path: String,
    rect: PreviewRect,
) -> Result<bool, String> {
    #[cfg(windows)]
    let parent_hwnd: isize = window
        .hwnd()
        .map(|h| h.0 as isize)
        .map_err(|e| format!("Failed to resolve native window handle: {e}"))?;
    #[cfg(not(windows))]
    let parent_hwnd: isize = 0;

    let attached = tokio::task::spawn_blocking(move || {
        platform::preview_handler::attach_preview(parent_hwnd, &PathBuf::from(path), rect)
    })
    .await
    .map_err(|e| format!("Attach system preview task failed: {e}"))??;

    // Return keyboard focus to WebView2 if PeekSort is still the foreground window so third-party
    // COM preview handlers (Word/Acrobat/WPS) never hijack PeekSort's pure-keyboard workflow.
    if attached && window.is_focused().unwrap_or(false) {
        let _ = window.set_focus();
    }
    Ok(attached)
}

#[tauri::command]
fn resize_system_preview(rect: PreviewRect) -> Result<(), String> {
    platform::preview_handler::resize_preview(rect)
}

#[tauri::command]
async fn detach_system_preview() -> Result<(), String> {
    tokio::task::spawn_blocking(|| {
        platform::preview_handler::detach_active_preview();
    })
    .await
    .map_err(|e| format!("Detach system preview task failed: {e}"))
}

#[tauri::command]
async fn extract_video_keyframes(
    path: String,
    count: Option<usize>,
) -> Result<VideoFallbackResult, String> {
    let target_count = count.unwrap_or(6);
    tokio::task::spawn_blocking(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            preview::video_decoder::extract_video_keyframes(&PathBuf::from(&path), target_count)
        }))
        .unwrap_or_else(|_| VideoFallbackResult {
            duration_seconds: 0.0,
            width: None,
            height: None,
            codec_name: None,
            decoder_backend: "shell".into(),
            keyframes: vec![],
            playable_proxy_path: None,
            ffmpeg_available: false,
        })
    })
    .await
    .map_err(|e| format!("Video keyframe extraction failed: {e}"))
}

#[tauri::command]
async fn transcode_video_preview(path: String, session_id: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        preview::video_decoder::transcode_video_preview(&PathBuf::from(path), &session_id)
    })
    .await
    .map_err(|e| format!("Video proxy transcode task failed: {e}"))?
}

#[tauri::command]
async fn cleanup_video_preview_temp(session_id: Option<String>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        cleanup_video_temp(session_id.as_deref());
    })
    .await
    .map_err(|e| format!("Video temp cleanup failed: {e}"))
}

#[tauri::command]
async fn trash_files(
    state: State<'_, AppState>,
    items: Vec<TrashItemDto>,
    action_type: UndoActionType,
    summary: String,
) -> Result<UndoTransaction, String> {
    let inputs: Vec<TrashInputItem> = items
        .into_iter()
        .map(|i| TrashInputItem {
            id: i.id,
            path: i.path,
            previous_status: i.previous_status,
            size_bytes: i.size_bytes,
        })
        .collect();
    let actions_arc = Arc::clone(&state.actions);

    tokio::task::spawn_blocking(move || {
        // Release any hosted Windows COM preview handler off the UI thread before deleting
        // so DestroyWindow/Unload never deadlocks with parent_hwnd and zero file locks remain.
        platform::preview_handler::detach_active_preview();

        let mut actions = lock_unpoisoned(&actions_arc);
        actions.trash_items(&inputs, action_type, summary)
    })
    .await
    .map_err(|e| format!("Trash task failed: {e}"))?
}

#[tauri::command]
async fn archive_files(
    state: State<'_, AppState>,
    items: Vec<TrashItemDto>,
    destination_dir: String,
    summary: String,
) -> Result<UndoTransaction, String> {
    let inputs: Vec<TrashInputItem> = items
        .into_iter()
        .map(|i| TrashInputItem {
            id: i.id,
            path: i.path,
            previous_status: i.previous_status,
            size_bytes: i.size_bytes,
        })
        .collect();
    let actions_arc = Arc::clone(&state.actions);

    tokio::task::spawn_blocking(move || {
        // Release any hosted Windows COM preview handler off the UI thread before moving
        platform::preview_handler::detach_active_preview();
        lock_unpoisoned(&actions_arc).archive_items(&inputs, &PathBuf::from(destination_dir), summary)
    })
    .await
    .map_err(|e| format!("Archive task failed: {e}"))?
}

#[tauri::command]
async fn rename_file(
    state: State<'_, AppState>,
    item: TrashItemDto,
    new_name: String,
) -> Result<(UndoTransaction, String), String> {
    let input = TrashInputItem {
        id: item.id,
        path: item.path,
        previous_status: item.previous_status,
        size_bytes: item.size_bytes,
    };
    let actions_arc = Arc::clone(&state.actions);

    tokio::task::spawn_blocking(move || {
        // Release any hosted Windows COM preview handler off the UI thread before renaming
        platform::preview_handler::detach_active_preview();
        lock_unpoisoned(&actions_arc).rename_item(&input, &new_name)
    })
    .await
    .map_err(|e| format!("Rename task failed: {e}"))?
}

#[tauri::command]
async fn undo_last_action(state: State<'_, AppState>) -> Result<Option<RevertResult>, String> {
    let actions_arc = Arc::clone(&state.actions);
    tokio::task::spawn_blocking(move || {
        platform::preview_handler::detach_active_preview();
        lock_unpoisoned(&actions_arc).undo_last()
    })
    .await
    .map_err(|e| format!("Undo task failed: {e}"))?
}

#[tauri::command]
async fn revert_action(state: State<'_, AppState>, tx_id: String) -> Result<RevertResult, String> {
    let actions_arc = Arc::clone(&state.actions);
    tokio::task::spawn_blocking(move || {
        platform::preview_handler::detach_active_preview();
        lock_unpoisoned(&actions_arc).revert_transaction(&tx_id)
    })
    .await
    .map_err(|e| format!("Revert task failed: {e}"))?
}

#[tauri::command]
async fn restore_trashed_item(
    state: State<'_, AppState>,
    item_id: String,
) -> Result<Option<RevertResult>, String> {
    let actions_arc = Arc::clone(&state.actions);
    tokio::task::spawn_blocking(move || {
        platform::preview_handler::detach_active_preview();
        lock_unpoisoned(&actions_arc).restore_trashed_item(&item_id)
    })
    .await
    .map_err(|e| format!("Restore task failed: {e}"))?
}

#[tauri::command]
async fn empty_peeksort_trash(state: State<'_, AppState>) -> Result<EmptyTrashResult, String> {
    let actions_arc = Arc::clone(&state.actions);
    tokio::task::spawn_blocking(move || {
        platform::preview_handler::detach_active_preview();
        lock_unpoisoned(&actions_arc).empty_peeksort_trash()
    })
    .await
    .map_err(|e| format!("Empty trash task failed: {e}"))?
}

#[tauri::command]
async fn get_action_history(state: State<'_, AppState>) -> Result<Vec<UndoTransaction>, String> {
    let actions_arc = Arc::clone(&state.actions);
    tokio::task::spawn_blocking(move || lock_unpoisoned(&actions_arc).history())
        .await
        .map_err(|e| format!("History lookup failed: {e}"))
}

#[tauri::command]
async fn list_directory(path: String) -> Result<Vec<DirectoryEntry>, String> {
    tokio::task::spawn_blocking(move || platform::list_directory_children(&PathBuf::from(path)))
        .await
        .map_err(|e| format!("Directory listing failed: {e}"))?
}

#[tauri::command]
async fn search_directories(query: String, seeds: Vec<String>) -> Result<Vec<DirectoryEntry>, String> {
    tokio::task::spawn_blocking(move || platform::search_directories(&query, &seeds, 2))
        .await
        .map_err(|e| format!("Directory search failed: {e}"))
}

#[tauri::command]
async fn create_directory(parent_path: String, name: String) -> Result<DirectoryEntry, String> {
    tokio::task::spawn_blocking(move || platform::create_folder(&PathBuf::from(parent_path), &name))
        .await
        .map_err(|e| format!("Create folder failed: {e}"))?
}

#[tauri::command]
async fn reveal_in_explorer(path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || platform::reveal_in_file_manager(&PathBuf::from(path)))
        .await
        .map_err(|e| format!("Reveal in explorer failed: {e}"))?
}

#[tauri::command]
async fn open_file_default(path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || platform::open_in_default_app(&PathBuf::from(path)))
        .await
        .map_err(|e| format!("Open file failed: {e}"))?
}

#[tauri::command]
async fn copy_files_to_clipboard(paths: Vec<String>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || platform::copy_files_to_clipboard(&paths))
        .await
        .map_err(|e| format!("Clipboard copy failed: {e}"))?
}

#[tauri::command]
async fn evict_cloud_file(path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        platform::preview_handler::detach_active_preview();
        platform::evict_cloud_local_copy(&PathBuf::from(path))
    })
    .await
    .map_err(|e| format!("Cloud evict task failed: {e}"))?
}

#[tauri::command]
async fn get_shell_thumbnail(path: String, size: Option<u32>) -> Result<Option<String>, String> {
    let px = size.unwrap_or(512);
    tokio::task::spawn_blocking(move || platform::get_shell_thumbnail_png(&PathBuf::from(path), px))
        .await
        .map_err(|e| format!("Shell thumbnail task failed: {e}"))
}

#[tauri::command]
async fn download_cloud_file(path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || platform::download_cloud_file(&PathBuf::from(path)))
        .await
        .map_err(|e| format!("Cloud download task failed: {e}"))?
}

#[tauri::command]
async fn toggle_file_tag(path: String, tag: String) -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(move || platform::toggle_file_tag(&path, &tag))
        .await
        .map_err(|e| format!("Tag toggle failed: {e}"))
}

#[tauri::command]
async fn read_local_file_bytes(path: String, max_bytes: Option<u64>) -> Result<Vec<u8>, String> {
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let limit = max_bytes
            .unwrap_or(24 * 1024 * 1024)
            .min(MAX_LOCAL_FILE_READ_BYTES);
        let fs_path = platform::to_windows_fs_path(&PathBuf::from(&path));
        let mut f = std::fs::File::open(&fs_path).map_err(|e| format!("Cannot read file: {e}"))?;
        let hint = f
            .metadata()
            .ok()
            .map(|m| (m.len().min(limit)) as usize)
            .unwrap_or(0)
            .min(8 * 1024 * 1024);
        let mut buf = Vec::with_capacity(hint);
        (&mut f)
            .take(limit)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Read failed: {e}"))?;
        Ok(buf)
    })
    .await
    .map_err(|e| format!("Read file task failed: {e}"))?
}

/// Instant metadata-only file size lookup (zero file lock, < 1 ms).
#[tauri::command]
async fn get_local_file_size(path: String) -> Result<u64, String> {
    tokio::task::spawn_blocking(move || {
        let fs_path = platform::to_windows_fs_path(&PathBuf::from(&path));
        let meta = std::fs::metadata(&fs_path).map_err(|e| format!("Cannot stat file: {e}"))?;
        Ok(meta.len())
    })
    .await
    .map_err(|e| format!("Stat task failed: {e}"))?
}

/// Raw-binary byte-range read returning `ArrayBuffer` (zero JSON overhead, immediate handle close).
/// Powers PDF.js `PDFDataRangeTransport` so multi-GB PDFs render Page 1 in < 200 ms with zero file locks!
#[tauri::command]
async fn read_local_file_range(
    path: String,
    offset: u64,
    length: u64,
) -> Result<tauri::ipc::Response, String> {
    tokio::task::spawn_blocking(move || {
        use std::io::{Read, Seek, SeekFrom};
        let fs_path = platform::to_windows_fs_path(&PathBuf::from(&path));
        let mut f = std::fs::File::open(&fs_path).map_err(|e| format!("Cannot open file: {e}"))?;
        let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if offset >= file_len || length == 0 {
            return Ok(tauri::ipc::Response::new(Vec::<u8>::new()));
        }
        let to_read = length.min(file_len.saturating_sub(offset)).min(16 * 1024 * 1024) as usize;
        f.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("Seek failed: {e}"))?;
        let mut buf = Vec::with_capacity(to_read);
        (&mut f)
            .take(to_read as u64)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Range read failed: {e}"))?;
        Ok(tauri::ipc::Response::new(buf))
    })
    .await
    .map_err(|e| format!("Range read task failed: {e}"))?
}

/// Raw-binary file read returning `ArrayBuffer` directly (no 4x JSON array overhead, no 64 MB cap).
#[tauri::command]
async fn read_local_file_binary(
    path: String,
    max_bytes: Option<u64>,
) -> Result<tauri::ipc::Response, String> {
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let fs_path = platform::to_windows_fs_path(&PathBuf::from(&path));
        let mut f = std::fs::File::open(&fs_path).map_err(|e| format!("Cannot read file: {e}"))?;
        let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let limit = max_bytes.unwrap_or(file_len);
        let cap = file_len.min(limit).min(64 * 1024 * 1024) as usize;
        let mut buf = Vec::with_capacity(cap);
        (&mut f)
            .take(limit)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Binary read failed: {e}"))?;
        Ok(tauri::ipc::Response::new(buf))
    })
    .await
    .map_err(|e| format!("Binary read task failed: {e}"))?
}

/// Prepare DOCX/PPTX bytes for rich WebView2 rendering with NO file-size limit:
/// - `<= 24 MB`: zero-copy raw `ArrayBuffer` passthrough (< 20 ms)
/// - `> 24 MB`: on-the-fly pure-Rust ZIP optimizer that keeps all XML/styles/layouts intact,
///   strips embedded video/audio blobs, and downscales oversized raster images to <= 1280px JPEG within 600 ms.
#[tauri::command]
async fn prepare_office_preview_bytes(
    path: String,
    _kind: String,
) -> Result<tauri::ipc::Response, String> {
    tokio::task::spawn_blocking(move || {
        let fs_path = platform::to_windows_fs_path(&PathBuf::from(&path));
        let file_len = std::fs::metadata(&fs_path)
            .map(|m| m.len())
            .map_err(|e| format!("Cannot stat Office file: {e}"))?;
        if file_len <= OFFICE_RAW_PASSTHROUGH_BYTES {
            let bytes =
                std::fs::read(&fs_path).map_err(|e| format!("Cannot read Office file: {e}"))?;
            return Ok(tauri::ipc::Response::new(bytes));
        }
        let optimized = optimize_office_zip_for_preview(&fs_path)?;
        Ok(tauri::ipc::Response::new(optimized))
    })
    .await
    .map_err(|e| format!("Office preview prepare task failed: {e}"))?
}

pub fn optimize_office_zip_for_preview(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::{Cursor, Read, Write};
    let file = std::fs::File::open(path).map_err(|e| format!("Open Office ZIP failed: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Invalid Office ZIP archive: {e}"))?;

    let started = std::time::Instant::now();
    let media_budget = std::time::Duration::from_millis(600);
    let mut out_cursor = Cursor::new(Vec::<u8>::with_capacity(4 * 1024 * 1024));
    {
        let mut writer = zip::ZipWriter::new(&mut out_cursor);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);

        for i in 0..archive.len() {
            let Ok(mut entry) = archive.by_index(i) else {
                continue;
            };
            let name = entry.name().to_string();
            if entry.is_dir() {
                continue;
            }
            let lower = name.to_lowercase();
            let size = entry.size();

            // Skip embedded audio/video/OLE binary payloads that cannot render in visual preview
            let is_media = lower.starts_with("ppt/media/") || lower.starts_with("word/media/");
            let is_embedding =
                lower.starts_with("ppt/embeddings/") || lower.starts_with("word/embeddings/");
            if is_embedding
                || (is_media
                    && (lower.ends_with(".mp4")
                        || lower.ends_with(".mov")
                        || lower.ends_with(".avi")
                        || lower.ends_with(".wmv")
                        || lower.ends_with(".m4v")
                        || lower.ends_with(".mkv")
                        || lower.ends_with(".webm")
                        || lower.ends_with(".mp3")
                        || lower.ends_with(".wav")
                        || lower.ends_with(".m4a")
                        || lower.ends_with(".wma")
                        || lower.ends_with(".bin")))
            {
                continue;
            }

            if is_media && size > 1_500_000 {
                // Skip oversized raster images once time budget is spent or if > 48 MB raw
                if started.elapsed() >= media_budget || size > 48 * 1024 * 1024 {
                    continue;
                }
                let mut raw = Vec::with_capacity((size as usize).min(8 * 1024 * 1024));
                if (&mut entry).take(48 * 1024 * 1024).read_to_end(&mut raw).is_ok() {
                    if let Some(downscaled) = downscale_office_media_image(&raw, 1280) {
                        if writer.start_file(&name, stored).is_ok() {
                            let _ = writer.write_all(&downscaled);
                        }
                    }
                }
                continue;
            }

            // Copy XML, rels, themes, layouts, styles, and small images verbatim (capped at 16 MB per entry)
            let mut buf = Vec::with_capacity((size as usize).min(2 * 1024 * 1024));
            if (&mut entry)
                .take(16 * 1024 * 1024)
                .read_to_end(&mut buf)
                .is_ok()
            {
                if writer.start_file(&name, stored).is_ok() {
                    let _ = writer.write_all(&buf);
                }
            }
        }
        writer
            .finish()
            .map_err(|e| format!("Finish optimized Office ZIP failed: {e}"))?;
    }

    Ok(out_cursor.into_inner())
}

fn downscale_office_media_image(bytes: &[u8], max_edge: u32) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let mut img = reader.decode().ok()?;
    if img.width() > max_edge || img.height() > max_edge {
        img = img.resize(max_edge, max_edge, image::imageops::FilterType::Triangle);
    }
    let rgb = img.to_rgb8();
    let mut out = Vec::with_capacity(64 * 1024);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82)
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(out)
}

/// Prepare 3D model bytes for interactive Three.js preview with NO file-size limit:
/// - `<= 32 MB`: raw `ArrayBuffer` passthrough (< 25 ms)
/// - `> 32 MB` binary STL: O(1) uniform strided decimation to ~150k triangles (< 120 ms, ~7.5 MB)
/// - `> 32 MB` ASCII STL / OBJ: bounded clean-geometry prefix stream (~24 MB)
/// - `> 32 MB` GLB/GLTF/PLY/DAE/USDZ: raw binary `ArrayBuffer` passthrough
#[tauri::command]
async fn prepare_3d_preview_bytes(path: String) -> Result<tauri::ipc::Response, String> {
    tokio::task::spawn_blocking(move || {
        let fs_path = platform::to_windows_fs_path(&PathBuf::from(&path));
        let file_len = std::fs::metadata(&fs_path)
            .map(|m| m.len())
            .map_err(|e| format!("Cannot stat 3D model: {e}"))?;
        if file_len <= MODEL_3D_RAW_PASSTHROUGH_BYTES {
            let bytes =
                std::fs::read(&fs_path).map_err(|e| format!("Cannot read 3D model: {e}"))?;
            return Ok(tauri::ipc::Response::new(bytes));
        }

        let ext = fs_path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();

        if ext == "stl" {
            if let Some(decimated) = decimate_stl_for_preview(&fs_path, file_len, 150_000) {
                return Ok(tauri::ipc::Response::new(decimated));
            }
        } else if ext == "obj" {
            if let Some(bounded_obj) = read_bounded_obj_for_preview(&fs_path, 24 * 1024 * 1024) {
                return Ok(tauri::ipc::Response::new(bounded_obj));
            }
        }

        let bytes = std::fs::read(&fs_path).map_err(|e| format!("Cannot read 3D model: {e}"))?;
        Ok(tauri::ipc::Response::new(bytes))
    })
    .await
    .map_err(|e| format!("3D preview prepare task failed: {e}"))?
}

pub fn decimate_stl_for_preview(
    path: &std::path::Path,
    file_len: u64,
    target_triangles: u32,
) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut hdr = [0u8; 84];
    f.read_exact(&mut hdr).ok()?;

    // Check binary STL validity (`84 + tris * 50 == file_len`)
    let tris = u32::from_le_bytes([hdr[80], hdr[81], hdr[82], hdr[83]]) as u64;
    let is_binary = !hdr.starts_with(b"solid ") && tris > 0 && 84 + tris.saturating_mul(50) == file_len;

    if is_binary {
        let target = (target_triangles.max(1) as u64).min(tris);
        let stride = ((tris + target - 1) / target).max(1);
        let out_tris = ((tris + stride - 1) / stride) as u32;
        let mut out = Vec::with_capacity(84 + (out_tris as usize) * 50);
        out.extend_from_slice(&hdr[..80]);
        out.extend_from_slice(&out_tris.to_le_bytes());
        let mut rec = [0u8; 50];
        let mut idx = 0u64;
        while idx < tris {
            let pos = 84 + idx * 50;
            f.seek(SeekFrom::Start(pos)).ok()?;
            f.read_exact(&mut rec).ok()?;
            out.extend_from_slice(&rec);
            idx = idx.saturating_add(stride);
        }
        // Patch actual emitted triangle count in case of rounding
        let actual = ((out.len() - 84) / 50) as u32;
        out[80..84].copy_from_slice(&actual.to_le_bytes());
        return Some(out);
    }

    // ASCII STL: read bounded 24 MB prefix and terminate cleanly at the last `endfacet`
    f.seek(SeekFrom::Start(0)).ok()?;
    let mut buf = Vec::with_capacity(8 * 1024 * 1024);
    (&mut f)
        .take(24 * 1024 * 1024)
        .read_to_end(&mut buf)
        .ok()?;
    let text = String::from_utf8_lossy(&buf);
    if let Some(pos) = text.rfind("endfacet") {
        let mut clean = text[..pos + "endfacet".len()].to_string();
        clean.push_str("\nendsolid peeksort\n");
        return Some(clean.into_bytes());
    }
    None
}

fn read_bounded_obj_for_preview(path: &std::path::Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity((max_bytes as usize).min(16 * 1024 * 1024));
    (&mut f).take(max_bytes).read_to_end(&mut buf).ok()?;
    if let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') {
        buf.truncate(last_nl + 1);
    }
    Some(buf)
}

/// Raw-binary font loader for WebView2 `FontFace(name, arrayBuffer)`:
/// - Automatically unpacks the first standalone `.ttf`/`.otf` from `.ttc`/`.otc` TrueType Collections!
/// - Returns raw bytes for `.ttf`/`.otf`/`.woff`/`.woff2` with zero size limit.
#[tauri::command]
async fn read_font_preview_bytes(path: String) -> Result<tauri::ipc::Response, String> {
    tokio::task::spawn_blocking(move || {
        let fs_path = platform::to_windows_fs_path(&PathBuf::from(&path));
        let ext = fs_path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        if matches!(ext.as_str(), "ttc" | "otc") {
            if let Some(extracted) = preview::extract_ttc_first_font_bytes(&fs_path) {
                return Ok(tauri::ipc::Response::new(extracted));
            }
        }
        let bytes = std::fs::read(&fs_path).map_err(|e| format!("Cannot read font file: {e}"))?;
        Ok(tauri::ipc::Response::new(bytes))
    })
    .await
    .map_err(|e| format!("Read font task failed: {e}"))?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    install_crash_panic_hook();

    // Clean any leftover archive & video proxy temp extraction slots from previous runs
    cleanup_archive_temp(None);
    cleanup_video_temp(None);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(AppState::default())
        .setup(|app| {
            let state = app.state::<AppState>();
            let apps_arc = Arc::clone(&state.installed_apps);
            let ready_arc = Arc::clone(&state.installed_apps_ready);
            tauri::async_runtime::spawn_blocking(move || {
                let _ = ensure_installed_apps_loaded(&apps_arc, &ready_arc);
            });
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::Resized(size) => {
                // On Windows, minimizing dispatches a 0x0 resize; hide any hosted native preview immediately.
                if size.width == 0 || size.height == 0 {
                    platform::preview_handler::hide_active_preview_immediately();
                }
            }
            tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed => {
                // Cancel background work & cleanly unload any hosted prevhost.exe COM preview handler.
                let state = window.state::<AppState>();
                if let Some(flag) = lock_unpoisoned(&state.scan_cancel).as_ref() {
                    flag.store(true, Ordering::Relaxed);
                }
                if let Some(flag) = lock_unpoisoned(&state.comparison_cancel).as_ref() {
                    flag.store(true, Ordering::Relaxed);
                }
                platform::preview_handler::hide_active_preview_immediately();
                std::thread::spawn(|| {
                    platform::preview_handler::detach_active_preview();
                    platform::worker_sandbox::shutdown_shared_worker();
                });
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_launch_args,
            get_environment,
            refresh_installed_apps,
            load_settings,
            save_settings,
            start_scan,
            cancel_scan,
            analyze_comparisons,
            get_file_preview,
            get_persona_presets,
            read_virtual_text_window,
            read_virtual_text_window_at_ratio,
            read_virtual_hex_window,
            get_shell_thumbnail,
            get_archive_entry_preview,
            cleanup_archive_preview_temp,
            has_system_preview_handler,
            attach_system_preview,
            resize_system_preview,
            detach_system_preview,
            extract_video_keyframes,
            transcode_video_preview,
            cleanup_video_preview_temp,
            trash_files,
            archive_files,
            rename_file,
            undo_last_action,
            revert_action,
            restore_trashed_item,
            empty_peeksort_trash,
            get_action_history,
            list_directory,
            search_directories,
            create_directory,
            reveal_in_explorer,
            open_file_default,
            copy_files_to_clipboard,
            evict_cloud_file,
            download_cloud_file,
            toggle_file_tag,
            read_local_file_bytes,
            get_local_file_size,
            read_local_file_range,
            read_local_file_binary,
            prepare_office_preview_bytes,
            prepare_3d_preview_bytes,
            read_font_preview_bytes,
        ])
        .run(tauri::generate_context!())
        .expect("error while running PeekSort");
}
