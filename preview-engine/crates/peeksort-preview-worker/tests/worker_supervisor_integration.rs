use peeksort_preview_core::{
    PreviewPayload, SupervisorConfig, WorkerFailureKind, WorkerSupervisor,
};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

fn worker_bin() -> &'static str {
    env!("CARGO_BIN_EXE_peeksort-preview-worker")
}

#[test]
fn worker_ping_inspect_and_virtual_text_roundtrip() {
    let mut sup = WorkerSupervisor::with_worker_path(worker_bin());

    let pong = sup.ping().expect("worker ping");
    assert_eq!(pong["pong"], true);
    let pid = pong["pid"].as_u64().unwrap() as u32;
    assert_eq!(sup.worker_pid(), Some(pid));

    // Inspect a real temp UTF-8 log file via worker IPC
    let mut tmp = tempfile::Builder::new().suffix(".log").tempfile().unwrap();
    for i in 0..100 {
        writeln!(tmp, "2026-12-30 INFO worker-roundtrip line-{i:03}").unwrap();
    }
    tmp.flush().unwrap();

    let outcome = sup.inspect_path(tmp.path(), None);
    assert_eq!(outcome.recovered_from, None);
    assert_eq!(outcome.worker_pid, Some(pid));
    assert_eq!(outcome.result.provider_id, "core.virtual_text");

    let win = sup.virtual_text_window(tmp.path(), 0, 4096, 15).unwrap();
    assert_eq!(win.line_count, 15);
    assert!(win.lines[0].contains("line-000"));

    let tail = sup.virtual_text_ratio(tmp.path(), 1.0, 4096, 10).unwrap();
    assert!(tail.eof);
    assert_eq!(tail.line_count, 10);
    assert!(tail.lines.last().unwrap().contains("line-099"));

    let hex_win = sup.virtual_hex_window(tmp.path(), 0, 512, 16).unwrap();
    assert_eq!(hex_win.bytes_read, 512);
    assert_eq!(hex_win.bytes_per_row, 16);
    assert!(!hex_win.rows.is_empty());
    assert!(hex_win
        .extracted_strings
        .iter()
        .any(|s| s.contains("worker-roundtrip")));

    // Worker stayed persistent across all 5 requests.
    assert_eq!(sup.spawn_count(), 1);
    sup.shutdown();
}

#[test]
fn worker_crash_recovery_under_200ms_and_auto_respawn() {
    let spawned_pids: Arc<Mutex<Vec<u32>>> = Arc::new(Mutex::new(Vec::new()));
    let hook_pids = Arc::clone(&spawned_pids);

    let cfg = SupervisorConfig::new(worker_bin())
        .with_timeout(Duration::from_millis(1000))
        .with_post_spawn_hook(Arc::new(move |pid| {
            hook_pids.lock().unwrap().push(pid);
            Ok(())
        }));
    let mut sup = WorkerSupervisor::new(cfg);

    // Warm up worker and record initial PID.
    let pong1 = sup.ping().expect("initial ping");
    let pid1 = pong1["pid"].as_u64().unwrap() as u32;
    assert_eq!(sup.spawn_count(), 1);

    // Create a file for graceful L4 fallback inspection.
    let mut sample = NamedTempFile::new().unwrap();
    sample.write_all(b"%PDF-1.7\n%fallback-check\n").unwrap();
    sample.flush().unwrap();

    // Inject real SIGABRT crash (`std::process::abort()`).
    let t_crash = Instant::now();
    let crash_outcome = sup.trigger_crash_with_fallback(Some(sample.path()));
    let crash_elapsed = t_crash.elapsed();
    eprintln!("[benchmark] worker simulate_crash -> L4 fallback recovery: {crash_elapsed:?}");

    assert_eq!(crash_outcome.recovered_from, Some(WorkerFailureKind::Crash));
    let crash_limit_ms: u64 = if cfg!(windows) { 1000 } else { 200 };
    assert!(
        crash_elapsed < Duration::from_millis(crash_limit_ms),
        "crash recovery took {crash_elapsed:?}, expected < {crash_limit_ms}ms"
    );
    assert_eq!(
        crash_outcome.result.provider_id,
        "core.binary_inspector.fallback"
    );
    match crash_outcome.result.payload {
        PreviewPayload::BinaryInspector {
            detected_format, ..
        } => {
            assert_eq!(detected_format, "PDF Document");
        }
        other => panic!("expected L4 BinaryInspector fallback, got {other:?}"),
    }

    // Immediately issue a normal inspect request -> supervisor auto-respawns a fresh worker!
    let mut text_file = tempfile::Builder::new().suffix(".txt").tempfile().unwrap();
    writeln!(text_file, "recovered after worker crash").unwrap();
    text_file.flush().unwrap();

    let recovered = sup.inspect_path(text_file.path(), None);
    assert_eq!(recovered.recovered_from, None);
    let pid2 = recovered.worker_pid.expect("respawned worker pid");
    assert_ne!(pid2, pid1);
    assert_eq!(sup.spawn_count(), 2);
    assert_eq!(*spawned_pids.lock().unwrap(), vec![pid1, pid2]);
}

#[test]
fn worker_hang_timeout_kills_child_and_auto_recovers() {
    let cfg = SupervisorConfig::new(worker_bin()).with_timeout(Duration::from_millis(1500));
    let mut sup = WorkerSupervisor::new(cfg);

    let pong1 = sup.ping().expect("initial ping");
    let pid1 = pong1["pid"].as_u64().unwrap() as u32;

    // Tighten timeout to 150ms to verify prompt kill on hung worker.
    sup.set_timeout(Duration::from_millis(150));
    let t_hang = Instant::now();
    let hang_outcome = sup.trigger_hang_with_fallback(None);
    let hang_elapsed = t_hang.elapsed();
    eprintln!("[benchmark] worker simulate_hang (150ms timeout) -> kill & L4 fallback: {hang_elapsed:?}");

    assert_eq!(hang_outcome.recovered_from, Some(WorkerFailureKind::Timeout));
    let hang_upper_ms: u64 = if cfg!(windows) { 1000 } else { 500 };
    assert!(
        hang_elapsed >= Duration::from_millis(140)
            && hang_elapsed < Duration::from_millis(hang_upper_ms),
        "expected prompt timeout kill near 150ms, got {hang_elapsed:?}"
    );
    assert!(matches!(
        hang_outcome.result.payload,
        PreviewPayload::BinaryInspector { .. }
    ));

    // Next call must cleanly respawn a healthy worker.
    sup.set_timeout(Duration::from_millis(1500));
    let pong2 = sup.ping().expect("ping after timeout kill");
    let pid2 = pong2["pid"].as_u64().unwrap() as u32;
    assert_ne!(pid2, pid1);
    assert_eq!(sup.spawn_count(), 2);
}
