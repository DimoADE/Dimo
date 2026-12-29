use std::time::Instant;

use super::*;
use crate::worker_host::{CapabilityBroker, recent_plugin_logs};

struct NoopBroker;

#[async_trait::async_trait]
impl CapabilityBroker for NoopBroker {
    async fn call(
        &self,
        _plugin_id: &str,
        _generation: u64,
        _capability: &str,
        _operation: &str,
        _input: Value,
    ) -> Result<Value, WorkerHostError> {
        Ok(Value::Null)
    }
}

fn node_executable() -> PathBuf {
    if let Ok(path) = std::env::var("DIMO_TEST_NODE")
        && !path.trim().is_empty()
    {
        return PathBuf::from(path);
    }
    PathBuf::from("node")
}

fn make_test_slot_spec(
    plugin_id: &str,
    generation: u64,
    entry: &Path,
    root: &Path,
) -> MountedSlotSpec {
    let package = crate::PluginPackage::for_test(
        plugin_id,
        plugin_id,
        "1.0.0",
        crate::PluginSourceKind::Snapshot,
        root,
    );
    let broker = Arc::new(
        ScopedCapabilityBroker::new(&package, generation, &[], Arc::new(NoopBroker))
            .expect("create scoped broker"),
    );
    MountedSlotSpec {
        plugin_id: plugin_id.to_string(),
        generation,
        publisher: "test".to_string(),
        plugin_version: "1.0.0".to_string(),
        package_digest: format!("sha256:{plugin_id}"),
        package_class: "full-trust".to_string(),
        worker_runtime: "node".to_string(),
        entrypoint: entry.to_path_buf(),
        package_root: root.to_path_buf(),
        frame_codec: FrameCodec::protocol(),
        broker,
        initial_config: json!({}),
    }
}

#[tokio::test]
async fn shared_node_concurrent_plugins_zero_head_of_line_blocking() {
    // Plugin A stalls for 500ms while Plugin B completes concurrently in <50ms
    // on the SAME SharedNodeWorkerHost OS process — proving zero head-of-line blocking.
    let temp_dir = std::env::temp_dir().join(format!(
        "dimo-shared-node-concurrent-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&temp_dir).expect("create temp plugin dir");
    let slow_entry = temp_dir.join("slow.mjs");
    let fast_entry = temp_dir.join("fast.mjs");

    std::fs::write(
        &slow_entry,
        r#"export default { setup(r) { r.handle("stall", async (i) => { await new Promise((res) => setTimeout(res, i?.delayMs ?? 500)); return { plugin: "slow", done: true }; }); } };"#,
    )
    .expect("write slow plugin");
    std::fs::write(
        &fast_entry,
        r#"export default { setup(r) { r.handle("ping", async (i) => ({ plugin: "fast", echo: i?.tag ?? "ok" })); } };"#,
    )
    .expect("write fast plugin");

    let host = Arc::new(SharedNodeWorkerHost::new());
    let lock_id = host.lock_id();
    let mut process =
        spawn_fresh_shared_node_process(&node_executable()).expect("spawn shared node");

    for (plugin_id, entry) in [("test.slow", &slow_entry), ("test.fast", &fast_entry)] {
        let spec = make_test_slot_spec(plugin_id, 1, entry, &temp_dir);
        let slot_key = (plugin_id.to_string(), 1u64);
        process
            .brokers
            .insert(slot_key.clone(), Arc::clone(&spec.broker));
        mount_and_activate_slot_muxed(&mut process, &spec, lock_id)
            .await
            .expect("mount plugin slot");
        process.mounted_slots.insert(slot_key.clone());
        process.slot_specs.insert(slot_key, spec);
    }
    *host.inner.lock().await = Some(process);

    let host_a = Arc::clone(&host);
    let slow_task = tokio::spawn(async move {
        host_a
            .invoke_slot(
                "test.slow",
                1,
                "stall",
                json!({ "delayMs": 500 }),
                Duration::from_secs(5),
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(40)).await;

    let fast_started = Instant::now();
    let fast_res = host
        .invoke_slot(
            "test.fast",
            1,
            "ping",
            json!({ "tag": "concurrent" }),
            Duration::from_secs(5),
        )
        .await
        .expect("fast sibling plugin must complete concurrently");
    let fast_elapsed = fast_started.elapsed();

    assert_eq!(fast_res["plugin"], json!("fast"));
    assert_eq!(fast_res["echo"], json!("concurrent"));
    assert!(
        fast_elapsed < Duration::from_millis(200),
        "Plugin B took {fast_elapsed:?} — blocked behind Plugin A's 500ms stall!"
    );

    let slow_res = slow_task
        .await
        .expect("join slow task")
        .expect("slow plugin must also complete cleanly");
    assert_eq!(slow_res["plugin"], json!("slow"));
    assert_eq!(slow_res["done"], json!(true));

    if let Some(mut proc) = host.inner.lock().await.take() {
        let _ = proc.child.kill().await;
        let _ = proc.child.wait().await;
    }
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn shared_node_drains_large_unsolicited_idle_logs_without_blocking_rpcs() {
    let temp_dir = std::env::temp_dir().join(format!(
        "dimo-shared-node-idle-logs-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&temp_dir).expect("create temp plugin dir");
    let entry = temp_dir.join("worker.mjs");
    std::fs::write(
        &entry,
        r#"
let emitted = 0;
export default {
  setup(registrar, env) {
registrar.handle("schedule_logs", async () => {
  setTimeout(() => {
    const chunk = "L".repeat(512);
    for (let i = 0; i < 64; i += 1) {
      env.log.info(`idle-log-${i}-${chunk}`);
      console.log(`idle-stdout-${i}-${chunk}`);
      emitted += 1;
    }
  }, 20);
  return { scheduled: true };
});
registrar.handle("status", async () => ({ emitted }));
  }
};
"#,
    )
    .expect("write worker script");

    let host = SharedNodeWorkerHost::new();
    let plugin_id = "test.idle-logs";
    let generation = 1u64;
    let spec = make_test_slot_spec(plugin_id, generation, &entry, &temp_dir);
    let lock_id = host.lock_id();
    let mut process =
        spawn_fresh_shared_node_process(&node_executable()).expect("spawn shared node");
    let slot_key = (plugin_id.to_string(), generation);
    process
        .brokers
        .insert(slot_key.clone(), Arc::clone(&spec.broker));
    let handlers = mount_and_activate_slot_muxed(&mut process, &spec, lock_id)
        .await
        .expect("mount and activate slot");
    assert!(handlers.iter().any(|h| h == "schedule_logs"));
    assert!(handlers.iter().any(|h| h == "status"));
    process.mounted_slots.insert(slot_key.clone());
    process.slot_specs.insert(slot_key, spec);
    *host.inner.lock().await = Some(process);

    let scheduled = host
        .invoke_slot(
            plugin_id,
            generation,
            "schedule_logs",
            json!({}),
            Duration::from_secs(5),
        )
        .await
        .expect("schedule_logs RPC");
    assert_eq!(scheduled["scheduled"], json!(true));
    tokio::time::sleep(Duration::from_millis(300)).await;

    let status = host
        .invoke_slot(
            plugin_id,
            generation,
            "status",
            json!({}),
            Duration::from_secs(5),
        )
        .await
        .expect("status RPC after idle log burst must not block or time out");
    assert_eq!(status["emitted"], json!(64));
    assert!(
        recent_plugin_logs(plugin_id, 0)
            .iter()
            .any(|entry| entry.text.contains("idle-log-63")),
        "expected drained idle logs in diagnostics buffer"
    );

    if let Some(mut proc) = host.inner.lock().await.take() {
        let _ = proc.child.kill().await;
        let _ = proc.child.wait().await;
    }
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn shared_node_runner_exits_promptly_on_stdin_eof_even_with_active_timer() {
    let temp_dir = std::env::temp_dir().join(format!(
        "dimo-shared-node-eof-exit-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&temp_dir).expect("create temp plugin dir");
    let entry = temp_dir.join("timer-worker.mjs");
    std::fs::write(
        &entry,
        r#"export default { setup(r) { setInterval(() => {}, 60_000); r.handle("ping", async () => ({ pong: true })); } };"#,
    )
    .expect("write timer worker script");

    let spec = make_test_slot_spec("test.eof-exit", 1, &entry, &temp_dir);
    let mut process =
        spawn_fresh_shared_node_process(&node_executable()).expect("spawn shared node");
    mount_and_activate_slot_muxed(&mut process, &spec, 0)
        .await
        .expect("mount timer worker");

    process.mux.close_stdin();
    timeout(Duration::from_secs(5), process.child.wait())
        .await
        .expect("shared node runner must exit promptly on stdin EOF")
        .expect("wait on shared node child");
    let _ = std::fs::remove_dir_all(&temp_dir);
}
