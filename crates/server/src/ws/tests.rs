use super::*;

#[test]
fn active_e2ee_socket_rejects_plaintext_frames() {
    let session = crate::e2ee::E2eeSession {
        session_id: "sess-ws-test".into(),
        key: [0x2a; 32],
        client_pub_b64: String::new(),
        server_pub_b64: String::new(),
        active_e2ee: true,
        last_used: std::time::Instant::now(),
    };
    let mut active_key = Some(session.key);
    let plaintext = r#"{"type":"ping"}"#;
    assert!(decode_ws_text(plaintext, Some(&session), &mut active_key).is_err());

    let encrypted =
        crate::e2ee::encrypt_payload(&session.key, crate::e2ee::AAD_WS, plaintext.as_bytes())
            .expect("encrypt ws payload");
    let wrapped = serde_json::json!({ "type": "e2ee", "d": encrypted }).to_string();
    assert_eq!(
        decode_ws_text(&wrapped, Some(&session), &mut active_key).expect("decrypt ws frame"),
        plaintext
    );
}

#[test]
fn socket_without_e2ee_allows_plaintext_until_e2ee_frame_arrives() {
    let session = crate::e2ee::E2eeSession {
        session_id: "sess-ws-upgrade".into(),
        key: [0x11; 32],
        client_pub_b64: String::new(),
        server_pub_b64: String::new(),
        active_e2ee: false,
        last_used: std::time::Instant::now(),
    };
    let mut active_key = None;
    let plaintext = r#"{"type":"ping"}"#;
    assert_eq!(
        decode_ws_text(plaintext, Some(&session), &mut active_key).expect("initial plaintext"),
        plaintext
    );

    let encrypted =
        crate::e2ee::encrypt_payload(&session.key, crate::e2ee::AAD_WS, plaintext.as_bytes())
            .expect("encrypt ws payload");
    let wrapped = serde_json::json!({ "type": "e2ee", "d": encrypted }).to_string();
    assert!(decode_ws_text(&wrapped, Some(&session), &mut active_key).is_ok());
    assert!(active_key.is_some());
    assert!(decode_ws_text(plaintext, Some(&session), &mut active_key).is_err());
}

#[tokio::test]
async fn desktop_token_websocket_stays_active_and_streams_project_creation() {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message as ClientMessage, client::IntoClientRequest, http::HeaderValue},
    };

    let data_dir = tempfile::tempdir().expect("temp data dir");
    let project_dir = tempfile::tempdir().expect("temp project dir");
    let desktop_token = "desktop-owner-token-with-at-least-32-bytes";

    let headless = crate::HeadlessServer::bootstrap(
        crate::ServerBootstrapConfig::new(data_dir.path())
            .with_desktop_mode(true)
            .with_desktop_token(crate::ServerToken::new(desktop_token))
            .with_autostart_web_service(false),
    )
    .await
    .expect("bootstrap desktop headless server");

    let app = headless.runtime().router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener");
    let address = listener.local_addr().expect("address");
    let server = tokio::spawn(async move { axum::serve(listener, app).await });

    let mut request = format!("ws://{address}/api/v1/ws")
        .into_client_request()
        .expect("request");
    let encoded = URL_SAFE_NO_PAD.encode(desktop_token);
    request.headers_mut().insert(
        "sec-websocket-protocol",
        HeaderValue::from_str(&format!("dimo.v1, dimo.token.{encoded}")).expect("protocol"),
    );
    let (mut socket, _) = connect_async(request).await.expect("websocket connect");

    async fn next_msg(
        socket: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        stage: &str,
    ) -> SubscriptionServerMessage {
        let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .unwrap_or_else(|_| panic!("websocket message timeout while {stage}"))
            .expect("websocket open")
            .expect("valid websocket frame");
        serde_json::from_slice(&frame.into_data()).expect("server message")
    }

    let subscription_id = SubscriptionId::new();
    socket
        .send(ClientMessage::Text(
            serde_json::to_string(&SubscriptionClientMessage::Attach {
                request: remote_protocol::SubscriptionRequest {
                    subscription_id,
                    resource: SubscriptionResource::PatchStream {
                        stream: "projects".to_string(),
                        args: serde_json::json!({}),
                    },
                },
            })
            .expect("attach projects stream")
            .into(),
        ))
        .await
        .expect("send attach");

    let mut saw_initial_ready_patch = false;
    for _ in 0..8 {
        match next_msg(&mut socket, "waiting for initial Ready patch").await {
            SubscriptionServerMessage::Error { error, .. } => {
                panic!("desktop websocket unexpectedly errored: {error:?}");
            }
            SubscriptionServerMessage::Event {
                subscription_id: event_sub_id,
                event,
            } if event_sub_id == subscription_id => {
                if event.payload == serde_json::json!("Ready") {
                    saw_initial_ready_patch = true;
                    break;
                }
            }
            SubscriptionServerMessage::Ready { .. }
            | SubscriptionServerMessage::Live { .. }
            | SubscriptionServerMessage::Snapshot { .. }
            | SubscriptionServerMessage::Pong => {}
            other => panic!("unexpected server message before Ready patch: {other:?}"),
        }
    }
    assert!(
        saw_initial_ready_patch,
        "expected initial projects patch stream Ready event"
    );

    // Allow the initial revocation push/tick window and ensure the desktop owner
    // credential is never treated as revoked.
    tokio::time::sleep(Duration::from_millis(400)).await;

    socket
        .send(ClientMessage::Text(
            serde_json::to_string(&SubscriptionClientMessage::Ping)
                .expect("ping")
                .into(),
        ))
        .await
        .expect("send ping");

    let mut saw_pong = false;
    for _ in 0..4 {
        match next_msg(&mut socket, "waiting for Pong after revocation tick").await {
            SubscriptionServerMessage::Pong => {
                saw_pong = true;
                break;
            }
            SubscriptionServerMessage::Error { error, .. } => {
                panic!("desktop websocket revoked after poll interval: {error:?}");
            }
            SubscriptionServerMessage::Event { .. } => {}
            other => panic!("unexpected message waiting for Pong: {other:?}"),
        }
    }
    assert!(saw_pong, "expected Pong on live desktop websocket");

    let client = reqwest::Client::new();
    let create_response = client
        .post(format!("http://{address}/api/v1/call/create_project"))
        .bearer_auth(desktop_token)
        .json(&remote_protocol::CommandRequest {
            operation_id: OperationId::new(),
            args: serde_json::json!({
                "payload": {
                    "name": "Desktop Folder Test",
                    "rootPath": project_dir.path().to_string_lossy(),
                    "repositories": []
                }
            }),
        })
        .send()
        .await
        .expect("call create_project");
    let status = create_response.status();
    let create_text = create_response
        .text()
        .await
        .expect("read create_project response body");
    assert!(
        status.is_success(),
        "create_project failed with status {status}: {create_text}"
    );
    let create_body: serde_json::Value =
        serde_json::from_str(&create_text).expect("parse create_project response JSON");
    let created_project_id = create_body
        .pointer("/result/id")
        .or_else(|| create_body.pointer("/data/id"))
        .or_else(|| create_body.get("id"))
        .and_then(|value| value.as_str())
        .unwrap_or_else(|| panic!("missing created project id in response: {create_body}"))
        .to_string();

    let mut saw_created_project_patch = false;
    let mut seen_after_create = Vec::new();
    for _ in 0..8 {
        let msg = next_msg(
            &mut socket,
            &format!(
                "waiting for project {created_project_id} patch (seen so far: {seen_after_create:?})"
            ),
        )
        .await;
        match msg {
            SubscriptionServerMessage::Error { error, .. } => {
                panic!("desktop websocket errored during project creation: {error:?}");
            }
            SubscriptionServerMessage::Event {
                subscription_id: event_sub_id,
                event,
            } if event_sub_id == subscription_id => {
                seen_after_create.push(event.payload.clone());
                if event.payload.to_string().contains(&created_project_id) {
                    saw_created_project_patch = true;
                    break;
                }
            }
            other => seen_after_create.push(serde_json::json!(format!("{other:?}"))),
        }
    }
    assert!(
        saw_created_project_patch,
        "expected live projects patch containing created project id {created_project_id}; seen: {seen_after_create:?}"
    );

    server.abort();
    drop(headless);
}

#[tokio::test]
async fn patch_stream_receiver_is_isolated_from_terminal_output_bursts() {
    let bus = crate::HostEventBus::new();
    let mut host_rx = bus.subscribe();
    let mut patch_rx = bus.subscribe_patch_streams();

    bus.emit("projects-stream", serde_json::json!({ "seq": "before" }));
    for i in 0..(crate::host::events::BUS_CAPACITY + 64) {
        bus.emit("terminal-output:00000000-0000-0000-0000-000000000000", i);
    }
    bus.emit("projects-stream", serde_json::json!({ "seq": "after" }));

    // The general host receiver lags under the terminal burst,
    // while the dedicated patch receiver retains both patch events intact.
    assert!(matches!(
        host_rx.recv().await,
        Err(tokio::sync::broadcast::error::RecvError::Lagged(_))
    ));
    let first = patch_rx.recv().await.expect("first patch event");
    let second = patch_rx.recv().await.expect("second patch event");
    assert_eq!(first.payload, serde_json::json!({ "seq": "before" }));
    assert_eq!(second.payload, serde_json::json!({ "seq": "after" }));
}

#[tokio::test]
async fn detach_lagged_patch_streams_emits_detached_and_keeps_non_patch_subscriptions() {
    let bus = crate::HostEventBus::new();
    let mut patch_streams = PatchStreamRegistry::new(&bus);
    let mut topic_mux = WsTopicMux::new();
    let patch_sub_id = SubscriptionId::new();
    let host_sub_id = SubscriptionId::new();
    patch_streams.track(patch_sub_id, "projects-stream".to_string());
    topic_mux.retain(&bus, "projects-stream");

    let mut subscriptions = HashMap::new();
    subscriptions.insert(
        patch_sub_id,
        ActiveSubscription::PatchStream {
            channel: "projects-stream".to_string(),
            after_sequence: 1,
        },
    );
    subscriptions.insert(
        host_sub_id,
        ActiveSubscription::HostEvent {
            channel: "theme-changed".to_string(),
            after_sequence: 1,
            exact: false,
        },
    );

    let (sink, mut rx) = futures::channel::mpsc::unbounded::<Message>();
    let writer = WsWriterActor::spawn(sink);
    detach_lagged_patch_streams_for_topic(
        Some("projects-stream"),
        42,
        &mut subscriptions,
        &mut patch_streams,
        &mut topic_mux,
        &writer,
        None,
    )
    .expect("detach lagged patch streams");

    let frame = tokio::time::timeout(Duration::from_secs(1), rx.next())
        .await
        .expect("detached frame timeout")
        .expect("detached frame present");
    drop(writer);

    assert!(!subscriptions.contains_key(&patch_sub_id));
    assert!(subscriptions.contains_key(&host_sub_id));
    let Message::Text(text) = frame else {
        panic!("expected text websocket frame");
    };
    let parsed: SubscriptionServerMessage =
        serde_json::from_str(&text).expect("parse server message");
    match parsed {
        SubscriptionServerMessage::Detached {
            subscription_id,
            reason,
        } => {
            assert_eq!(subscription_id, patch_sub_id);
            assert!(reason.contains("42"), "reason should mention skipped count");
        }
        other => panic!("expected Detached message, got {other:?}"),
    }
}

/// Deliberately stalled Sink that never completes `poll_ready`, simulating a blocked TCP client.
struct StalledSink;

impl futures::Sink<Message> for StalledSink {
    type Error = ();

    fn poll_ready(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Pending
    }

    fn start_send(self: std::pin::Pin<&mut Self>, _item: Message) -> Result<(), Self::Error> {
        Ok(())
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Pending
    }

    fn poll_close(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn slow_client_isolation_healthy_client_under_5ms_and_slow_client_evicted() {
    let bus = crate::HostEventBus::new();
    let conv_id = uuid::Uuid::new_v4();
    let channel = format!("conversation-events:{conv_id}");
    let mut slow_topic = bus.subscribe_topic(&channel);
    let mut healthy_topic = bus.subscribe_topic(&channel);
    let mut unrelated_topic = bus.subscribe_topic("projects-stream");

    let slow_writer = WsWriterActor::spawn(StalledSink);
    let (healthy_sink, mut healthy_rx) = futures::channel::mpsc::unbounded::<Message>();
    let healthy_writer = WsWriterActor::spawn(healthy_sink);
    let slow_sub = SubscriptionId::new();
    let healthy_sub = SubscriptionId::new();

    // Burst more events than the slow writer's bounded queue (256).
    let burst = WS_WRITER_QUEUE_CAPACITY + 64;
    for idx in 0..burst {
        bus.emit(
            &channel,
            serde_json::json!({ "delta": idx, "text": "chunk" }),
        );
    }

    // Unrelated topic must NEVER be woken by conversation-events traffic.
    assert!(unrelated_topic.try_recv().is_err());

    // Drain into the slow writer until it hits bounded backpressure eviction.
    let mut slow_evicted = false;
    let mut first_slow_event = None;
    for _ in 0..burst {
        let ev = slow_topic.recv().await.expect("slow topic event");
        if first_slow_event.is_none() {
            first_slow_event = Some(ev.clone());
        }
        if let Err(WriterSendError::BackpressureEvicted) =
            slow_writer.send_shared_event(slow_sub, &ev, None)
        {
            slow_evicted = true;
            break;
        }
    }
    assert!(
        slow_evicted,
        "stalled WS client must trigger bounded backpressure eviction"
    );

    // Healthy client receives all burst events sharing the exact same Arc<str> payload.
    for idx in 0..burst {
        let ev = healthy_topic.recv().await.expect("healthy topic event");
        if idx == 0 {
            let slow_ev = first_slow_event.as_ref().expect("first slow event");
            assert!(Arc::ptr_eq(&ev.payload_json, &slow_ev.payload_json));
            assert!(Arc::ptr_eq(
                &ev.remote_event_json,
                &slow_ev.remote_event_json
            ));
        }
        healthy_writer
            .send_shared_event(healthy_sub, &ev, None)
            .expect("healthy writer must not backpressure");
    }
    for _ in 0..burst {
        let _ = tokio::time::timeout(Duration::from_secs(1), healthy_rx.next())
            .await
            .expect("healthy burst delivery")
            .expect("healthy frame");
    }

    // Measure single-event end-to-end latency on healthy client while slow client is still stalled.
    let probe_start = tokio::time::Instant::now();
    bus.emit(&channel, serde_json::json!({ "probe": "latency_check" }));
    let probe_ev = healthy_topic.recv().await.expect("probe event");
    healthy_writer
        .send_shared_event(healthy_sub, &probe_ev, None)
        .expect("enqueue probe");
    let probe_frame = tokio::time::timeout(Duration::from_secs(1), healthy_rx.next())
        .await
        .expect("probe receive")
        .expect("probe frame");
    let elapsed = probe_start.elapsed();
    assert!(
        elapsed < Duration::from_millis(5),
        "healthy WS client latency must be < 5 ms even while a slow client stalls (got {elapsed:?})"
    );
    let Message::Text(text) = probe_frame else {
        panic!("expected text frame");
    };
    assert!(text.contains("latency_check"));

    // Dropping all topic subscriptions prunes empty topic buckets from HostEventBus.
    drop(slow_topic);
    drop(healthy_topic);
    drop(unrelated_topic);
    assert_eq!(bus.active_topic_count(), 0);
}

#[test]
fn dimo_v1_ws_frame_compatibility_for_mobile_clients() {
    let bus = crate::HostEventBus::new();
    let sub_id = SubscriptionId::new();
    let channel = "conversation-events:00000000-0000-0000-0000-000000000042";
    let mut topic = bus.subscribe_topic(channel);
    let payload = serde_json::json!({
        "kind": "rowOps",
        "conversationId": "00000000-0000-0000-0000-000000000042",
        "ops": [{ "op": "append_text", "text": "hello \"mobile\" 🚀\nline2" }],
        "nested": { "flag": true, "count": 7, "empty": null }
    });
    bus.emit(channel, &payload);

    let shared = topic.try_recv().expect("shared event");
    let fast_wire_json = shared.format_ws_event_frame(sub_id);

    let canonical_wire_json = serde_json::to_string(&SubscriptionServerMessage::Event {
        subscription_id: sub_id,
        event: RemoteEvent {
            sequence: shared.sequence,
            kind: channel.to_string(),
            payload: payload.clone(),
        },
    })
    .expect("canonical wire json");

    assert_eq!(
        fast_wire_json, canonical_wire_json,
        "SharedHostEvent wire frame must be byte-for-byte identical to dimo.v1 SubscriptionServerMessage::Event"
    );

    let parsed: SubscriptionServerMessage =
        serde_json::from_str(&fast_wire_json).expect("mobile client deserialization");
    match parsed {
        SubscriptionServerMessage::Event {
            subscription_id,
            event,
        } => {
            assert_eq!(subscription_id, sub_id);
            assert_eq!(event.sequence, shared.sequence);
            assert_eq!(event.kind, channel);
            assert_eq!(event.payload, payload);
        }
        other => panic!("unexpected frame variant: {other:?}"),
    }

    // Verify 3-tier lane classification.
    assert_eq!(
        crate::HostEventBus::lane_for("workspace-sessions-changed"),
        EventLane::Control
    );
    assert_eq!(
        crate::HostEventBus::lane_for("conversation-events:abc"),
        EventLane::LiveDelta
    );
    assert_eq!(
        crate::HostEventBus::lane_for("logs://appended"),
        EventLane::Background
    );
}

#[tokio::test]
async fn push_revocation_signal_wakes_immediately_without_polling() {
    let bus = crate::HostEventBus::new();
    let mut rx = bus.subscribe_revocation();
    let start = tokio::time::Instant::now();
    bus.notify_credential_revoked();
    tokio::time::timeout(Duration::from_millis(50), rx.changed())
        .await
        .expect("revocation push must wake immediately")
        .expect("revocation channel open");
    assert!(start.elapsed() < Duration::from_millis(20));
}

#[test]
fn durable_wake_target_matches_workflow_run_and_conversation_accurately() {
    let conv_a = uuid::Uuid::new_v4();
    let conv_b = uuid::Uuid::new_v4();
    let run_a = uuid::Uuid::new_v4();
    let run_b = uuid::Uuid::new_v4();

    let conv_sub = ActiveSubscription::Conversation {
        conversation_id: ConversationId::from_uuid(conv_a),
        after_sequence: 0,
    };
    let run_sub = ActiveSubscription::WorkflowRun {
        run_id: run_a,
        after_sequence: 0,
    };
    let host_sub = ActiveSubscription::HostEvent {
        channel: "theme-changed".to_string(),
        after_sequence: 0,
        exact: false,
    };

    assert!(matches_durable_wake_target(
        &conv_sub,
        DurableWakeTarget::Conversation(conv_a)
    ));
    assert!(!matches_durable_wake_target(
        &conv_sub,
        DurableWakeTarget::Conversation(conv_b)
    ));
    assert!(!matches_durable_wake_target(
        &conv_sub,
        DurableWakeTarget::WorkflowRun(run_a)
    ));
    assert!(matches_durable_wake_target(
        &conv_sub,
        DurableWakeTarget::All
    ));

    assert!(matches_durable_wake_target(
        &run_sub,
        DurableWakeTarget::WorkflowRun(run_a)
    ));
    assert!(!matches_durable_wake_target(
        &run_sub,
        DurableWakeTarget::WorkflowRun(run_b)
    ));
    assert!(!matches_durable_wake_target(
        &run_sub,
        DurableWakeTarget::Conversation(conv_a)
    ));
    assert!(matches_durable_wake_target(
        &run_sub,
        DurableWakeTarget::All
    ));

    assert!(!matches_durable_wake_target(
        &host_sub,
        DurableWakeTarget::All
    ));
}

#[tokio::test]
async fn sqlite_commit_hook_wakes_durable_ws_subscription_without_polling_delay() {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use db::models::conversation_event::{AppendConversationEvent, ConversationEventRecord};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message as ClientMessage, client::IntoClientRequest, http::HeaderValue},
    };

    let data_dir = tempfile::tempdir().expect("temp data dir");
    let desktop_token = "desktop-durable-wake-token-with-at-least-32-bytes";
    let headless = crate::HeadlessServer::bootstrap(
        crate::ServerBootstrapConfig::new(data_dir.path())
            .with_desktop_mode(true)
            .with_desktop_token(crate::ServerToken::new(desktop_token))
            .with_autostart_web_service(false),
    )
    .await
    .expect("bootstrap desktop headless server");

    // Verify durable commit-hook producer is registered (so live_ticker uses 30s safety interval).
    assert!(headless.domains().events.has_durable_wake_producer());

    let app = headless.runtime().router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener");
    let address = listener.local_addr().expect("address");
    let server = tokio::spawn(async move { axum::serve(listener, app).await });

    let mut request = format!("ws://{address}/api/v1/ws")
        .into_client_request()
        .expect("request");
    let encoded = URL_SAFE_NO_PAD.encode(desktop_token);
    request.headers_mut().insert(
        "sec-websocket-protocol",
        HeaderValue::from_str(&format!("dimo.v1, dimo.token.{encoded}")).expect("protocol"),
    );
    let (mut socket, _) = connect_async(request).await.expect("websocket connect");

    // Create a minimal conversation session row so foreign keys stay satisfied.
    let project_id = uuid::Uuid::new_v4();
    let task_id = uuid::Uuid::new_v4();
    let workspace_id = uuid::Uuid::new_v4();
    let conversation_id = uuid::Uuid::new_v4();
    sqlx::query("INSERT INTO projects (id, name) VALUES (?, ?)")
        .bind(project_id)
        .bind("Wake Test Project")
        .execute(headless.pool())
        .await
        .expect("insert project");
    sqlx::query("INSERT INTO tasks (id, project_id, title, status) VALUES (?, ?, ?, 'todo')")
        .bind(task_id)
        .bind(project_id)
        .bind("Wake Test Task")
        .execute(headless.pool())
        .await
        .expect("insert task");
    sqlx::query("INSERT INTO workspaces (id, task_id, branch) VALUES (?, ?, 'main')")
        .bind(workspace_id)
        .bind(task_id)
        .execute(headless.pool())
        .await
        .expect("insert workspace");
    sqlx::query("INSERT INTO sessions (id, workspace_id, executor) VALUES (?, ?, 'CODEX')")
        .bind(conversation_id)
        .bind(workspace_id)
        .execute(headless.pool())
        .await
        .expect("insert session");

    let subscription_id = SubscriptionId::new();
    socket
        .send(ClientMessage::Text(
            serde_json::to_string(&SubscriptionClientMessage::Attach {
                request: remote_protocol::SubscriptionRequest {
                    subscription_id,
                    resource: SubscriptionResource::Conversation {
                        conversation_id: ConversationId::from_uuid(conversation_id),
                        after_sequence: 0,
                    },
                },
            })
            .expect("attach")
            .into(),
        ))
        .await
        .expect("send attach");

    for _ in 0..3 {
        let frame = tokio::time::timeout(Duration::from_secs(2), socket.next())
            .await
            .expect("bootstrap timeout")
            .expect("socket open")
            .expect("valid frame");
        let msg: SubscriptionServerMessage =
            serde_json::from_slice(&frame.into_data()).expect("parse server msg");
        if matches!(msg, SubscriptionServerMessage::Live { .. }) {
            break;
        }
    }

    // Directly append to SQLite without calling HostRowOpPublisher: the SQLite
    // commit hook must wake the WS subscriber far below the 30s fallback cadence.
    let started = tokio::time::Instant::now();
    ConversationEventRecord::append(
        headless.pool(),
        AppendConversationEvent {
            id: uuid::Uuid::new_v4(),
            conversation_id,
            turn_id: None,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            source: "host",
            event_kind: "commit_hook_wake_probe",
            normalized_json: r#"{"kind":"commit_hook_wake_probe"}"#,
            raw_json: None,
            idempotency_key: None,
        },
    )
    .await
    .expect("direct sqlite append");

    let frame = tokio::time::timeout(Duration::from_secs(2), socket.next())
        .await
        .expect("durable commit hook must wake WS within 2s (not 30s fallback)")
        .expect("socket open")
        .expect("valid frame");
    let msg: SubscriptionServerMessage =
        serde_json::from_slice(&frame.into_data()).expect("parse wake event");
    assert!(
        matches!(
            msg,
            SubscriptionServerMessage::Event {
                subscription_id: id,
                ref event,
            } if id == subscription_id && event.kind == "commit_hook_wake_probe"
        ),
        "expected commit_hook_wake_probe event, got {msg:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "durable commit wake took {:?}, expected sub-second push",
        started.elapsed()
    );

    server.abort();
    drop(headless);
}
