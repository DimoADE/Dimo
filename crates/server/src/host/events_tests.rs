use remote_protocol::EventDurability;

use super::{
    DurableWakeTarget, HostEventBus, TerminalBridgeRegistry, patch_stream_channel,
    patch_stream_subscribe_command,
};

#[test]
fn conversation_channel_is_allowed() {
    assert!(HostEventBus::channel_allowed("conversation-events"));
    assert!(HostEventBus::channel_allowed(
        "conversation-events:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
    ));
    assert!(!HostEventBus::channel_allowed("desktop-toast"));
}

#[test]
fn host_push_channels_are_allowed() {
    for channel in [
        "diff-stream:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        "file-tree-stream",
        "projects-stream",
        "theme-changed",
        "dimo://collaboration-space-changed",
        "agent-management-snapshot-invalidated",
        "agent-events",
        "slash-commands-stream:codex:default:none:none",
        "terminal-output:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        "terminal-exit:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        "conversation-runtime-event:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        "conversation-rate-limit:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        "plugin-notify-toast",
    ] {
        assert!(
            HostEventBus::channel_allowed(channel),
            "{channel} must be forwarded"
        );
    }
}

#[test]
fn durability_is_classified_from_the_catalog() {
    assert_eq!(
        HostEventBus::durability("conversation-events:abc"),
        Some(EventDurability::BestEffort)
    );
    assert_eq!(
        HostEventBus::durability("agent-events"),
        Some(EventDurability::BestEffort)
    );
    assert_eq!(
        HostEventBus::durability("workspace-sessions-changed"),
        Some(EventDurability::Invalidation)
    );
    assert_eq!(
        HostEventBus::durability("terminal-output:abc"),
        Some(EventDurability::BestEffort)
    );
    assert_eq!(
        HostEventBus::durability("agent-management-discovery-progress"),
        Some(EventDurability::BestEffort)
    );
    assert_eq!(
        HostEventBus::durability("theme-changed"),
        Some(EventDurability::Invalidation)
    );
}

#[test]
fn buses_do_not_share_events_across_hosts() {
    let first = HostEventBus::new();
    let second = HostEventBus::new();
    let mut first_rx = first.subscribe();
    let mut second_rx = second.subscribe();
    first.emit("theme-changed", "host-a");
    second.emit("theme-changed", "host-b");
    let first_event = first_rx.try_recv().expect("host-a event");
    let second_event = second_rx.try_recv().expect("host-b event");
    assert_eq!(first_event.payload, serde_json::json!("host-a"));
    assert_eq!(second_event.payload, serde_json::json!("host-b"));
    assert!(first_rx.try_recv().is_err());
    assert!(second_rx.try_recv().is_err());
}

#[test]
fn best_effort_attach_does_not_replay() {
    let bus = HostEventBus::new();
    bus.emit("logs://appended", "one");
    bus.emit(
        "conversation-events:00000000-0000-0000-0000-000000000001",
        serde_json::json!({ "kind": "rowOps", "ops": [{ "op": "append_text" }] }),
    );
    bus.emit("agent-events", serde_json::json!({ "type": "delta" }));
    bus.emit("logs://appended", "two");
    let bootstrap = bus
        .attach_bootstrap(remote_protocol::SubscriptionId::new(), "logs://appended", 0)
        .expect("attach");
    assert_eq!(bootstrap.durability, EventDurability::BestEffort);
    assert!(bootstrap.replay.is_empty());
    assert!(bootstrap.snapshot.is_none());
    assert!(bootstrap.high_water_mark >= 2);

    let conv_bootstrap = bus
        .attach_bootstrap(
            remote_protocol::SubscriptionId::new(),
            "conversation-events:00000000-0000-0000-0000-000000000001",
            0,
        )
        .expect("attach conversation-events");
    assert_eq!(conv_bootstrap.durability, EventDurability::BestEffort);
    assert!(conv_bootstrap.replay.is_empty());
    assert!(conv_bootstrap.snapshot.is_none());

    let agent_bootstrap = bus
        .attach_bootstrap(remote_protocol::SubscriptionId::new(), "agent-events", 0)
        .expect("attach agent-events");
    assert_eq!(agent_bootstrap.durability, EventDurability::BestEffort);
    assert!(agent_bootstrap.replay.is_empty());
    assert!(agent_bootstrap.snapshot.is_none());
}

#[test]
fn invalidation_attach_returns_latest_snapshot_not_replay() {
    let bus = HostEventBus::new();
    bus.emit("theme-changed", "light");
    bus.emit("theme-changed", "dark");
    let bootstrap = bus
        .attach_bootstrap(remote_protocol::SubscriptionId::new(), "theme-changed", 0)
        .expect("attach");
    assert_eq!(bootstrap.durability, EventDurability::Invalidation);
    assert!(bootstrap.replay.is_empty());
    assert_eq!(
        bootstrap.snapshot.expect("snapshot").payload,
        serde_json::json!("dark")
    );
}

#[test]
fn durable_wake_delivers_typed_targets_and_tracks_producer_flag() {
    let bus = HostEventBus::new();
    assert!(!bus.has_durable_wake_producer());
    bus.mark_durable_wake_producer_attached();
    assert!(bus.has_durable_wake_producer());

    let mut rx = bus.subscribe_durable_wake();
    let cid = uuid::Uuid::new_v4();
    let rid = uuid::Uuid::new_v4();
    bus.notify_durable_wake(DurableWakeTarget::Conversation(cid));
    bus.notify_durable_wake(DurableWakeTarget::WorkflowRun(rid));
    bus.notify_durable_wake(DurableWakeTarget::All);

    assert_eq!(rx.try_recv().unwrap(), DurableWakeTarget::Conversation(cid));
    assert_eq!(rx.try_recv().unwrap(), DurableWakeTarget::WorkflowRun(rid));
    assert_eq!(rx.try_recv().unwrap(), DurableWakeTarget::All);
}

#[tokio::test]
async fn terminal_output_bridge_emits_base64_on_the_host_bus() {
    let bus = std::sync::Arc::new(HostEventBus::new());
    let bridges = TerminalBridgeRegistry::new();
    let (tx, rx) = agents::TerminalOutputTx::pair();
    let session_id = uuid::Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
    let mut events = bus.subscribe();
    super::spawn_terminal_output_bridge(bus.clone(), &bridges, session_id, rx);
    super::spawn_terminal_output_bridge(
        bus.clone(),
        &bridges,
        session_id,
        agents::TerminalOutputTx::pair().1,
    );
    assert_eq!(bridges.subscriber_count(session_id), 2);
    tx.push(agents::TerminalOutputChunk {
        seq: 1,
        data: b"prompt>\n".to_vec(),
    });
    let channel = super::terminal_output_channel(session_id);
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let event = events.recv().await.expect("bus open");
            if event.channel == channel {
                return event;
            }
        }
    })
    .await
    .expect("terminal output reached the Host Event Bus");
    assert_eq!(
        event.payload,
        serde_json::json!({
            "data": base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                b"prompt>\n"
            ),
            "seq": 1,
        })
    );
    bridges.release(session_id);
    assert_eq!(bridges.subscriber_count(session_id), 1);
    bridges.release(session_id);
    assert_eq!(bridges.subscriber_count(session_id), 0);
}

#[test]
fn patch_stream_maps_to_the_producer_channel() {
    assert_eq!(
        patch_stream_channel("projects", &serde_json::json!({})).unwrap(),
        "projects-stream"
    );
    assert_eq!(
        patch_stream_channel("diff", &serde_json::json!({ "workspaceId": "ws-1" })).unwrap(),
        "diff-stream:ws-1"
    );
    assert_eq!(
        patch_stream_channel(
            "diff",
            &serde_json::json!({ "workspaceId": "ws-1", "statsOnly": true })
        )
        .unwrap(),
        "diff-stream:ws-1:stats"
    );
    assert_eq!(
        patch_stream_channel(
            "slash_commands",
            &serde_json::json!({
                "executorProfileId": { "executor": "codex", "variant": "default" },
                "workspaceId": "ws",
                "repoId": "repo"
            })
        )
        .unwrap(),
        "slash-commands-stream:codex:default:ws:repo"
    );
    assert_eq!(
        patch_stream_subscribe_command("file_tree"),
        Some("subscribe_file_tree_stream")
    );
    assert!(patch_stream_channel("unknown", &serde_json::json!({})).is_err());
}

#[tokio::test]
async fn patch_streams_do_not_poison_bootstrap_snapshot_and_replace_stream_task_aborts_previous() {
    let bus = HostEventBus::new();
    bus.emit(
        "projects-stream",
        serde_json::json!({ "JsonPatch": [{ "op": "replace", "path": "", "value": {} }] }),
    );
    bus.emit("projects-stream", serde_json::json!({ "Ready": null }));
    let bootstrap = bus
        .attach_bootstrap(remote_protocol::SubscriptionId::new(), "projects-stream", 0)
        .expect("attach projects-stream");
    assert_eq!(bootstrap.durability, EventDurability::BestEffort);
    assert!(bootstrap.snapshot.is_none());

    let (tx1, rx1) = tokio::sync::oneshot::channel::<()>();
    let handle1 = tokio::spawn(async move {
        let _ = rx1.await;
    });
    bus.replace_stream_task("projects-stream", handle1);
    let handle2 = tokio::spawn(async {});
    bus.replace_stream_task("projects-stream", handle2);
    tokio::task::yield_now().await;
    assert!(tx1.is_closed());
}

#[tokio::test]
async fn stream_task_refcounting_aborts_only_when_last_subscriber_releases() {
    let bus = HostEventBus::new();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        let _ = rx.await;
    });
    bus.replace_stream_task("diff-stream:ws-1", handle);
    bus.retain_stream_task("diff-stream:ws-1");
    bus.retain_stream_task("diff-stream:ws-1");

    // First release keeps the producer task alive for the second subscriber.
    bus.release_stream_task("diff-stream:ws-1");
    tokio::task::yield_now().await;
    assert!(!tx.is_closed());

    // Final release aborts and removes the producer task.
    bus.release_stream_task("diff-stream:ws-1");
    tokio::task::yield_now().await;
    assert!(tx.is_closed());

    // Unretained direct RPC task is unaffected by release calls on unknown keys.
    let (rpc_tx, rpc_rx) = tokio::sync::oneshot::channel::<()>();
    bus.replace_stream_task(
        "projects-stream",
        tokio::spawn(async move {
            let _ = rpc_rx.await;
        }),
    );
    bus.release_stream_task("projects-stream");
    tokio::task::yield_now().await;
    assert!(!rpc_tx.is_closed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stream_task_release_and_retain_are_atomic_under_contention() {
    let bus = std::sync::Arc::new(HostEventBus::new());
    let key = "diff-stream:ws-race";
    let alive_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

    for _ in 0..200 {
        let bus_a = bus.clone();
        let bus_b = bus.clone();
        let alive_a = alive_count.clone();
        let alive_b = alive_count.clone();

        bus.retain_stream_task(key);
        bus.ensure_stream_task(key, || {
            let alive = alive_a.clone();
            alive.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::spawn(async move {
                struct Guard(std::sync::Arc<std::sync::atomic::AtomicUsize>);
                impl Drop for Guard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
                let _guard = Guard(alive);
                std::future::pending::<()>().await;
            })
        });

        let releaser = tokio::spawn(async move {
            bus_a.release_stream_task(key);
        });
        let subscriber = tokio::spawn(async move {
            bus_b.retain_stream_task(key);
            bus_b.ensure_stream_task(key, || {
                let alive = alive_b.clone();
                alive.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    struct Guard(std::sync::Arc<std::sync::atomic::AtomicUsize>);
                    impl Drop for Guard {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                        }
                    }
                    let _guard = Guard(alive);
                    std::future::pending::<()>().await;
                })
            });
        });

        let _ = tokio::join!(releaser, subscriber);
        tokio::task::yield_now().await;

        // Exactly one subscriber remains retained, so a live task must still be registered.
        {
            let state = bus.stream_state.lock().expect("lock stream state");
            assert_eq!(state.refs.get(key).copied(), Some(1));
            let handle = state
                .tasks
                .get(key)
                .expect("retained subscriber must still have an active task");
            assert!(!handle.is_finished());
        }

        // Clean up for next iteration.
        bus.release_stream_task(key);
        tokio::task::yield_now().await;
    }
}
