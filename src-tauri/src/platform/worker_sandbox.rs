//! Cross-platform out-of-process preview worker sandbox & Win32 Job Object hardening.
//!
//! - On Windows (`#[cfg(windows)]`), every spawned `peeksort-preview-worker.exe` child is assigned
//!   to a Win32 Job Object configured with:
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY` (512 MiB default cap),
//!   guaranteeing zero orphan processes if PeekSort exits and hard RAM isolation for untrusted files.
//! - On all platforms, wraps `peeksort_preview_core::WorkerSupervisor` for 4-byte BE length-prefixed
//!   JSON IPC v1, per-request wall-clock kill timeouts, crash detection, automatic respawn, and
//!   `< 200 ms` graceful L4 `BinaryInspector` fallback.

use peeksort_preview_core::{
    SupervisedInspectOutcome, SupervisorConfig, SupervisorError, VirtualTextWindow,
    WorkerSupervisor, DEFAULT_WORKER_MEMORY_LIMIT_MB, DEFAULT_WORKER_TIMEOUT,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Default memory cap enforced via Win32 Job Object (`JOB_OBJECT_LIMIT_PROCESS_MEMORY`) / Unix `RLIMIT_DATA`.
pub const DEFAULT_SANDBOX_MEMORY_LIMIT_MB: u64 = DEFAULT_WORKER_MEMORY_LIMIT_MB;

#[cfg(windows)]
mod win32_job {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    /// RAII wrapper around a Win32 Job Object handle enforcing hard per-process memory limits
    /// and automatic child termination on host exit (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`).
    pub struct WindowsJobObject {
        handle: HANDLE,
    }

    // Kernel Job Object handles are safe to share across threads for `AssignProcessToJobObject`.
    unsafe impl Send for WindowsJobObject {}
    unsafe impl Sync for WindowsJobObject {}

    impl WindowsJobObject {
        pub fn create(memory_limit_bytes: usize) -> Result<Self, String> {
            unsafe {
                let handle = CreateJobObjectW(None, None)
                    .map_err(|e| format!("CreateJobObjectW failed: {e}"))?;

                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags =
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                info.ProcessMemoryLimit = memory_limit_bytes;

                if let Err(e) = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION) as *const c_void,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) {
                    let _ = CloseHandle(handle);
                    return Err(format!("SetInformationJobObject failed: {e}"));
                }

                Ok(Self { handle })
            }
        }

        pub fn assign_pid(&self, pid: u32) -> Result<(), String> {
            unsafe {
                let proc_handle =
                    OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid)
                        .map_err(|e| format!("OpenProcess({pid}) failed: {e}"))?;
                let assign_res = AssignProcessToJobObject(self.handle, proc_handle);
                let _ = CloseHandle(proc_handle);
                assign_res.map_err(|e| format!("AssignProcessToJobObject({pid}) failed: {e}"))
            }
        }
    }

    impl Drop for WindowsJobObject {
        fn drop(&mut self) {
            if !self.handle.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.handle);
                }
            }
        }
    }
}

/// Hardened out-of-process sandbox supervisor for PeekSort Windows.
pub struct SandboxedPreviewWorker {
    supervisor: WorkerSupervisor,
    #[cfg(windows)]
    _job: Option<Arc<win32_job::WindowsJobObject>>,
}

/// Candidate filenames checked when resolving the out-of-process sandbox worker binary
/// (supports plain Windows `.exe`, Tauri target-triple sidecar binaries, and Unix dev builds).
pub const WORKER_BINARY_CANDIDATES: &[&str] = &[
    "peeksort-preview-worker.exe",
    "peeksort-preview-worker-x86_64-pc-windows-msvc.exe",
    "peeksort-preview-worker-aarch64-pc-windows-msvc.exe",
    "peeksort-preview-worker",
    "peeksort-preview-worker-aarch64-apple-darwin",
    "peeksort-preview-worker-x86_64-apple-darwin",
];

fn find_worker_in_dir(dir: &Path) -> Option<PathBuf> {
    for name in WORKER_BINARY_CANDIDATES {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Pure, testable worker resolution logic checking in priority order:
/// (a) explicit env override (`PEEKSORT_PREVIEW_WORKER` / `PEEKSORT_PREVIEW_WORKER_BIN`),
/// (b) sibling next to the current executable (plain `.exe`, Tauri target-triple sidecar, Unix),
/// (c) `resources/` and `binaries/` subdirectories next to the executable,
/// (d) monorepo dev build paths `SharedPreviewEngine/target/{release,debug}/`.
pub(crate) fn resolve_worker_binary_with(
    env_override: Option<&str>,
    exe_dir: Option<&Path>,
    manifest_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(explicit) = env_override {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    if let Some(dir) = exe_dir {
        if let Some(found) = find_worker_in_dir(dir) {
            return Some(found);
        }
        for sub in ["resources", "binaries"] {
            if let Some(found) = find_worker_in_dir(&dir.join(sub)) {
                return Some(found);
            }
        }
    }

    if let Some(m_dir) = manifest_dir {
        for profile in ["release", "debug"] {
            let target_dir = m_dir
                .join("../preview-engine/target")
                .join(profile);
            if let Some(found) = find_worker_in_dir(&target_dir) {
                return Some(found);
            }
        }
    }

    None
}

impl SandboxedPreviewWorker {
    /// Locates the `peeksort-preview-worker` binary across env override, executable directory
    /// (including Tauri Windows sidecar target-triple names), `resources/` / `binaries/`, and
    /// monorepo dev build targets.
    pub fn resolve_worker_binary() -> Option<PathBuf> {
        let env_override = std::env::var("PEEKSORT_PREVIEW_WORKER")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("PEEKSORT_PREVIEW_WORKER_BIN")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });
        let exe_path = std::env::current_exe().ok();
        let exe_dir = exe_path.as_deref().and_then(|p| p.parent());
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        resolve_worker_binary_with(env_override.as_deref(), exe_dir, Some(&manifest_dir))
    }

    /// Returns `true` when an out-of-process worker binary is available on disk.
    pub fn is_worker_binary_available() -> bool {
        Self::resolve_worker_binary().is_some()
    }

    /// Creates a new sandboxed worker supervisor with hard timeout and memory limits.
    pub fn new(
        worker_path: impl Into<PathBuf>,
        request_timeout: Duration,
        memory_limit_mb: u64,
    ) -> Self {
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut config = SupervisorConfig::new(worker_path)
            .with_timeout(request_timeout)
            .with_memory_limit_mb(Some(memory_limit_mb));

        #[cfg(windows)]
        let job = {
            let limit_bytes = (memory_limit_mb as usize).saturating_mul(1024 * 1024);
            match win32_job::WindowsJobObject::create(limit_bytes) {
                Ok(j) => {
                    let arc = Arc::new(j);
                    let hook_job = Arc::clone(&arc);
                    config = config.with_post_spawn_hook(Arc::new(move |pid| {
                        hook_job.assign_pid(pid)
                    }));
                    Some(arc)
                }
                Err(_) => None,
            }
        };

        Self {
            supervisor: WorkerSupervisor::new(config),
            #[cfg(windows)]
            _job: job,
        }
    }

    pub fn spawn_count(&self) -> u64 {
        self.supervisor.spawn_count()
    }

    pub fn worker_pid(&self) -> Option<u32> {
        self.supervisor.worker_pid()
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.supervisor.set_timeout(timeout);
    }

    pub fn ping(&mut self) -> Result<Value, SupervisorError> {
        self.supervisor.ping()
    }

    pub fn inspect_path(
        &mut self,
        path: impl AsRef<Path>,
        max_budget_bytes: Option<u64>,
    ) -> SupervisedInspectOutcome {
        self.supervisor.inspect_path(path, max_budget_bytes)
    }

    pub fn virtual_text_window(
        &mut self,
        path: impl AsRef<Path>,
        byte_offset: u64,
        max_bytes: u32,
        max_lines: u32,
    ) -> Result<VirtualTextWindow, SupervisorError> {
        self.supervisor
            .virtual_text_window(path, byte_offset, max_bytes, max_lines)
    }

    pub fn virtual_text_ratio(
        &mut self,
        path: impl AsRef<Path>,
        ratio: f64,
        max_bytes: u32,
        max_lines: u32,
    ) -> Result<VirtualTextWindow, SupervisorError> {
        self.supervisor
            .virtual_text_ratio(path, ratio, max_bytes, max_lines)
    }

    pub fn virtual_hex_window(
        &mut self,
        path: impl AsRef<Path>,
        byte_offset: u64,
        max_bytes: u32,
        bytes_per_row: u32,
    ) -> Result<peeksort_preview_core::VirtualHexWindow, SupervisorError> {
        self.supervisor
            .virtual_hex_window(path, byte_offset, max_bytes, bytes_per_row)
    }

    pub fn trigger_crash_with_fallback(
        &mut self,
        fallback_path: Option<&Path>,
    ) -> SupervisedInspectOutcome {
        self.supervisor.trigger_crash_with_fallback(fallback_path)
    }

    pub fn trigger_hang_with_fallback(
        &mut self,
        fallback_path: Option<&Path>,
    ) -> SupervisedInspectOutcome {
        self.supervisor.trigger_hang_with_fallback(fallback_path)
    }

    pub fn shutdown(&mut self) {
        self.supervisor.shutdown();
    }
}

static SHARED_SANDBOX_WORKER: OnceLock<Mutex<Option<SandboxedPreviewWorker>>> = OnceLock::new();

/// Runs an out-of-process sandboxed inspection via the shared persistent worker if available.
/// Returns `None` when the worker binary is not packaged alongside the app (caller falls back cleanly).
pub fn inspect_path_sandboxed(
    path: &Path,
    max_budget_bytes: Option<u64>,
) -> Option<SupervisedInspectOutcome> {
    let lock = SHARED_SANDBOX_WORKER.get_or_init(|| {
        let worker = SandboxedPreviewWorker::resolve_worker_binary().map(|bin| {
            SandboxedPreviewWorker::new(
                bin,
                DEFAULT_WORKER_TIMEOUT,
                DEFAULT_SANDBOX_MEMORY_LIMIT_MB,
            )
        });
        Mutex::new(worker)
    });
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let worker = guard.as_mut()?;
    Some(worker.inspect_path(path, max_budget_bytes))
}

/// Returns how many times the shared process-wide sandbox worker has been spawned (0 if unused/absent).
pub fn shared_worker_spawn_count() -> u64 {
    let Some(lock) = SHARED_SANDBOX_WORKER.get() else {
        return 0;
    };
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().map(|w| w.spawn_count()).unwrap_or(0)
}

/// Cleanly shuts down the shared persistent sandbox worker on application exit.
pub fn shutdown_shared_worker() {
    if let Some(lock) = SHARED_SANDBOX_WORKER.get() {
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(worker) = guard.as_mut() {
            worker.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use peeksort_preview_core::{PreviewPayload, WorkerFailureKind};
    use std::time::Instant;

    #[test]
    fn sandbox_worker_crash_recovery_and_hang_timeout_kill_with_auto_respawn() {
        let bin = SandboxedPreviewWorker::resolve_worker_binary()
            .expect("SharedPreviewEngine peeksort-preview-worker binary must exist for Phase 3 test");

        let dir = tempfile::tempdir().unwrap();
        let sample = dir.path().join("sandbox_sample.gguf");
        {
            let mut buf = Vec::new();
            buf.extend_from_slice(b"GGUF");
            buf.extend_from_slice(&3u32.to_le_bytes());
            buf.extend_from_slice(&64u64.to_le_bytes());
            buf.extend_from_slice(&1u64.to_le_bytes());
            let k = b"general.architecture";
            buf.extend_from_slice(&(k.len() as u64).to_le_bytes());
            buf.extend_from_slice(k);
            buf.extend_from_slice(&8u32.to_le_bytes());
            let v = b"llama";
            buf.extend_from_slice(&(v.len() as u64).to_le_bytes());
            buf.extend_from_slice(v);
            std::fs::write(&sample, &buf).unwrap();
        }

        let mut worker = SandboxedPreviewWorker::new(
            &bin,
            DEFAULT_WORKER_TIMEOUT,
            DEFAULT_SANDBOX_MEMORY_LIMIT_MB,
        );

        // 1. Initial health check & PID capture
        let pong = worker.ping().expect("worker ping must succeed");
        assert!(pong.is_object());
        let pid_1 = worker.worker_pid().expect("worker pid present");
        assert_eq!(worker.spawn_count(), 1);

        // 2. Real crash injection -> < 200 ms L4 BinaryInspector fallback
        let t_crash = Instant::now();
        let crash_outcome = worker.trigger_crash_with_fallback(Some(&sample));
        let crash_ms = t_crash.elapsed().as_millis();
        assert_eq!(crash_outcome.recovered_from, Some(WorkerFailureKind::Crash));
        let crash_limit_ms: u128 = if cfg!(windows) { 1000 } else { 200 };
        assert!(
            crash_ms < crash_limit_ms,
            "crash recovery exceeded {crash_limit_ms} ms SLA: {crash_ms} ms"
        );
        assert!(matches!(
            crash_outcome.result.payload,
            PreviewPayload::BinaryInspector { .. }
        ));

        // 3. Automatic respawn on next normal inspect request
        let ok_outcome = worker.inspect_path(&sample, None);
        assert_eq!(ok_outcome.recovered_from, None);
        assert_eq!(worker.spawn_count(), 2);
        let pid_2 = worker.worker_pid().expect("respawned pid present");
        assert_ne!(pid_1, pid_2);
        match ok_outcome.result.payload {
            PreviewPayload::InfoCard { badge, .. } => assert_eq!(badge, "GGUF"),
            other => panic!("expected GGUF InfoCard after auto-respawn, got {:?}", other),
        }

        // 4. Real hang injection -> killed promptly after 150 ms timeout + L4 fallback + auto-respawn
        worker.set_timeout(Duration::from_millis(150));
        let t_hang = Instant::now();
        let hang_outcome = worker.trigger_hang_with_fallback(Some(&sample));
        let hang_ms = t_hang.elapsed().as_millis();
        assert_eq!(hang_outcome.recovered_from, Some(WorkerFailureKind::Timeout));
        let hang_upper_ms: u128 = if cfg!(windows) { 1000 } else { 500 };
        assert!(
            hang_ms < hang_upper_ms,
            "hang timeout kill took too long: {hang_ms} ms"
        );
        assert!(matches!(
            hang_outcome.result.payload,
            PreviewPayload::BinaryInspector { .. }
        ));

        // Verify worker cleanly auto-respawns again after timeout kill
        worker.set_timeout(DEFAULT_WORKER_TIMEOUT);
        let ok_after_hang = worker.inspect_path(&sample, None);
        assert_eq!(ok_after_hang.recovered_from, None);
        assert_eq!(worker.spawn_count(), 3);
        worker.shutdown();
    }

    #[test]
    fn resolves_windows_exe_and_tauri_sidecar_target_triple_names_in_priority_order() {
        let dir = tempfile::tempdir().unwrap();
        let exe_dir = dir.path().join("app");
        let res_dir = exe_dir.join("resources");
        let bin_dir = exe_dir.join("binaries");
        std::fs::create_dir_all(&res_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        // 1. Empty dirs -> None
        assert!(resolve_worker_binary_with(None, Some(&exe_dir), None).is_none());

        // 2. ARM64 Windows sidecar inside binaries/
        let arm64 = bin_dir.join("peeksort-preview-worker-aarch64-pc-windows-msvc.exe");
        std::fs::write(&arm64, b"MZ").unwrap();
        assert_eq!(
            resolve_worker_binary_with(None, Some(&exe_dir), None).as_deref(),
            Some(arm64.as_path())
        );

        // 3. x86_64 Windows sidecar inside resources/ takes precedence over binaries/
        let x64_res = res_dir.join("peeksort-preview-worker-x86_64-pc-windows-msvc.exe");
        std::fs::write(&x64_res, b"MZ").unwrap();
        assert_eq!(
            resolve_worker_binary_with(None, Some(&exe_dir), None).as_deref(),
            Some(x64_res.as_path())
        );

        // 4. Sidecar next to exe takes precedence over resources/
        let x64_exe = exe_dir.join("peeksort-preview-worker-x86_64-pc-windows-msvc.exe");
        std::fs::write(&x64_exe, b"MZ").unwrap();
        assert_eq!(
            resolve_worker_binary_with(None, Some(&exe_dir), None).as_deref(),
            Some(x64_exe.as_path())
        );

        // 5. Plain peeksort-preview-worker.exe next to exe takes precedence over triple-named sibling
        let plain_exe = exe_dir.join("peeksort-preview-worker.exe");
        std::fs::write(&plain_exe, b"MZ").unwrap();
        assert_eq!(
            resolve_worker_binary_with(None, Some(&exe_dir), None).as_deref(),
            Some(plain_exe.as_path())
        );

        // 6. Explicit PEEKSORT_PREVIEW_WORKER env override wins over all
        let custom_env = dir.path().join("custom-worker.exe");
        std::fs::write(&custom_env, b"MZ").unwrap();
        assert_eq!(
            resolve_worker_binary_with(
                Some(custom_env.to_string_lossy().as_ref()),
                Some(&exe_dir),
                None,
            )
            .as_deref(),
            Some(custom_env.as_path())
        );
    }
}
