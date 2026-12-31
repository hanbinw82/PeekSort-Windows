use crate::models::PreviewRect;
use std::path::Path;

/// Standard Windows Shell `IPreviewHandler` interface IID used under `ShellEx\` registry keys.
pub const PREVIEW_HANDLER_IID: &str = "{8895b1c6-b41f-4c1c-a562-0d564250836f}";

/// Upper bound for reading file bytes into an in-memory `SHCreateMemStream` (64 MB).
/// Using an in-memory stream prevents preview handlers from holding an OS file lock,
/// so PeekSort's Delete (`D`), Archive (`M`), and Rename (`F2`/`Cmd+E`) never hit sharing violations.
pub const MAX_MEMORY_STREAM_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum clamped pixel coordinate / dimension passed to Win32 `MoveWindow` / `SetRect`.
pub const MAX_PREVIEW_DIM: i32 = 16384;

/// Parsed 128-bit COM GUID (cross-platform representation for unit testing and validation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl ParsedGuid {
    /// Format as canonical uppercase braced GUID `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
    pub fn to_braced_string(&self) -> String {
        format!(
            "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            self.data1,
            self.data2,
            self.data3,
            self.data4[0],
            self.data4[1],
            self.data4[2],
            self.data4[3],
            self.data4[4],
            self.data4[5],
            self.data4[6],
            self.data4[7],
        )
    }

    #[cfg(windows)]
    pub fn to_windows_guid(&self) -> windows::core::GUID {
        windows::core::GUID::from_values(self.data1, self.data2, self.data3, self.data4)
    }
}

/// Parse a Windows CLSID/GUID string with or without surrounding `{...}` braces.
pub fn parse_guid(raw: &str) -> Option<ParsedGuid> {
    let trimmed = raw.trim().trim_matches('\0').trim();
    let inner = trimmed
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(trimmed);

    let parts: Vec<&str> = inner.split('-').collect();
    if parts.len() != 5 {
        return None;
    }
    if parts[0].len() != 8
        || parts[1].len() != 4
        || parts[2].len() != 4
        || parts[3].len() != 4
        || parts[4].len() != 12
        || !parts
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }

    let data1 = u32::from_str_radix(parts[0], 16).ok()?;
    let data2 = u16::from_str_radix(parts[1], 16).ok()?;
    let data3 = u16::from_str_radix(parts[2], 16).ok()?;

    let tail = format!("{}{}", parts[3], parts[4]);
    let mut data4 = [0u8; 8];
    for (i, slot) in data4.iter_mut().enumerate() {
        let start = i * 2;
        *slot = u8::from_str_radix(&tail[start..start + 2], 16).ok()?;
    }

    Some(ParsedGuid {
        data1,
        data2,
        data3,
        data4,
    })
}

/// Validate and normalize a raw CLSID registry value into canonical braced uppercase form.
pub fn normalize_clsid(raw: &str) -> Option<String> {
    parse_guid(raw).map(|g| g.to_braced_string())
}

/// Extract a sanitized lowercase file extension with a leading dot (e.g. `".doc"`).
pub fn normalized_extension(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.trim();
    if ext.is_empty()
        || ext.len() > 32
        || ext.contains(['\\', '/', '\0', '*'])
    {
        return None;
    }
    Some(format!(".{}", ext.to_ascii_lowercase()))
}

/// Build the ordered `HKEY_CLASSES_ROOT` subkey lookup paths for Windows `IPreviewHandler` CLSID discovery:
/// 1. `HKCR\.ext\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}`
/// 2. `HKCR\<ProgID>\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}` (when ProgID is present)
/// 3. `HKCR\SystemFileAssociations\.ext\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}`
pub fn build_registry_lookup_paths(ext_with_dot: &str, prog_id: Option<&str>) -> Vec<String> {
    let prog_ids: Vec<&str> = prog_id.into_iter().collect();
    build_registry_lookup_paths_multi(ext_with_dot, &prog_ids)
}

/// Build ordered `HKEY_CLASSES_ROOT` subkey lookup paths supporting multiple candidate ProgIDs
/// (e.g. Explorer `UserChoice` ProgID followed by `HKCR\.ext` default ProgID), deduplicated in order.
pub fn build_registry_lookup_paths_multi(ext_with_dot: &str, prog_ids: &[&str]) -> Vec<String> {
    let ext_clean = ext_with_dot.trim().trim_start_matches('.');
    if ext_clean.is_empty() || ext_clean.contains(['\\', '/', '\0']) {
        return Vec::new();
    }
    let dotted = format!(".{}", ext_clean.to_ascii_lowercase());

    let mut paths = Vec::with_capacity(2 + prog_ids.len());
    paths.push(format!("{dotted}\\ShellEx\\{PREVIEW_HANDLER_IID}"));

    for raw_pid in prog_ids {
        let pid = raw_pid.trim().trim_matches('\0');
        if pid.is_empty() || pid.contains('\0') {
            continue;
        }
        let candidate = format!("{pid}\\ShellEx\\{PREVIEW_HANDLER_IID}");
        if !paths.iter().any(|p| p.eq_ignore_ascii_case(&candidate)) {
            paths.push(candidate);
        }
    }

    paths.push(format!(
        "SystemFileAssociations\\{dotted}\\ShellEx\\{PREVIEW_HANDLER_IID}"
    ));
    paths
}

/// Clamp and clip a preview rectangle to safe non-negative Win32 client-area physical pixel bounds.
/// If `x` or `y` is negative, the overlapped portion is clipped from `width`/`height` rather than shifting.
pub fn clamp_preview_rect(rect: PreviewRect) -> PreviewRect {
    let mut x = rect.x;
    let mut y = rect.y;
    let mut width = rect.width.max(0);
    let mut height = rect.height.max(0);

    if x < 0 {
        width = width.saturating_add(x).max(0);
        x = 0;
    }
    if y < 0 {
        height = height.saturating_add(y).max(0);
        y = 0;
    }

    PreviewRect {
        x: x.min(MAX_PREVIEW_DIM),
        y: y.min(MAX_PREVIEW_DIM),
        width: width.min(MAX_PREVIEW_DIM),
        height: height.min(MAX_PREVIEW_DIM),
    }
}

/// Returns `true` when the clamped rectangle has zero visible area.
pub fn is_empty_rect(rect: PreviewRect) -> bool {
    let clamped = clamp_preview_rect(rect);
    clamped.width <= 0 || clamped.height <= 0
}

/// Pure lifecycle state for the single active `IPreviewHandler` host slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostLifecycleState {
    Detached,
    Attached {
        path: String,
        clsid: String,
        rect: PreviewRect,
    },
}

/// Pure state-machine tracker ensuring every attach cleanly unloads any previous handler
/// and every detach/resize obeys strict lifecycle invariants.
#[derive(Debug, Clone)]
pub struct PreviewLifecycleTracker {
    state: HostLifecycleState,
    attach_count: usize,
    unload_count: usize,
    resize_count: usize,
    detach_count: usize,
}

impl Default for PreviewLifecycleTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewLifecycleTracker {
    pub fn new() -> Self {
        Self {
            state: HostLifecycleState::Detached,
            attach_count: 0,
            unload_count: 0,
            resize_count: 0,
            detach_count: 0,
        }
    }

    pub fn state(&self) -> &HostLifecycleState {
        &self.state
    }

    pub fn is_attached(&self) -> bool {
        matches!(self.state, HostLifecycleState::Attached { .. })
    }

    pub fn attach_count(&self) -> usize {
        self.attach_count
    }

    pub fn unload_count(&self) -> usize {
        self.unload_count
    }

    pub fn resize_count(&self) -> usize {
        self.resize_count
    }

    pub fn detach_count(&self) -> usize {
        self.detach_count
    }

    /// Record unloading any currently attached preview before a new attach or detach.
    /// Returns `true` if a live preview was unloaded.
    pub fn unload_if_attached(&mut self) -> bool {
        if matches!(self.state, HostLifecycleState::Attached { .. }) {
            self.state = HostLifecycleState::Detached;
            self.unload_count += 1;
            true
        } else {
            false
        }
    }

    /// Transition into `Attached` after `DoPreview()` succeeds (always unloading any prior preview first).
    pub fn mark_attached(&mut self, path: impl Into<String>, clsid: impl Into<String>, rect: PreviewRect) {
        self.unload_if_attached();
        self.state = HostLifecycleState::Attached {
            path: path.into(),
            clsid: clsid.into(),
            rect: clamp_preview_rect(rect),
        };
        self.attach_count += 1;
    }

    /// Apply a resize update if currently attached. Returns the clamped rect if applied.
    pub fn apply_resize(&mut self, rect: PreviewRect) -> Option<PreviewRect> {
        let clamped = clamp_preview_rect(rect);
        if let HostLifecycleState::Attached { rect: current, .. } = &mut self.state {
            *current = clamped;
            self.resize_count += 1;
            Some(clamped)
        } else {
            None
        }
    }

    /// Detach the active preview (idempotent when already detached).
    pub fn detach(&mut self) -> bool {
        self.detach_count += 1;
        self.unload_if_attached()
    }
}

/// Check whether Windows has a registered Shell `IPreviewHandler` CLSID for `path`.
/// Returns `Some("{CLSID}")` on Windows when a handler is registered, or `None` otherwise.
pub fn has_preview_handler(path: &Path) -> Option<String> {
    #[cfg(windows)]
    {
        win_impl::discover_preview_handler_clsid(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Attach a native Windows Shell `IPreviewHandler` inside a borderless child HWND of `parent_hwnd`.
/// Always unloads and destroys any previously active preview first.
/// Returns `Ok(true)` if a preview handler attached and rendered, `Ok(false)` if unavailable or on non-Windows.
pub fn attach_preview(
    parent_hwnd: isize,
    path: &Path,
    rect: PreviewRect,
) -> Result<bool, String> {
    #[cfg(windows)]
    {
        win_impl::attach_preview(parent_hwnd, path, rect)
    }
    #[cfg(not(windows))]
    {
        let _ = (parent_hwnd, path, rect);
        Ok(false)
    }
}

/// Resize and reposition the currently active native preview child HWND (physical pixels).
pub fn resize_preview(rect: PreviewRect) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_impl::resize_preview(rect)
    }
    #[cfg(not(windows))]
    {
        let _ = rect;
        Ok(())
    }
}

/// Immediately hide the active native preview child HWND without waiting for COM teardown.
/// Safe to call from any thread (uses Win32 `ShowWindowAsync(hwnd, SW_HIDE)`).
pub fn hide_active_preview_immediately() {
    #[cfg(windows)]
    {
        win_impl::hide_active_hwnd_now();
    }
}

/// Immediately unload, drop COM objects, and destroy/hide the active native preview host HWND.
/// Safe to call unconditionally before file trash/archive/rename actions or modal transitions.
pub fn detach_active_preview() {
    #[cfg(windows)]
    {
        win_impl::detach_active_preview();
    }
}

#[cfg(windows)]
mod win_impl {
    use super::{
        build_registry_lookup_paths_multi, clamp_preview_rect, is_empty_rect, normalize_clsid,
        normalized_extension, parse_guid, PreviewLifecycleTracker, MAX_MEMORY_STREAM_BYTES,
    };
    use crate::models::PreviewRect;
    use crate::platform::{
        is_cloud_only_placeholder, to_windows_fs_path, to_windows_shell_path_str,
    };
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
    use std::sync::mpsc::{self, Sender, SyncSender};
    use std::sync::OnceLock;
    use std::time::Duration;
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, RECT, RPC_E_CHANGED_MODE, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{GetStockObject, HBRUSH, WHITE_BRUSH};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IStream, CLSCTX_LOCAL_SERVER,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER,
        KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };
    use windows::Win32::System::Threading::{CreateEventW, SetEvent, INFINITE};
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IInitializeWithFile, IInitializeWithStream,
    };
    use windows::Win32::UI::Shell::{
        IInitializeWithItem, IPreviewHandler, IShellItem, SHCreateItemFromParsingName,
        SHCreateMemStream,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, IsIconic, IsWindow,
        MsgWaitForMultipleObjects, PeekMessageW, RegisterClassExW, SetWindowPos, ShowWindowAsync,
        TranslateMessage, CS_HREDRAW, CS_VREDRAW, HMENU, HWND_TOP, MA_NOACTIVATE, MSG, PM_REMOVE,
        QS_ALLINPUT, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_MOUSEACTIVATE,
        WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE,
    };

    const HOST_WINDOW_CLASS: &str = "PeekSortNativePreviewHostWindow";
    const ATTACH_TIMEOUT: Duration = Duration::from_secs(6);
    const DETACH_TIMEOUT: Duration = Duration::from_secs(2);

    /// Monotonic generation bumped on every attach, detach, or timeout so rapid J/K file switching
    /// and modal overlays immediately cancel stale COM attachments without queuing work.
    static PREVIEW_GENERATION: AtomicU64 = AtomicU64::new(0);
    /// Raw HWND of the currently attached child host window (0 when detached) so `detach_active_preview`
    /// and minimize/close hooks can hide it asynchronously in <0.01ms before COM teardown completes.
    static ACTIVE_CHILD_HWND: AtomicIsize = AtomicIsize::new(0);

    pub fn hide_active_hwnd_now() {
        let raw = ACTIVE_CHILD_HWND.load(Ordering::Acquire);
        if raw != 0 {
            let hwnd = HWND(raw as *mut c_void);
            unsafe {
                if !hwnd.is_invalid() && IsWindow(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_HIDE);
                }
            }
        }
    }

    enum WorkerCommand {
        Attach {
            generation: u64,
            parent_hwnd: isize,
            path: PathBuf,
            rect: PreviewRect,
            reply: SyncSender<Result<bool, String>>,
        },
        Resize {
            rect: PreviewRect,
        },
        Detach {
            reply: Option<SyncSender<()>>,
        },
    }

    struct StaWorkerHandle {
        tx: Sender<WorkerCommand>,
        /// Raw Win32 auto-reset event handle stored as `isize` so the handle is `Send + Sync`.
        wake_event: isize,
    }

    impl StaWorkerHandle {
        fn send(&self, cmd: WorkerCommand) -> Result<(), String> {
            self.tx
                .send(cmd)
                .map_err(|_| "Native preview STA worker is unavailable".to_string())?;
            unsafe {
                let _ = SetEvent(HANDLE(self.wake_event as *mut c_void));
            }
            Ok(())
        }
    }

    static STA_WORKER: OnceLock<Result<StaWorkerHandle, String>> = OnceLock::new();

    struct ActivePreview {
        handler: IPreviewHandler,
        /// Retained until `Unload()` + `drop(handler)` for handlers that rely on stream lifetime.
        _mem_stream: Option<IStream>,
        child_hwnd: HWND,
    }

    struct WorkerState {
        active: Option<ActivePreview>,
        tracker: PreviewLifecycleTracker,
        hinstance: HINSTANCE,
        class_wide: Vec<u16>,
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn read_registry_string(root: HKEY, subkey: &str, value_name: Option<&str>) -> Option<String> {
        let sub_w = to_wide_null(subkey);
        let val_w = value_name.map(to_wide_null);
        let val_ptr = match val_w.as_ref() {
            Some(buf) => PCWSTR(buf.as_ptr()),
            None => PCWSTR::null(),
        };

        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(root, PCWSTR(sub_w.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
                return None;
            }

            let mut reg_type = REG_VALUE_TYPE(0);
            let mut byte_len: u32 = 0;
            let query_size = RegQueryValueExW(
                hkey,
                val_ptr,
                None,
                Some(&mut reg_type),
                None,
                Some(&mut byte_len),
            );
            if query_size.is_err()
                || byte_len == 0
                || byte_len > 4096
                || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
            {
                let _ = RegCloseKey(hkey);
                return None;
            }

            let mut buf = vec![0u8; byte_len as usize];
            let query_data = RegQueryValueExW(
                hkey,
                val_ptr,
                None,
                Some(&mut reg_type),
                Some(buf.as_mut_ptr()),
                Some(&mut byte_len),
            );
            let _ = RegCloseKey(hkey);
            if query_data.is_err() {
                return None;
            }

            let u16s: Vec<u16> = buf[..(byte_len as usize).min(buf.len())]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let text = String::from_utf16_lossy(&u16s)
                .trim_matches('\0')
                .trim()
                .to_string();
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
    }

    pub fn discover_preview_handler_clsid(path: &Path) -> Option<String> {
        let ext = normalized_extension(path)?;

        // Gather ProgID candidates: Explorer UserChoice ProgId first, then HKCR\.ext default ProgID.
        let user_choice_key = format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\{ext}\\UserChoice"
        );
        let user_choice_prog_id =
            read_registry_string(HKEY_CURRENT_USER, &user_choice_key, Some("ProgId"));
        let default_prog_id = read_registry_string(HKEY_CLASSES_ROOT, &ext, None);

        let mut prog_ids: Vec<&str> = Vec::with_capacity(2);
        if let Some(ref pid) = user_choice_prog_id {
            prog_ids.push(pid.as_str());
        }
        if let Some(ref pid) = default_prog_id {
            prog_ids.push(pid.as_str());
        }

        let lookup_paths = build_registry_lookup_paths_multi(&ext, &prog_ids);
        for subkey in lookup_paths {
            if let Some(raw_clsid) = read_registry_string(HKEY_CLASSES_ROOT, &subkey, None) {
                if let Some(normalized) = normalize_clsid(&raw_clsid) {
                    return Some(normalized);
                }
            }
        }
        None
    }

    unsafe extern "system" fn preview_host_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_MOUSEACTIVATE {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn worker_handle() -> Result<&'static StaWorkerHandle, String> {
        STA_WORKER
            .get_or_init(spawn_sta_worker)
            .as_ref()
            .map_err(|e| e.clone())
    }

    fn spawn_sta_worker() -> Result<StaWorkerHandle, String> {
        let wake_handle = unsafe {
            CreateEventW(None, false, false, PCWSTR::null())
                .map_err(|e| format!("CreateEventW failed: {e}"))?
        };
        let wake_raw = wake_handle.0 as isize;
        let (tx, rx) = mpsc::channel::<WorkerCommand>();

        let spawn_res = std::thread::Builder::new()
            .name("peeksort-preview-sta".into())
            .spawn(move || {
                sta_worker_loop(rx, wake_raw);
            });

        if let Err(e) = spawn_res {
            unsafe {
                let _ = CloseHandle(wake_handle);
            }
            return Err(format!("Failed to spawn native preview STA thread: {e}"));
        }

        Ok(StaWorkerHandle {
            tx,
            wake_event: wake_raw,
        })
    }

    fn sta_worker_loop(rx: mpsc::Receiver<WorkerCommand>, wake_raw: isize) {
        let wake_handle = HANDLE(wake_raw as *mut c_void);

        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                let _ = CloseHandle(wake_handle);
                return;
            }

            let hinstance = GetModuleHandleW(PCWSTR::null())
                .map(HINSTANCE::from)
                .unwrap_or_default();
            let class_wide = to_wide_null(HOST_WINDOW_CLASS);
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(preview_host_wnd_proc),
                hInstance: hinstance,
                hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
                lpszClassName: PCWSTR(class_wide.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let mut state = WorkerState {
                active: None,
                tracker: PreviewLifecycleTracker::new(),
                hinstance,
                class_wide,
            };

            loop {
                // Drain queued commands and coalesce bursts:
                // - Rapid Resize bursts keep only the latest rect.
                // - Superseded Attach commands reply Ok(false) immediately without launching COM.
                let mut pending_resize: Option<PreviewRect> = None;
                let mut pending_attach: Option<(u64, isize, PathBuf, PreviewRect, SyncSender<Result<bool, String>>)> = None;
                let mut pending_detach_replies: Vec<SyncSender<()>> = Vec::new();
                let mut saw_detach = false;
                let mut disconnected = false;

                loop {
                    match rx.try_recv() {
                        Ok(WorkerCommand::Resize { rect }) => {
                            pending_resize = Some(rect);
                        }
                        Ok(WorkerCommand::Attach {
                            generation,
                            parent_hwnd,
                            path,
                            rect,
                            reply,
                        }) => {
                            if let Some((_, _, _, _, old_reply)) = pending_attach.take() {
                                let _ = old_reply.send(Ok(false));
                            }
                            pending_resize = None;
                            if PREVIEW_GENERATION.load(Ordering::Acquire) != generation {
                                let _ = reply.send(Ok(false));
                            } else {
                                pending_attach = Some((generation, parent_hwnd, path, rect, reply));
                            }
                        }
                        Ok(WorkerCommand::Detach { reply }) => {
                            if let Some((_, _, _, _, old_reply)) = pending_attach.take() {
                                let _ = old_reply.send(Ok(false));
                            }
                            pending_resize = None;
                            saw_detach = true;
                            if let Some(tx) = reply {
                                pending_detach_replies.push(tx);
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }

                if saw_detach {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        handle_detach(&mut state);
                    }));
                    for tx in pending_detach_replies.drain(..) {
                        let _ = tx.send(());
                    }
                }

                if let Some((generation, parent_hwnd, path, rect, reply)) = pending_attach {
                    let res = if PREVIEW_GENERATION.load(Ordering::Acquire) != generation {
                        Ok(false)
                    } else {
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            handle_attach(&mut state, generation, parent_hwnd, &path, rect)
                        }))
                        .unwrap_or_else(|_| Ok(false))
                    };
                    let _ = reply.send(res);
                }

                if let Some(rect) = pending_resize {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        handle_resize(&mut state, rect);
                    }));
                }

                // Pump all Win32 / COM apartment messages on this STA thread.
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                if disconnected {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        handle_detach(&mut state);
                    }));
                    break;
                }

                let wait_handles = [wake_handle];
                let _ = MsgWaitForMultipleObjects(
                    Some(&wait_handles),
                    false,
                    INFINITE,
                    QS_ALLINPUT,
                );
            }

            if should_uninit {
                CoUninitialize();
            }
            let _ = CloseHandle(wake_handle);
        }
    }

    /// Always unload the COM preview handler and drop it BEFORE destroying the host child HWND.
    unsafe fn handle_detach(state: &mut WorkerState) {
        ACTIVE_CHILD_HWND.store(0, Ordering::Release);
        if let Some(active) = state.active.take() {
            if !active.child_hwnd.is_invalid() && IsWindow(active.child_hwnd).as_bool() {
                let _ = ShowWindowAsync(active.child_hwnd, SW_HIDE);
            }
            let _ = active.handler.Unload();
            drop(active.handler);
            drop(active._mem_stream);
            if !active.child_hwnd.is_invalid() && IsWindow(active.child_hwnd).as_bool() {
                let _ = DestroyWindow(active.child_hwnd);
            }
        }
        state.tracker.detach();
    }

    unsafe fn initialize_handler(
        handler: &IPreviewHandler,
        path: &Path,
    ) -> Result<Option<IStream>, String> {
        let fs_path = to_windows_fs_path(path);
        // 1. Prefer IInitializeWithStream backed by an in-memory SHCreateMemStream (ZERO OS file lock!).
        if let Ok(init_stream) = handler.cast::<IInitializeWithStream>() {
            if let Ok(meta) = std::fs::metadata(&fs_path) {
                if meta.is_file() && meta.len() <= MAX_MEMORY_STREAM_BYTES {
                    if let Ok(bytes) = std::fs::read(&fs_path) {
                        let stream_opt = if bytes.is_empty() {
                            SHCreateMemStream(None)
                        } else {
                            SHCreateMemStream(Some(&bytes))
                        };
                        if let Some(stream) = stream_opt {
                            if init_stream.Initialize(&stream, STGM_READ.0).is_ok() {
                                return Ok(Some(stream));
                            }
                        }
                    }
                }
            }
        }

        let norm_path = to_windows_shell_path_str(path);
        let wide_path = to_wide_null(&norm_path);

        // 2. Fallback to IInitializeWithFile (read-only).
        if let Ok(init_file) = handler.cast::<IInitializeWithFile>() {
            if init_file
                .Initialize(PCWSTR(wide_path.as_ptr()), STGM_READ.0)
                .is_ok()
            {
                return Ok(None);
            }
        }

        // 3. Fallback to IInitializeWithItem.
        if let Ok(init_item) = handler.cast::<IInitializeWithItem>() {
            if let Ok(shell_item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide_path.as_ptr()), None)
            {
                if init_item.Initialize(&shell_item, STGM_READ.0).is_ok() {
                    return Ok(None);
                }
            }
        }

        Err("Preview handler failed to initialize via Stream, File, or ShellItem".into())
    }

    unsafe fn handle_attach(
        state: &mut WorkerState,
        generation: u64,
        parent_hwnd_raw: isize,
        path: &Path,
        rect: PreviewRect,
    ) -> Result<bool, String> {
        // Always tear down any existing preview first to guarantee zero file handles or GDI leaks.
        handle_detach(state);

        if PREVIEW_GENERATION.load(Ordering::Acquire) != generation {
            return Ok(false);
        }

        let fs_path = to_windows_fs_path(path);
        if parent_hwnd_raw == 0 || !fs_path.is_file() {
            return Ok(false);
        }

        // Never attach a preview handler to a CloudOnly OneDrive placeholder (would trigger sync download).
        if is_cloud_only_placeholder(path) {
            return Ok(false);
        }

        let bounds = clamp_preview_rect(rect);
        if is_empty_rect(bounds) {
            return Ok(false);
        }

        let Some(clsid_str) = discover_preview_handler_clsid(path) else {
            return Ok(false);
        };
        let Some(parsed_guid) = parse_guid(&clsid_str) else {
            return Ok(false);
        };
        let clsid = parsed_guid.to_windows_guid();

        let parent_hwnd = HWND(parent_hwnd_raw as *mut c_void);
        if parent_hwnd.is_invalid()
            || !IsWindow(parent_hwnd).as_bool()
            || IsIconic(parent_hwnd).as_bool()
        {
            return Ok(false);
        }

        // Strictly use CLSCTX_LOCAL_SERVER (out-of-process prevhost.exe surrogate), NEVER
        // CLSCTX_INPROC_SERVER! Loading third-party C++ preview handler DLLs (WPS, Office,
        // Acrobat, PowerToys, Foxit) in-process causes uncatchable SEH crashes inside PeekSort.
        // Perform CoCreateInstance + stream/file initialization BEFORE CreateWindowExW so we
        // never implicitly AttachThreadInput to `parent_hwnd`'s UI thread during slow COM/disk I/O!
        let handler: IPreviewHandler = match CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER) {
            Ok(h) => h,
            Err(_) => return Ok(false),
        };

        if PREVIEW_GENERATION.load(Ordering::Acquire) != generation {
            let _ = handler.Unload();
            drop(handler);
            return Ok(false);
        }

        let mem_stream = match initialize_handler(&handler, path) {
            Ok(s) => s,
            Err(_) => {
                let _ = handler.Unload();
                drop(handler);
                return Ok(false);
            }
        };

        if PREVIEW_GENERATION.load(Ordering::Acquire) != generation
            || !IsWindow(parent_hwnd).as_bool()
            || IsIconic(parent_hwnd).as_bool()
        {
            let _ = handler.Unload();
            drop(handler);
            drop(mem_stream);
            return Ok(false);
        }

        // Create initially hidden with WS_EX_NOACTIVATE and position asynchronously so the
        // background STA thread never triggers a synchronous cross-thread focus/activation
        // deadlock against the WebView2 UI thread owning `parent_hwnd`.
        let child_hwnd = match CreateWindowExW(
            WS_EX_NOACTIVATE,
            PCWSTR(state.class_wide.as_ptr()),
            PCWSTR::null(),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            parent_hwnd,
            HMENU::default(),
            state.hinstance,
            None,
        ) {
            Ok(hwnd) if !hwnd.is_invalid() => hwnd,
            _ => {
                let _ = handler.Unload();
                drop(handler);
                drop(mem_stream);
                return Ok(false);
            }
        };

        // Keep host child hidden until DoPreview() succeeds so a slow or hung COM handler
        // never paints a blank white rectangle over WebView2 or covers the fallback UI.
        let _ = SetWindowPos(
            child_hwnd,
            HWND_TOP,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );

        let client_rect = RECT {
            left: 0,
            top: 0,
            right: bounds.width,
            bottom: bounds.height,
        };

        if handler.SetWindow(child_hwnd, &client_rect).is_err() {
            let _ = handler.Unload();
            drop(handler);
            drop(mem_stream);
            let _ = ShowWindowAsync(child_hwnd, SW_HIDE);
            let _ = DestroyWindow(child_hwnd);
            return Ok(false);
        }

        // Some legacy preview handlers require SetRect prior to or alongside DoPreview.
        let _ = handler.SetRect(&client_rect);

        if handler.DoPreview().is_err() {
            let _ = handler.Unload();
            drop(handler);
            drop(mem_stream);
            let _ = ShowWindowAsync(child_hwnd, SW_HIDE);
            let _ = DestroyWindow(child_hwnd);
            return Ok(false);
        }

        // Abort reveal if superseded by a newer file switch, modal overlay, or detach during DoPreview().
        if PREVIEW_GENERATION.load(Ordering::Acquire) != generation
            || !IsWindow(parent_hwnd).as_bool()
            || IsIconic(parent_hwnd).as_bool()
        {
            let _ = handler.Unload();
            drop(handler);
            drop(mem_stream);
            let _ = ShowWindowAsync(child_hwnd, SW_HIDE);
            let _ = DestroyWindow(child_hwnd);
            return Ok(false);
        }

        ACTIVE_CHILD_HWND.store(child_hwnd.0 as isize, Ordering::Release);

        // Reveal the host child HWND only after DoPreview() has succeeded.
        let _ = SetWindowPos(
            child_hwnd,
            HWND_TOP,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
        );

        state.tracker.mark_attached(
            path.to_string_lossy().to_string(),
            clsid_str,
            bounds,
        );
        state.active = Some(ActivePreview {
            handler,
            _mem_stream: mem_stream,
            child_hwnd,
        });

        Ok(true)
    }

    unsafe fn handle_resize(state: &mut WorkerState, rect: PreviewRect) {
        let bounds = clamp_preview_rect(rect);
        let Some(active) = state.active.as_ref() else {
            return;
        };

        if active.child_hwnd.is_invalid() || !IsWindow(active.child_hwnd).as_bool() {
            return;
        }
        if is_empty_rect(bounds) {
            let _ = ShowWindowAsync(active.child_hwnd, SW_HIDE);
            state.tracker.apply_resize(bounds);
            return;
        }

        let _ = SetWindowPos(
            active.child_hwnd,
            HWND_TOP,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
        );
        let client_rect = RECT {
            left: 0,
            top: 0,
            right: bounds.width,
            bottom: bounds.height,
        };
        let _ = active.handler.SetRect(&client_rect);
        state.tracker.apply_resize(bounds);
    }

    pub fn attach_preview(
        parent_hwnd: isize,
        path: &Path,
        rect: PreviewRect,
    ) -> Result<bool, String> {
        let generation = PREVIEW_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
        hide_active_hwnd_now();
        let worker = worker_handle()?;
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        worker.send(WorkerCommand::Attach {
            generation,
            parent_hwnd,
            path: path.to_path_buf(),
            rect,
            reply: reply_tx,
        })?;
        match reply_rx.recv_timeout(ATTACH_TIMEOUT) {
            Ok(res) => res,
            Err(_) => {
                // Bump generation & best-effort detach if a handler timed out during DoPreview.
                PREVIEW_GENERATION.fetch_add(1, Ordering::AcqRel);
                hide_active_hwnd_now();
                let _ = worker.send(WorkerCommand::Detach { reply: None });
                Ok(false)
            }
        }
    }

    pub fn resize_preview(rect: PreviewRect) -> Result<(), String> {
        // Avoid spawning the STA worker thread if no preview was ever attached.
        let Some(Ok(worker)) = STA_WORKER.get() else {
            return Ok(());
        };
        if is_empty_rect(rect) {
            hide_active_hwnd_now();
        }
        worker.send(WorkerCommand::Resize { rect })
    }

    pub fn detach_active_preview() {
        PREVIEW_GENERATION.fetch_add(1, Ordering::AcqRel);
        hide_active_hwnd_now();
        // Avoid spawning the STA worker thread if no preview was ever attached.
        let Some(Ok(worker)) = STA_WORKER.get() else {
            return;
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        if worker
            .send(WorkerCommand::Detach {
                reply: Some(reply_tx),
            })
            .is_ok()
        {
            let _ = reply_rx.recv_timeout(DETACH_TIMEOUT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn registry_lookup_paths_follow_windows_shell_precedence() {
        let paths = build_registry_lookup_paths(".DOC", Some("Word.Document.8"));
        assert_eq!(
            paths,
            vec![
                format!(".doc\\ShellEx\\{PREVIEW_HANDLER_IID}"),
                format!("Word.Document.8\\ShellEx\\{PREVIEW_HANDLER_IID}"),
                format!("SystemFileAssociations\\.doc\\ShellEx\\{PREVIEW_HANDLER_IID}"),
            ]
        );
    }

    #[test]
    fn registry_lookup_paths_without_prog_id_and_deduplication() {
        let without_prog = build_registry_lookup_paths("dwg", None);
        assert_eq!(
            without_prog,
            vec![
                format!(".dwg\\ShellEx\\{PREVIEW_HANDLER_IID}"),
                format!("SystemFileAssociations\\.dwg\\ShellEx\\{PREVIEW_HANDLER_IID}"),
            ]
        );

        let deduped = build_registry_lookup_paths_multi(
            ".vsdx",
            &["Visio.Drawing.15", "visio.drawing.15", "  ", "Visio.Drawing.11"],
        );
        assert_eq!(
            deduped,
            vec![
                format!(".vsdx\\ShellEx\\{PREVIEW_HANDLER_IID}"),
                format!("Visio.Drawing.15\\ShellEx\\{PREVIEW_HANDLER_IID}"),
                format!("Visio.Drawing.11\\ShellEx\\{PREVIEW_HANDLER_IID}"),
                format!("SystemFileAssociations\\.vsdx\\ShellEx\\{PREVIEW_HANDLER_IID}"),
            ]
        );
    }

    #[test]
    fn registry_lookup_paths_reject_empty_or_invalid_ext() {
        assert!(build_registry_lookup_paths("", None).is_empty());
        assert!(build_registry_lookup_paths("...", None).is_empty());
        assert!(build_registry_lookup_paths("doc\\evil", None).is_empty());
    }

    #[test]
    fn normalized_extension_handles_case_and_missing_ext() {
        assert_eq!(
            normalized_extension(&PathBuf::from("C:\\Work\\Report.DOC")),
            Some(".doc".into())
        );
        assert_eq!(normalized_extension(&PathBuf::from("README")), None);
        assert_eq!(
            normalized_extension(&PathBuf::from("blueprint.DWG")),
            Some(".dwg".into())
        );
    }

    #[test]
    fn guid_parsing_and_normalization() {
        let parsed = parse_guid("{8895b1c6-b41f-4c1c-a562-0d564250836f}").unwrap();
        assert_eq!(parsed.data1, 0x8895_b1c6);
        assert_eq!(parsed.data2, 0xb41f);
        assert_eq!(parsed.data3, 0x4c1c);
        assert_eq!(
            parsed.data4,
            [0xa5, 0x62, 0x0d, 0x56, 0x42, 0x50, 0x83, 0x6f]
        );
        assert_eq!(
            parsed.to_braced_string(),
            "{8895B1C6-B41F-4C1C-A562-0D564250836F}"
        );

        // Unbraced with whitespace & NULs
        assert_eq!(
            normalize_clsid("  84f66100-ff7c-4fb4-b0c0-02cd7fb668fe\0 "),
            Some("{84F66100-FF7C-4FB4-B0C0-02CD7FB668FE}".into())
        );

        // Invalid formats (including non-ASCII UTF-8 with matching byte lengths)
        assert!(parse_guid("").is_none());
        assert!(parse_guid("{not-a-guid}").is_none());
        assert!(parse_guid("{8895b1c6-b41f-4c1c-a562-0d564250836}").is_none());
        assert!(parse_guid("{8895b1c6-b41f-4c1c-a562-0d564250836g}").is_none());
        assert!(parse_guid("{8895b1c6-b41f-4c1c-éé-0d564250836f}").is_none());
        assert!(parse_guid("{8895b1c6-b41f-4c1c-a562-€€€€}").is_none());
    }

    #[test]
    fn bounds_clamping_clips_negative_origins_and_caps_extremes() {
        let normal = clamp_preview_rect(PreviewRect {
            x: 120,
            y: 64,
            width: 800,
            height: 600,
        });
        assert_eq!(
            normal,
            PreviewRect {
                x: 120,
                y: 64,
                width: 800,
                height: 600
            }
        );
        assert!(!is_empty_rect(normal));

        // Negative origin clips visible width/height instead of shifting
        let clipped = clamp_preview_rect(PreviewRect {
            x: -50,
            y: -20,
            width: 300,
            height: 15,
        });
        assert_eq!(
            clipped,
            PreviewRect {
                x: 0,
                y: 0,
                width: 250,
                height: 0
            }
        );
        assert!(is_empty_rect(clipped));

        // Negative dimensions & extreme values clamp safely
        let extreme = clamp_preview_rect(PreviewRect {
            x: 999_999,
            y: 999_999,
            width: -10,
            height: 999_999,
        });
        assert_eq!(
            extreme,
            PreviewRect {
                x: MAX_PREVIEW_DIM,
                y: MAX_PREVIEW_DIM,
                width: 0,
                height: MAX_PREVIEW_DIM
            }
        );
        assert!(is_empty_rect(extreme));
    }

    #[test]
    fn lifecycle_tracker_enforces_unload_before_reattach_and_idempotent_detach() {
        let mut tracker = PreviewLifecycleTracker::new();
        assert_eq!(tracker.state(), &HostLifecycleState::Detached);
        assert!(!tracker.is_attached());

        // Resize while detached is a no-op
        assert_eq!(
            tracker.apply_resize(PreviewRect {
                x: 10,
                y: 10,
                width: 400,
                height: 300
            }),
            None
        );
        assert_eq!(tracker.resize_count(), 0);

        // Attach first file
        let rect1 = PreviewRect {
            x: 100,
            y: 50,
            width: 640,
            height: 480,
        };
        tracker.mark_attached("C:\\a.doc", "{84F66100-FF7C-4FB4-B0C0-02CD7FB668FE}", rect1);
        assert!(tracker.is_attached());
        assert_eq!(tracker.attach_count(), 1);
        assert_eq!(tracker.unload_count(), 0);

        // Resize while attached updates clamped rect
        let rect2 = PreviewRect {
            x: 120,
            y: 60,
            width: 900,
            height: 700,
        };
        assert_eq!(tracker.apply_resize(rect2), Some(rect2));
        assert_eq!(tracker.resize_count(), 1);

        // Re-attaching a second file automatically unloads the first
        tracker.mark_attached("C:\\b.ppt", "{65235197-874B-4A07-BDC5-E65EA825B718}", rect1);
        assert_eq!(tracker.attach_count(), 2);
        assert_eq!(tracker.unload_count(), 1);
        assert_eq!(
            tracker.state(),
            &HostLifecycleState::Attached {
                path: "C:\\b.ppt".into(),
                clsid: "{65235197-874B-4A07-BDC5-E65EA825B718}".into(),
                rect: rect1,
            }
        );

        // First detach unloads; second detach is idempotent
        assert!(tracker.detach());
        assert!(!tracker.is_attached());
        assert_eq!(tracker.unload_count(), 2);
        assert!(!tracker.detach());
        assert_eq!(tracker.unload_count(), 2);
        assert_eq!(tracker.detach_count(), 2);
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_stubs_are_clean_noops() {
        let p = PathBuf::from("/tmp/sample.doc");
        assert_eq!(has_preview_handler(&p), None);
        assert_eq!(
            attach_preview(
                0,
                &p,
                PreviewRect {
                    x: 0,
                    y: 0,
                    width: 400,
                    height: 300
                }
            ),
            Ok(false)
        );
        assert_eq!(
            resize_preview(PreviewRect {
                x: 0,
                y: 0,
                width: 400,
                height: 300
            }),
            Ok(())
        );
        detach_active_preview();
    }
}
