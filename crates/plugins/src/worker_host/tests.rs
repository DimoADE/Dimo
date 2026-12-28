use std::{
    ffi::OsStr,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use dimo_plugin_sdk::protocol::{FrameCodec, MAX_FRAME_BYTES, MAX_LOGICAL_MESSAGE_BYTES};
use serde_json::json;
use tokio::io::BufReader;

use super::{
    capability::{DenyCapabilityBroker, WorkerHostError},
    diagnostics::{
        clear_plugin_crashes, recent_plugin_crashes, recent_plugin_logs, record_plugin_crash,
        record_plugin_log,
    },
    host::{
        PLUGIN_CRASH_BREAKER_THRESHOLD, PLUGIN_CRASH_BREAKER_WINDOW, PluginCrashCircuitBreaker,
        WorkerHost, is_plugin_quarantined, record_plugin_crash_failure, reset_plugin_quarantine,
    },
    process::{
        BoundedRead, STDERR_LINE_MAX_BYTES, hosted_worker_command, read_bounded_line,
        read_worker_stdout_line, stdout_line_max_bytes, validate_registrations,
    },
    protocol::{is_fatal_exchange_error, write_message},
    shared_node::{SharedNodeWorkerHost, shared_node_runner_cwd},
    shared_node_script::SHARED_NODE_RUNNER_SCRIPT,
};
use crate::PluginPackage;

#[test]
fn node_worker_command_strips_windows_verbatim_entrypoint() {
    let command = hosted_worker_command(
        Path::new(r"\\?\C:\dimo\plugins\worker-runtimes\node.exe"),
        Path::new(r"\\?\C:\Users\user\AppData\Roaming\dimo\plugin"),
        Path::new(r"\\?\C:\Users\user\AppData\Roaming\dimo\plugin\dist\worker.mjs"),
        "node",
    );
    let command = command.as_std();
    assert_eq!(
        command.get_program(),
        OsStr::new(r"C:\dimo\plugins\worker-runtimes\node.exe")
    );
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        vec![
            OsStr::new("--max-old-space-size=128"),
            OsStr::new(r"C:\Users\user\AppData\Roaming\dimo\plugin\dist\worker.mjs"),
        ]
    );
    assert_eq!(
        command.get_current_dir().map(Path::as_os_str),
        Some(OsStr::new(r"C:\Users\user\AppData\Roaming\dimo\plugin"))
    );
}

#[test]
fn node_worker_command_strips_windows_unc_verbatim_entrypoint() {
    let command = hosted_worker_command(
        Path::new(r"\\?\UNC\server\share\runtimes\node.exe"),
        Path::new(r"\\?\UNC\server\share\plugin"),
        Path::new(r"\\?\UNC\server\share\plugin\dist\worker.mjs"),
        "node",
    );
    let command = command.as_std();
    assert_eq!(
        command.get_program(),
        OsStr::new(r"\\server\share\runtimes\node.exe")
    );
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        vec![
            OsStr::new("--max-old-space-size=128"),
            OsStr::new(r"\\server\share\plugin\dist\worker.mjs"),
        ]
    );
    assert_eq!(
        command.get_current_dir().map(Path::as_os_str),
        Some(OsStr::new(r"\\server\share\plugin"))
    );
}

#[test]
fn python_worker_command_strips_windows_verbatim_script_path() {
    let command = hosted_worker_command(
        Path::new(r"\\?\C:\dimo\python.exe"),
        Path::new(r"\\?\C:\dimo\plugin"),
        Path::new(r"\\?\C:\dimo\plugin\worker.py"),
        "python",
    );
    let command = command.as_std();
    assert_eq!(command.get_program(), OsStr::new(r"C:\dimo\python.exe"));
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        vec![OsStr::new(r"C:\dimo\plugin\worker.py")]
    );
}

#[tokio::test]
async fn write_message_accepts_frames_larger_than_one_mib() {
    let mut sink = Vec::new();
    let payload = "x".repeat(2 * 1024 * 1024);
    write_message(
        &mut sink,
        &json!({ "id": "req:1", "ok": true, "result": payload }),
        FrameCodec::protocol(),
    )
    .await
    .expect("frames above 1 MiB should be accepted up to the default frame");
    assert!(sink.len() > 2 * 1024 * 1024);
}

#[tokio::test]
async fn write_message_uses_the_worker_frame_limit() {
    let mut sink = Vec::new();
    let payload = "x".repeat(300);
    let codec = FrameCodec::new(180, 64 * 1024);
    write_message(
        &mut sink,
        &json!({ "id": "1", "ok": true, "result": payload }),
        codec,
    )
    .await
    .expect("payload above the worker frame splits into chunks");
    let text = String::from_utf8(sink).expect("utf8 frames");
    let lines: Vec<_> = text.lines().filter(|line| !line.is_empty()).collect();
    assert!(lines.len() > 1);
    assert!(lines.iter().all(|line| line.len() <= 180));
}

#[test]
fn an_illegal_chunk_does_not_unload_the_worker() {
    assert!(!is_fatal_exchange_error(&WorkerHostError::new(
        "worker_protocol_invalid",
        "Worker response ID did not match the request",
    )));
    assert!(!is_fatal_exchange_error(&WorkerHostError::new(
        "worker_frame_too_large",
        "Worker protocol frame exceeded the limit",
    )));
    assert!(!is_fatal_exchange_error(&WorkerHostError::new(
        "worker_frame_chunk_invalid",
        "Chunk index or count does not match the sequence",
    )));
    assert!(is_fatal_exchange_error(&WorkerHostError::new(
        "worker_closed",
        "Worker closed stdout",
    )));
}

#[test]
fn a_worker_crash_is_kept_for_the_diagnostics_panel() {
    record_plugin_crash("demo.crash", "worker exited 2");
    let crashes = recent_plugin_crashes("demo.crash");
    assert!(
        crashes
            .iter()
            .any(|crash| crash.message == "worker exited 2"),
        "{crashes:?}"
    );
    assert!(
        recent_plugin_crashes("demo.other").is_empty(),
        "crashes must not leak across plugins"
    );
    clear_plugin_crashes("demo.crash");
    assert!(recent_plugin_crashes("demo.crash").is_empty());
}

#[test]
fn plugin_logs_are_filtered_by_id_and_sequence() {
    record_plugin_log("demo.one", "stderr", "first");
    record_plugin_log("demo.two", "stderr", "other");
    record_plugin_log("demo.one", "stderr", "second");
    let first = recent_plugin_logs("demo.one", 0);
    assert!(first.iter().any(|line| line.text == "first"));
    let last_seq = first.last().map(|line| line.seq).unwrap_or(0);
    record_plugin_log("demo.one", "stderr", "third");
    let next = recent_plugin_logs("demo.one", last_seq);
    assert_eq!(next.last().map(|line| line.text.as_str()), Some("third"));
    assert!(
        recent_plugin_logs("demo.two", 0)
            .iter()
            .any(|line| line.text == "other")
    );
}

#[test]
fn shared_node_runner_scopes_services_by_generation_during_hot_reload() {
    assert!(
        SHARED_NODE_RUNNER_SCRIPT
            .contains("createScopedServices(slotKey(slot.pluginId, slot.generation))"),
        "scoped services must key ownership by (pluginId, generation)"
    );
    assert!(
        SHARED_NODE_RUNNER_SCRIPT.contains("disposeByPlugin(pluginId, generation)"),
        "service disposal must accept generation so hot-reload does not wipe newer generation services"
    );
    assert!(
        SHARED_NODE_RUNNER_SCRIPT
            .contains("sharedServiceContainer.disposeByPlugin(slot.pluginId, slot.generation)"),
        "unmounting a slot must dispose only that slot's generation"
    );
}

#[test]
fn shared_node_runner_rejects_pending_host_calls_on_dispose() {
    assert!(
        SHARED_NODE_RUNNER_SCRIPT.contains("pending.reject(new Error(\"Plugin worker disposed\"))"),
        "dispose must reject every pending host.call"
    );
    assert!(
        SHARED_NODE_RUNNER_SCRIPT.contains("hostPending.clear()"),
        "dispose must drop the pending host.call map"
    );
    assert!(
        SHARED_NODE_RUNNER_SCRIPT.contains("chunkStreams.clear()"),
        "dispose must drop in-flight frame.chunk streams"
    );
}

#[test]
fn shared_node_runner_times_out_stale_host_calls() {
    assert!(
        SHARED_NODE_RUNNER_SCRIPT.contains("}, callTimeoutMs);"),
        "host.call must arm its timeout"
    );
    assert!(
        SHARED_NODE_RUNNER_SCRIPT.contains(": 30000;"),
        "host.call must default to a 30s timeout"
    );
    assert!(
        SHARED_NODE_RUNNER_SCRIPT.contains("clearTimeout(timer)"),
        "a host.call response must cancel its timeout"
    );
    assert!(
        SHARED_NODE_RUNNER_SCRIPT.contains("Host call timed out"),
        "expired host.call promises must reject instead of leaking"
    );
}

#[tokio::test]
async fn read_bounded_line_returns_normal_lines_and_eof() {
    let mut reader = BufReader::new(std::io::Cursor::new(b"hello\r\nworld\n"));
    assert_eq!(
        read_bounded_line(&mut reader, 64).await.unwrap(),
        BoundedRead::Line("hello".into())
    );
    assert_eq!(
        read_bounded_line(&mut reader, 64).await.unwrap(),
        BoundedRead::Line("world".into())
    );
    assert_eq!(
        read_bounded_line(&mut reader, 64).await.unwrap(),
        BoundedRead::Eof
    );
}

#[tokio::test]
async fn read_bounded_line_discards_oversize_line_without_unbounded_growth() {
    let mut data = vec![b'x'; 10_000];
    data.push(b'\n');
    data.extend_from_slice(b"ok\n");
    let mut reader = BufReader::new(std::io::Cursor::new(data));
    match read_bounded_line(&mut reader, 16).await.unwrap() {
        BoundedRead::Truncated { prefix } => {
            assert_eq!(prefix, "x".repeat(16));
        }
        other => panic!("expected truncated line, got {other:?}"),
    }
    assert_eq!(
        read_bounded_line(&mut reader, 16).await.unwrap(),
        BoundedRead::Line("ok".into())
    );
}

#[tokio::test]
async fn read_bounded_line_caps_a_newline_free_stream() {
    let mut reader = BufReader::new(std::io::Cursor::new(vec![b'y'; 8_192]));
    match read_bounded_line(&mut reader, 32).await.unwrap() {
        BoundedRead::Truncated { prefix } => {
            assert_eq!(prefix, "y".repeat(32));
        }
        other => panic!("expected truncated line, got {other:?}"),
    }
    assert_eq!(
        read_bounded_line(&mut reader, 32).await.unwrap(),
        BoundedRead::Eof
    );
}

#[tokio::test]
async fn oversize_stdout_line_is_reported_as_worker_frame_too_large() {
    let mut reader = BufReader::new(std::io::Cursor::new(vec![b'z'; 128]));
    let error = read_worker_stdout_line(&mut reader, 16)
        .await
        .expect_err("oversize stdout must fail");
    assert_eq!(error.code(), "worker_frame_too_large");
}

#[test]
fn stdout_and_stderr_line_limits_are_bounded() {
    assert_eq!(STDERR_LINE_MAX_BYTES, 64 * 1024);
    assert_eq!(
        stdout_line_max_bytes(MAX_FRAME_BYTES),
        MAX_FRAME_BYTES + 4096
    );
    assert_eq!(
        stdout_line_max_bytes(MAX_LOGICAL_MESSAGE_BYTES),
        MAX_LOGICAL_MESSAGE_BYTES
    );
}

#[test]
fn validate_registrations_allows_v2_runtime_rpc_handlers_for_code_completion() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let code_completion_dir = repo_root.join("plugins").join("code-completion");
    let package = PluginPackage::inspect(&code_completion_dir, crate::PluginSourceKind::Snapshot)
        .expect("inspect code-completion");
    assert_eq!(package.api_version, "2.0");
    assert_eq!(
        package
            .app
            .status_items
            .first()
            .and_then(|s| s.text.as_deref()),
        Some("AI代码补全")
    );

    let handlers = vec![
        "completion.cancel".to_owned(),
        "completion.complete".to_owned(),
        "completion.configure".to_owned(),
        "completion.status".to_owned(),
        "completion.toggle".to_owned(),
        "completion.trigger".to_owned(),
    ];
    validate_registrations(&package, &handlers)
        .expect("v2.0 plugin worker may register internal RPC handlers alongside declared status/command handlers");

    let incomplete_handlers = vec!["completion.cancel".to_owned()];
    let err = validate_registrations(&package, &incomplete_handlers)
        .expect_err("missing declared status/command handlers must still fail");
    assert_eq!(err.code(), "handler_required_missing");
}

#[test]
fn shared_node_runner_cwd_returns_existing_neutral_directory() {
    let cwd = shared_node_runner_cwd();
    assert!(
        cwd.is_dir(),
        "shared Node runner cwd must be an existing neutral directory: {}",
        cwd.display()
    );
}

#[test]
fn crash_circuit_breaker_trips_at_three_failures_within_five_minutes_and_resets() {
    let breaker =
        PluginCrashCircuitBreaker::new(PLUGIN_CRASH_BREAKER_THRESHOLD, PLUGIN_CRASH_BREAKER_WINDOW);
    let t0 = Instant::now();

    assert!(!breaker.is_quarantined("demo.flaky"));
    assert!(breaker.check_quarantined("demo.flaky").is_ok());

    assert!(!breaker.record_failure_at("demo.flaky", "worker_timeout: 1", t0));
    assert!(!breaker.is_quarantined("demo.flaky"));
    assert!(breaker.check_quarantined("demo.flaky").is_ok());

    assert!(!breaker.record_failure_at(
        "demo.flaky",
        "worker_disconnected: 2",
        t0 + Duration::from_secs(60)
    ));
    assert!(!breaker.is_quarantined("demo.flaky"));

    // Third failure within 5 minutes trips quarantine.
    assert!(breaker.record_failure_at(
        "demo.flaky",
        "worker_timeout: 3",
        t0 + Duration::from_secs(299)
    ));
    assert!(breaker.is_quarantined("demo.flaky"));

    let err = breaker
        .check_quarantined("demo.flaky")
        .expect_err("quarantined plugin must be rejected");
    assert_eq!(err.code(), "plugin_quarantined");
    assert!(err.message().contains("demo.flaky"));

    // Healthy sibling plugins are unaffected.
    assert!(!breaker.is_quarantined("demo.healthy"));
    assert!(breaker.check_quarantined("demo.healthy").is_ok());

    // Explicit reset (e.g., on plugin reload or re-enable) clears quarantine.
    breaker.reset("demo.flaky");
    assert!(!breaker.is_quarantined("demo.flaky"));
    assert!(breaker.check_quarantined("demo.flaky").is_ok());
}

#[test]
fn crash_circuit_breaker_prunes_failures_older_than_five_minutes() {
    let breaker =
        PluginCrashCircuitBreaker::new(PLUGIN_CRASH_BREAKER_THRESHOLD, PLUGIN_CRASH_BREAKER_WINDOW);
    let t0 = Instant::now();

    assert!(!breaker.record_failure_at("demo.sparse", "crash 1", t0));
    assert!(!breaker.record_failure_at("demo.sparse", "crash 2", t0 + Duration::from_secs(120)));

    // More than 5 minutes after crash 1, crash 1 is pruned so total in-window is 2.
    assert!(!breaker.record_failure_at("demo.sparse", "crash 3", t0 + Duration::from_secs(301)));
    assert!(!breaker.is_quarantined("demo.sparse"));
    assert!(breaker.check_quarantined("demo.sparse").is_ok());
}

#[tokio::test]
async fn quarantined_plugin_is_rejected_before_spawning_shared_node_process() {
    let plugin_id = "demo.quarantine-spawn-guard";
    reset_plugin_quarantine(plugin_id);

    record_plugin_crash_failure(plugin_id, "crash 1");
    record_plugin_crash_failure(plugin_id, "crash 2");
    assert!(record_plugin_crash_failure(plugin_id, "crash 3"));
    assert!(is_plugin_quarantined(plugin_id));

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let mut package = PluginPackage::for_test(
        plugin_id,
        "Quarantine Guard",
        "1.0.0",
        crate::PluginSourceKind::Snapshot,
        temp_dir.path(),
    );
    package.entrypoints.worker = Some("worker.mjs".into());

    let shared_host = Arc::new(SharedNodeWorkerHost::default());
    let err = match WorkerHost::spawn_in_shared_node(
        Arc::clone(&shared_host),
        Path::new("nonexistent-node-executable"),
        &package,
        1,
        &[],
        Arc::new(DenyCapabilityBroker),
    )
    .await
    {
        Ok(_) => panic!("quarantined plugin must fail before spawn"),
        Err(error) => error,
    };
    assert_eq!(err.code(), "plugin_quarantined");
    assert!(
        !shared_host.is_running().await,
        "shared Node process must not be spawned for a quarantined plugin"
    );

    reset_plugin_quarantine(plugin_id);
    assert!(!is_plugin_quarantined(plugin_id));
}
