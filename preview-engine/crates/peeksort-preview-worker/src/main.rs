use peeksort_preview_core::providers::{
    VirtualHexInspector, VirtualTextOptions, VirtualTextViewportProvider,
    DEFAULT_HEX_BYTES_PER_ROW, DEFAULT_HEX_WINDOW_BYTES, DEFAULT_VIRTUAL_TEXT_MAX_LINES,
    DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES, MAX_HEX_WINDOW_BYTES, MAX_VIRTUAL_TEXT_WINDOW_BYTES,
};
use peeksort_preview_core::supervisor::{
    read_ipc_frame, write_ipc_frame, IpcError, WorkerOp, WorkerRequest, WorkerResponse,
};
use peeksort_preview_core::{
    BudgetedByteSource, FileByteSource, PreviewProviderRegistry, PreviewSource,
    DEFAULT_PREVIEW_READ_BUDGET,
};
use serde_json::json;
use std::io::{self, BufReader, BufWriter};
use std::panic::{self, AssertUnwindSafe};
use std::thread;
use std::time::Duration;

fn main() {
    apply_optional_memory_guard();

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let registry = PreviewProviderRegistry::with_defaults();

    loop {
        let req: WorkerRequest = match read_ipc_frame(&mut reader) {
            Ok(req) => req,
            Err(IpcError::Eof) => break,
            Err(e) => {
                let err_resp = WorkerResponse {
                    id: 0,
                    ok: false,
                    payload: None,
                    error: Some(format!("ipc read error: {e}")),
                };
                let _ = write_ipc_frame(&mut writer, &err_resp);
                break;
            }
        };

        // Intentional crash injection for supervisor recovery testing (must bypass catch_unwind).
        if req.op == WorkerOp::SimulateCrash {
            std::process::abort();
        }

        let id = req.id;
        let resp = match panic::catch_unwind(AssertUnwindSafe(|| handle_request(&registry, req))) {
            Ok(r) => r,
            Err(_) => WorkerResponse {
                id,
                ok: false,
                payload: None,
                error: Some("worker panicked while handling request".into()),
            },
        };

        if write_ipc_frame(&mut writer, &resp).is_err() {
            break;
        }
    }
}

fn handle_request(registry: &PreviewProviderRegistry, req: WorkerRequest) -> WorkerResponse {
    let id = req.id;
    match req.op {
        WorkerOp::Ping => WorkerResponse {
            id,
            ok: true,
            payload: Some(json!({
                "pong": true,
                "pid": std::process::id(),
                "version": env!("CARGO_PKG_VERSION"),
            })),
            error: None,
        },
        WorkerOp::Inspect => {
            let Some(path) = req.path else {
                return err_response(id, "missing 'path' for inspect");
            };
            let budget = req
                .max_budget_bytes
                .filter(|&b| b > 0)
                .unwrap_or(DEFAULT_PREVIEW_READ_BUDGET);
            let source = match PreviewSource::from_path(&path) {
                Ok(s) => s.with_budget(budget),
                Err(e) => return err_response(id, &e.to_string()),
            };
            match registry.inspect(&source) {
                Ok(result) => ok_serialized(id, &result),
                Err(e) => err_response(id, &e.to_string()),
            }
        }
        WorkerOp::VirtualTextWindow => {
            let Some(path) = req.path else {
                return err_response(id, "missing 'path' for virtual_text_window");
            };
            let file_src = match FileByteSource::open(&path) {
                Ok(s) => s,
                Err(e) => return err_response(id, &e.to_string()),
            };
            let req_bytes = req
                .max_bytes
                .filter(|&v| v > 0)
                .map(|v| (v as usize).min(MAX_VIRTUAL_TEXT_WINDOW_BYTES))
                .unwrap_or(DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES);
            let req_lines = req
                .max_lines
                .filter(|&v| v > 0)
                .map(|v| v as usize)
                .unwrap_or(DEFAULT_VIRTUAL_TEXT_MAX_LINES);
            let budgeted = BudgetedByteSource::new(file_src, (req_bytes * 2 + 8192) as u64);
            match VirtualTextViewportProvider::read_window(
                &budgeted,
                VirtualTextOptions {
                    offset: req.byte_offset.unwrap_or(0),
                    max_bytes: req_bytes,
                    max_lines: req_lines,
                    align_to_line_boundary: true,
                },
            ) {
                Ok(window) => ok_serialized(id, &window),
                Err(e) => err_response(id, &e.to_string()),
            }
        }
        WorkerOp::VirtualTextRatio => {
            let Some(path) = req.path else {
                return err_response(id, "missing 'path' for virtual_text_ratio");
            };
            let file_src = match FileByteSource::open(&path) {
                Ok(s) => s,
                Err(e) => return err_response(id, &e.to_string()),
            };
            let req_bytes = req
                .max_bytes
                .filter(|&v| v > 0)
                .map(|v| (v as usize).min(MAX_VIRTUAL_TEXT_WINDOW_BYTES))
                .unwrap_or(DEFAULT_VIRTUAL_TEXT_WINDOW_BYTES);
            let req_lines = req
                .max_lines
                .filter(|&v| v > 0)
                .map(|v| v as usize)
                .unwrap_or(DEFAULT_VIRTUAL_TEXT_MAX_LINES);
            let budgeted = BudgetedByteSource::new(file_src, (req_bytes * 2 + 8192) as u64);
            match VirtualTextViewportProvider::read_window_at_ratio(
                &budgeted,
                req.ratio.unwrap_or(0.0),
                req_bytes,
                req_lines,
            ) {
                Ok(window) => ok_serialized(id, &window),
                Err(e) => err_response(id, &e.to_string()),
            }
        }
        WorkerOp::VirtualHexWindow => {
            let Some(path) = req.path else {
                return err_response(id, "missing 'path' for virtual_hex_window");
            };
            let file_src = match FileByteSource::open(&path) {
                Ok(s) => s,
                Err(e) => return err_response(id, &e.to_string()),
            };
            let req_bytes = req
                .max_bytes
                .filter(|&v| v > 0)
                .map(|v| (v as usize).min(MAX_HEX_WINDOW_BYTES))
                .unwrap_or(DEFAULT_HEX_WINDOW_BYTES);
            let req_row = req
                .bytes_per_row
                .filter(|&v| v > 0)
                .unwrap_or(DEFAULT_HEX_BYTES_PER_ROW);
            let budgeted = BudgetedByteSource::new(file_src, (req_bytes + 4096) as u64);
            match VirtualHexInspector::read_window(
                &budgeted,
                req.byte_offset.unwrap_or(0),
                req_bytes,
                req_row,
            ) {
                Ok(window) => ok_serialized(id, &window),
                Err(e) => err_response(id, &e.to_string()),
            }
        }
        WorkerOp::SimulateCrash => std::process::abort(),
        WorkerOp::SimulateHang => {
            // Block long enough for supervisor timeout enforcement to kill this process.
            thread::sleep(Duration::from_secs(30));
            WorkerResponse {
                id,
                ok: true,
                payload: Some(json!({ "hung": true })),
                error: None,
            }
        }
    }
}

fn ok_serialized<T: serde::Serialize>(id: u64, value: &T) -> WorkerResponse {
    match serde_json::to_value(value) {
        Ok(v) => WorkerResponse {
            id,
            ok: true,
            payload: Some(v),
            error: None,
        },
        Err(e) => err_response(id, &format!("serialization failed: {e}")),
    }
}

fn err_response(id: u64, msg: &str) -> WorkerResponse {
    WorkerResponse {
        id,
        ok: false,
        payload: None,
        error: Some(msg.to_owned()),
    }
}

/// Applies a safe OS data-segment memory limit on Unix when `--memory-limit-mb` is passed.
fn apply_optional_memory_guard() {
    let mut args = std::env::args().skip(1);
    let mut limit_mb: Option<u64> = std::env::var("PEEKSORT_WORKER_MEMORY_LIMIT_MB")
        .ok()
        .and_then(|s| s.parse().ok());

    while let Some(arg) = args.next() {
        if arg == "--memory-limit-mb" {
            if let Some(val) = args.next().and_then(|s| s.parse::<u64>().ok()) {
                limit_mb = Some(val);
            }
        }
    }

    #[cfg(unix)]
    if let Some(mb) = limit_mb.filter(|&m| m >= 64) {
        #[repr(C)]
        struct RLimit {
            rlim_cur: u64,
            rlim_max: u64,
        }
        extern "C" {
            fn getrlimit(resource: i32, rlp: *mut RLimit) -> i32;
            fn setrlimit(resource: i32, rlp: *const RLimit) -> i32;
        }
        // RLIMIT_DATA = 2 on both macOS and Linux (safe for dyld shared cache on arm64 macOS).
        const RLIMIT_DATA: i32 = 2;
        let bytes = mb.saturating_mul(1024 * 1024);
        unsafe {
            let mut cur = RLimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if getrlimit(RLIMIT_DATA, &mut cur) == 0 {
                let target = bytes.min(cur.rlim_max);
                let next = RLimit {
                    rlim_cur: target,
                    rlim_max: cur.rlim_max,
                };
                let _ = setrlimit(RLIMIT_DATA, &next);
            }
        }
    }

    #[cfg(not(unix))]
    let _ = limit_mb;
}
