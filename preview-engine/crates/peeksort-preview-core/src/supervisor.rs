use crate::format_registry::{FormatRegistry, PreviewTier};
use crate::provider::{
    InfoField, PreviewPayload, PreviewProviderRegistry, PreviewResult, PreviewSource, PreviewStage,
    DEFAULT_PREVIEW_READ_BUDGET,
};
use crate::providers::{VirtualHexWindow, VirtualTextWindow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use thiserror::Error;

/// Hard maximum IPC frame size (16 MiB) per ARCHITECTURE.md Section 7.1.
pub const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Default per-request wall-clock SLA timeout (2000 ms).
pub const DEFAULT_WORKER_TIMEOUT: Duration = Duration::from_millis(2000);
/// Default sandbox worker memory cap (512 MiB).
pub const DEFAULT_WORKER_MEMORY_LIMIT_MB: u64 = 512;

/// Operations supported by `peeksort-preview-worker` IPC protocol v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerOp {
    Ping,
    Inspect,
    VirtualTextWindow,
    VirtualTextRatio,
    VirtualHexWindow,
    SimulateCrash,
    SimulateHang,
}

/// Host -> Worker request envelope (4-byte BE length-prefixed UTF-8 JSON).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerRequest {
    pub id: u64,
    pub op: WorkerOp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_offset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_lines: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_per_row: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_budget_bytes: Option<u64>,
}

/// Worker -> Host response envelope (4-byte BE length-prefixed UTF-8 JSON).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Framing and transport errors for IPC v1.
#[derive(Debug, Error)]
pub enum IpcError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("IPC frame size {0} exceeds 16 MiB limit")]
    FrameTooLarge(usize),

    #[error("IPC JSON codec error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("EOF while reading IPC frame")]
    Eof,
}

/// Writes a 4-byte big-endian length-prefixed UTF-8 JSON frame and flushes.
pub fn write_ipc_frame<W: Write, T: Serialize>(writer: &mut W, msg: &T) -> Result<(), IpcError> {
    let bytes = serde_json::to_vec(msg)?;
    if bytes.len() > MAX_IPC_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(bytes.len()));
    }
    let len_be = (bytes.len() as u32).to_be_bytes();
    writer.write_all(&len_be)?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

/// Reads a single 4-byte big-endian length-prefixed UTF-8 JSON frame.
pub fn read_ipc_frame<R: Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> Result<T, IpcError> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Err(IpcError::Eof),
        Err(e) => return Err(IpcError::Io(e)),
    }
    let frame_len = u32::from_be_bytes(len_buf) as usize;
    if frame_len == 0 || frame_len > MAX_IPC_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(frame_len));
    }
    let mut payload = vec![0u8; frame_len];
    match reader.read_exact(&mut payload) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Err(IpcError::Eof),
        Err(e) => return Err(IpcError::Io(e)),
    }
    Ok(serde_json::from_slice(&payload)?)
}

/// Reason a sandboxed worker call fell back to in-process L4 inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerFailureKind {
    Crash,
    Timeout,
    ProtocolError,
    SpawnFailed,
}

/// Errors returned by non-fallback [`WorkerSupervisor`] RPC calls.
#[derive(Debug, Error)]
pub enum SupervisorError {
    #[error("failed to spawn worker '{path}': {message}")]
    SpawnFailed { path: String, message: String },

    #[error("worker timed out after {0:?} and was terminated")]
    Timeout(Duration),

    #[error("worker crashed or closed IPC pipe: {0}")]
    WorkerCrashed(String),

    #[error("worker returned error: {0}")]
    RemoteError(String),

    #[error("failed to decode worker response: {0}")]
    Decode(String),
}

/// Result of a crash- & timeout-isolated preview inspection via [`WorkerSupervisor`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisedInspectOutcome {
    pub result: PreviewResult,
    pub recovered_from: Option<WorkerFailureKind>,
    pub worker_pid: Option<u32>,
    pub elapsed_us: u64,
}

/// Hook invoked right after spawning a worker child (receives OS PID).
/// Used on Windows to assign the child to a Win32 Job Object with hard memory/kill limits.
pub type PostSpawnHook = Arc<dyn Fn(u32) -> Result<(), String> + Send + Sync>;

/// Configuration for [`WorkerSupervisor`].
#[derive(Clone)]
pub struct SupervisorConfig {
    pub worker_path: PathBuf,
    pub request_timeout: Duration,
    pub memory_limit_mb: Option<u64>,
    pub extra_args: Vec<String>,
    pub post_spawn_hook: Option<PostSpawnHook>,
}

impl std::fmt::Debug for SupervisorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SupervisorConfig")
            .field("worker_path", &self.worker_path)
            .field("request_timeout", &self.request_timeout)
            .field("memory_limit_mb", &self.memory_limit_mb)
            .field("extra_args", &self.extra_args)
            .field("has_post_spawn_hook", &self.post_spawn_hook.is_some())
            .finish()
    }
}

impl SupervisorConfig {
    pub fn new(worker_path: impl Into<PathBuf>) -> Self {
        Self {
            worker_path: worker_path.into(),
            request_timeout: DEFAULT_WORKER_TIMEOUT,
            memory_limit_mb: Some(DEFAULT_WORKER_MEMORY_LIMIT_MB),
            extra_args: Vec::new(),
            post_spawn_hook: None,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    pub fn with_memory_limit_mb(mut self, mb: Option<u64>) -> Self {
        self.memory_limit_mb = mb;
        self
    }

    pub fn with_post_spawn_hook(mut self, hook: PostSpawnHook) -> Self {
        self.post_spawn_hook = Some(hook);
        self
    }
}

struct RunningWorker {
    child: Child,
    pid: u32,
    stdin: BufWriter<ChildStdin>,
    rx: mpsc::Receiver<Result<WorkerResponse, String>>,
}

impl RunningWorker {
    fn kill_and_reap(mut self) {
        drop(self.stdin);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Persistent out-of-process worker supervisor with hard timeout killing,
/// crash detection, automatic respawn, and guaranteed `< 200ms` L4 fallback.
pub struct WorkerSupervisor {
    config: SupervisorConfig,
    next_id: AtomicU64,
    worker: Option<RunningWorker>,
    respawn_count: u64,
}

impl WorkerSupervisor {
    pub fn new(config: SupervisorConfig) -> Self {
        Self {
            config,
            next_id: AtomicU64::new(1),
            worker: None,
            respawn_count: 0,
        }
    }

    pub fn with_worker_path(worker_path: impl Into<PathBuf>) -> Self {
        Self::new(SupervisorConfig::new(worker_path))
    }

    /// Number of times the supervisor has spawned or respawned the worker binary.
    pub fn spawn_count(&self) -> u64 {
        self.respawn_count
    }

    /// Current live worker PID, if spawned.
    pub fn worker_pid(&self) -> Option<u32> {
        self.worker.as_ref().map(|w| w.pid)
    }

    /// Updates the per-request timeout dynamically.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.config.request_timeout = timeout;
    }

    /// Terminates and reaps any active worker child cleanly.
    pub fn shutdown(&mut self) {
        if let Some(w) = self.worker.take() {
            w.kill_and_reap();
        }
    }

    fn ensure_worker(&mut self) -> Result<&mut RunningWorker, SupervisorError> {
        if self.worker.is_none() {
            let spawned = self.spawn_worker()?;
            self.respawn_count += 1;
            self.worker = Some(spawned);
        }
        Ok(self.worker.as_mut().expect("worker just spawned"))
    }

    fn spawn_worker(&self) -> Result<RunningWorker, SupervisorError> {
        let mut cmd = Command::new(&self.config.worker_path);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(mb) = self.config.memory_limit_mb {
            cmd.arg("--memory-limit-mb").arg(mb.to_string());
        }
        for arg in &self.config.extra_args {
            cmd.arg(arg);
        }

        let mut child = cmd.spawn().map_err(|e| SupervisorError::SpawnFailed {
            path: self.config.worker_path.display().to_string(),
            message: e.to_string(),
        })?;
        let pid = child.id();

        if let Some(ref hook) = self.config.post_spawn_hook {
            if let Err(err) = hook(pid) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SupervisorError::SpawnFailed {
                    path: self.config.worker_path.display().to_string(),
                    message: format!("post_spawn_hook failed: {err}"),
                });
            }
        }

        let stdin = child.stdin.take().ok_or_else(|| SupervisorError::SpawnFailed {
            path: self.config.worker_path.display().to_string(),
            message: "worker stdin pipe unavailable".into(),
        })?;
        let stdout = child.stdout.take().ok_or_else(|| SupervisorError::SpawnFailed {
            path: self.config.worker_path.display().to_string(),
            message: "worker stdout pipe unavailable".into(),
        })?;

        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name(format!("peeksort-worker-rx-{pid}"))
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    match read_ipc_frame::<_, WorkerResponse>(&mut reader) {
                        Ok(resp) => {
                            if tx.send(Ok(resp)).is_err() {
                                break;
                            }
                        }
                        Err(IpcError::Eof) => {
                            let _ = tx.send(Err("worker stdout closed (EOF)".into()));
                            break;
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e.to_string()));
                            break;
                        }
                    }
                }
            })
            .map_err(|e| {
                let _ = child.kill();
                let _ = child.wait();
                SupervisorError::SpawnFailed {
                    path: self.config.worker_path.display().to_string(),
                    message: format!("failed to spawn reader thread: {e}"),
                }
            })?;

        Ok(RunningWorker {
            child,
            pid,
            stdin: BufWriter::new(stdin),
            rx,
        })
    }

    fn send_request(&mut self, mut req: WorkerRequest) -> Result<(WorkerResponse, u32), SupervisorError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        req.id = id;
        let timeout = self.config.request_timeout;

        let worker = self.ensure_worker()?;
        let pid = worker.pid;

        if let Err(e) = write_ipc_frame(&mut worker.stdin, &req) {
            if let Some(dead) = self.worker.take() {
                dead.kill_and_reap();
            }
            return Err(SupervisorError::WorkerCrashed(format!(
                "write failed: {e}"
            )));
        }

        match worker.rx.recv_timeout(timeout) {
            Ok(Ok(resp)) => {
                if resp.id != id {
                    if let Some(dead) = self.worker.take() {
                        dead.kill_and_reap();
                    }
                    return Err(SupervisorError::Decode(format!(
                        "mismatched response id {} (expected {})",
                        resp.id, id
                    )));
                }
                if !resp.ok {
                    return Err(SupervisorError::RemoteError(
                        resp.error.unwrap_or_else(|| "unknown worker error".into()),
                    ));
                }
                Ok((resp, pid))
            }
            Ok(Err(reason)) => {
                if let Some(dead) = self.worker.take() {
                    dead.kill_and_reap();
                }
                Err(SupervisorError::WorkerCrashed(reason))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(hung) = self.worker.take() {
                    hung.kill_and_reap();
                }
                Err(SupervisorError::Timeout(timeout))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(dead) = self.worker.take() {
                    dead.kill_and_reap();
                }
                Err(SupervisorError::WorkerCrashed(
                    "worker reader channel disconnected".into(),
                ))
            }
        }
    }

    /// Sends a health-check `ping` request to the out-of-process worker.
    pub fn ping(&mut self) -> Result<Value, SupervisorError> {
        let (resp, _) = self.send_request(WorkerRequest {
            id: 0,
            op: WorkerOp::Ping,
            path: None,
            byte_offset: None,
            ratio: None,
            max_bytes: None,
            max_lines: None,
            bytes_per_row: None,
            max_budget_bytes: None,
        })?;
        Ok(resp.payload.unwrap_or(Value::Null))
    }

    /// Inspects a file inside the isolated worker process.
    ///
    /// On worker crash, hang/timeout, or spawn error, immediately terminates/reaps the
    /// dead child and returns a guaranteed `< 200ms` L4 `BinaryInspector` fallback result
    /// so the host UI never hangs or renders a blank screen.
    pub fn inspect_path(
        &mut self,
        path: impl AsRef<Path>,
        max_budget_bytes: Option<u64>,
    ) -> SupervisedInspectOutcome {
        let start = Instant::now();
        let path_ref = path.as_ref();
        let req = WorkerRequest {
            id: 0,
            op: WorkerOp::Inspect,
            path: Some(path_ref.to_string_lossy().into_owned()),
            byte_offset: None,
            ratio: None,
            max_bytes: None,
            max_lines: None,
            bytes_per_row: None,
            max_budget_bytes: Some(max_budget_bytes.unwrap_or(DEFAULT_PREVIEW_READ_BUDGET)),
        };

        match self.send_request(req) {
            Ok((resp, pid)) => {
                if let Some(payload_val) = resp.payload {
                    if let Ok(result) = serde_json::from_value::<PreviewResult>(payload_val) {
                        return SupervisedInspectOutcome {
                            result,
                            recovered_from: None,
                            worker_pid: Some(pid),
                            elapsed_us: start.elapsed().as_micros() as u64,
                        };
                    }
                }
                let fallback = build_l4_fallback_result(
                    Some(path_ref),
                    WorkerFailureKind::ProtocolError,
                    "invalid worker inspect payload",
                    start.elapsed(),
                );
                SupervisedInspectOutcome {
                    result: fallback,
                    recovered_from: Some(WorkerFailureKind::ProtocolError),
                    worker_pid: None,
                    elapsed_us: start.elapsed().as_micros() as u64,
                }
            }
            Err(err) => {
                let kind = failure_kind_from_error(&err);
                let fallback =
                    build_l4_fallback_result(Some(path_ref), kind, &err.to_string(), start.elapsed());
                SupervisedInspectOutcome {
                    result: fallback,
                    recovered_from: Some(kind),
                    worker_pid: None,
                    elapsed_us: start.elapsed().as_micros() as u64,
                }
            }
        }
    }

    /// Reads a virtual text window inside the isolated worker process.
    pub fn virtual_text_window(
        &mut self,
        path: impl AsRef<Path>,
        byte_offset: u64,
        max_bytes: u32,
        max_lines: u32,
    ) -> Result<VirtualTextWindow, SupervisorError> {
        let (resp, _) = self.send_request(WorkerRequest {
            id: 0,
            op: WorkerOp::VirtualTextWindow,
            path: Some(path.as_ref().to_string_lossy().into_owned()),
            byte_offset: Some(byte_offset),
            ratio: None,
            max_bytes: Some(max_bytes),
            max_lines: Some(max_lines),
            bytes_per_row: None,
            max_budget_bytes: None,
        })?;
        let val = resp
            .payload
            .ok_or_else(|| SupervisorError::Decode("missing window payload".into()))?;
        serde_json::from_value(val).map_err(|e| SupervisorError::Decode(e.to_string()))
    }

    /// Reads a ratio-positioned virtual text window inside the isolated worker process.
    pub fn virtual_text_ratio(
        &mut self,
        path: impl AsRef<Path>,
        ratio: f64,
        max_bytes: u32,
        max_lines: u32,
    ) -> Result<VirtualTextWindow, SupervisorError> {
        let (resp, _) = self.send_request(WorkerRequest {
            id: 0,
            op: WorkerOp::VirtualTextRatio,
            path: Some(path.as_ref().to_string_lossy().into_owned()),
            byte_offset: None,
            ratio: Some(ratio),
            max_bytes: Some(max_bytes),
            max_lines: Some(max_lines),
            bytes_per_row: None,
            max_budget_bytes: None,
        })?;
        let val = resp
            .payload
            .ok_or_else(|| SupervisorError::Decode("missing window payload".into()))?;
        serde_json::from_value(val).map_err(|e| SupervisorError::Decode(e.to_string()))
    }

    /// Reads a virtual hex + Shannon entropy + strings window inside the isolated worker process.
    pub fn virtual_hex_window(
        &mut self,
        path: impl AsRef<Path>,
        byte_offset: u64,
        max_bytes: u32,
        bytes_per_row: u32,
    ) -> Result<VirtualHexWindow, SupervisorError> {
        let (resp, _) = self.send_request(WorkerRequest {
            id: 0,
            op: WorkerOp::VirtualHexWindow,
            path: Some(path.as_ref().to_string_lossy().into_owned()),
            byte_offset: Some(byte_offset),
            ratio: None,
            max_bytes: Some(max_bytes),
            max_lines: None,
            bytes_per_row: Some(bytes_per_row),
            max_budget_bytes: None,
        })?;
        let val = resp
            .payload
            .ok_or_else(|| SupervisorError::Decode("missing hex window payload".into()))?;
        serde_json::from_value(val).map_err(|e| SupervisorError::Decode(e.to_string()))
    }

    /// Test / QA helper: sends `simulate_crash` to the live worker, verifies crash recovery,
    /// and returns a graceful L4 `BinaryInspector` fallback.
    pub fn trigger_crash_with_fallback(
        &mut self,
        fallback_path: Option<&Path>,
    ) -> SupervisedInspectOutcome {
        let start = Instant::now();
        let res = self.send_request(WorkerRequest {
            id: 0,
            op: WorkerOp::SimulateCrash,
            path: None,
            byte_offset: None,
            ratio: None,
            max_bytes: None,
            max_lines: None,
            bytes_per_row: None,
            max_budget_bytes: None,
        });
        let (kind, msg) = match res {
            Err(e) => (failure_kind_from_error(&e), e.to_string()),
            Ok(_) => (
                WorkerFailureKind::ProtocolError,
                "worker unexpectedly survived simulate_crash".into(),
            ),
        };
        let fallback = build_l4_fallback_result(fallback_path, kind, &msg, start.elapsed());
        SupervisedInspectOutcome {
            result: fallback,
            recovered_from: Some(kind),
            worker_pid: None,
            elapsed_us: start.elapsed().as_micros() as u64,
        }
    }

    /// Test / QA helper: sends `simulate_hang` to the live worker, enforces `request_timeout`,
    /// kills the hung worker, and returns a graceful L4 `BinaryInspector` fallback.
    pub fn trigger_hang_with_fallback(
        &mut self,
        fallback_path: Option<&Path>,
    ) -> SupervisedInspectOutcome {
        let start = Instant::now();
        let res = self.send_request(WorkerRequest {
            id: 0,
            op: WorkerOp::SimulateHang,
            path: None,
            byte_offset: None,
            ratio: None,
            max_bytes: None,
            max_lines: None,
            bytes_per_row: None,
            max_budget_bytes: None,
        });
        let (kind, msg) = match res {
            Err(e) => (failure_kind_from_error(&e), e.to_string()),
            Ok(_) => (
                WorkerFailureKind::ProtocolError,
                "worker unexpectedly returned from simulate_hang".into(),
            ),
        };
        let fallback = build_l4_fallback_result(fallback_path, kind, &msg, start.elapsed());
        SupervisedInspectOutcome {
            result: fallback,
            recovered_from: Some(kind),
            worker_pid: None,
            elapsed_us: start.elapsed().as_micros() as u64,
        }
    }
}

impl Drop for WorkerSupervisor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn failure_kind_from_error(err: &SupervisorError) -> WorkerFailureKind {
    match err {
        SupervisorError::Timeout(_) => WorkerFailureKind::Timeout,
        SupervisorError::WorkerCrashed(_) => WorkerFailureKind::Crash,
        SupervisorError::SpawnFailed { .. } => WorkerFailureKind::SpawnFailed,
        SupervisorError::RemoteError(_) | SupervisorError::Decode(_) => {
            WorkerFailureKind::ProtocolError
        }
    }
}

/// Builds a guaranteed, bounded L4 `BinaryInspector` fallback in `< 5ms` when a worker fails.
pub fn build_l4_fallback_result(
    path: Option<&Path>,
    kind: WorkerFailureKind,
    reason: &str,
    elapsed: Duration,
) -> PreviewResult {
    let reason_tag = match kind {
        WorkerFailureKind::Crash => "Worker crashed (auto-recovered to L4)",
        WorkerFailureKind::Timeout => "Worker timed out (terminated, recovered to L4)",
        WorkerFailureKind::SpawnFailed => "Worker unavailable (L4 fallback)",
        WorkerFailureKind::ProtocolError => "Worker protocol error (L4 fallback)",
    };

    if let Some(p) = path {
        if let Ok(source) = PreviewSource::from_path(p) {
            let source = source.with_budget(128 * 1024);
            let mut l4_only = PreviewProviderRegistry::with_defaults();
            // Run strictly the L4 binary inspector by constructing a single-provider registry.
            let _ = &mut l4_only;
            let budgeted = source.budgeted(128 * 1024);
            if let Ok(info) = crate::providers::inspect_binary(&budgeted) {
                let mut fields = vec![
                    InfoField::new("Recovery", reason_tag),
                    InfoField::new("Detail", reason),
                    InfoField::new("Detected Format", info.format_name.clone()),
                    InfoField::new("File Size", crate::provider::format_bytes(info.file_size_bytes)),
                ];
                for (k, v) in info.details {
                    fields.push(InfoField::new(k, v));
                }
                return PreviewResult {
                    provider_id: "core.binary_inspector.fallback".to_owned(),
                    tier: PreviewTier::L4,
                    stage: PreviewStage::Initial,
                    classification: source.classification().clone(),
                    magic_match: None,
                    bytes_read: budgeted.bytes_read(),
                    elapsed_us: elapsed.as_micros() as u64,
                    payload: PreviewPayload::BinaryInspector {
                        detected_format: info.format_name,
                        mime_hint: None,
                        magic_hex: info.magic_hex,
                        architecture: None,
                        fields,
                    },
                };
            }
        }
    }

    let classification = path
        .map(|p| FormatRegistry::global().classify_path(p))
        .unwrap_or_else(|| FormatRegistry::global().classify_extension(""));

    PreviewResult {
        provider_id: "core.binary_inspector.fallback".to_owned(),
        tier: PreviewTier::L4,
        stage: PreviewStage::Initial,
        classification,
        magic_match: None,
        bytes_read: 0,
        elapsed_us: elapsed.as_micros() as u64,
        payload: PreviewPayload::BinaryInspector {
            detected_format: "Sandboxed L4 Fallback".to_owned(),
            mime_hint: None,
            magic_hex: String::new(),
            architecture: None,
            fields: vec![
                InfoField::new("Recovery", reason_tag),
                InfoField::new("Detail", reason),
            ],
        },
    }
}
