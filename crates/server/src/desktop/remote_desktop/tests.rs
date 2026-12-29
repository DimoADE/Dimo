use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Json, Router,
    extract::{
        Request, WebSocketUpgrade,
        ws::{Message as AxumWsMessage, WebSocket},
    },
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use futures::{SinkExt, StreamExt};
use remote_protocol::{CommandResponse, OperationId};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use super::{
    HOST_CLIENT_ROUTE_CHANGED, RemoteConnectOptions, RemoteCredential, RemoteDesktopRegistry,
    SecurityFloor, filter_failover_candidates, validate_base_url,
};

#[test]
fn remote_server_urls_accept_http_or_https_origins() {
    assert!(validate_base_url("https://server.example").is_ok());
    assert!(validate_base_url("http://127.0.0.1:17891").is_ok());
    assert!(validate_base_url("http://192.168.1.20:17891").is_ok());
    assert!(validate_base_url("http://studio.local:17891").is_ok());
    assert!(validate_base_url("http://[::1]:17891").is_ok());
    assert!(validate_base_url("http://10.8.0.2:17891").is_ok());
    assert_eq!(
        validate_base_url("http://203.0.113.10:13630").expect("tunnel origin"),
        "http://203.0.113.10:13630"
    );
    assert_eq!(
        validate_base_url("http://47.109.140.92:13630").expect("tunnel origin"),
        "http://47.109.140.92:13630"
    );
    assert_eq!(
        validate_base_url("https://relay.dimo-ai.com/t/host-abc123/").expect("relay origin"),
        "https://relay.dimo-ai.com/t/host-abc123"
    );
    assert_eq!(
        validate_base_url("https://my.example.com/dimo/").expect("reverse proxy subpath"),
        "https://my.example.com/dimo"
    );
    assert!(validate_base_url("https://203.0.113.10").is_ok());
    assert!(validate_base_url("ftp://server.example").is_err());
    assert!(validate_base_url("https://user@server.example").is_err());
    assert!(validate_base_url("https://server.example/a/../b").is_err());
    assert!(validate_base_url("https://server.example/dimo?q=1").is_err());
    assert!(validate_base_url("https://server.example/dimo#frag").is_err());
}

#[tokio::test]
async fn host_event_ready_frame_releases_initial_listen_waiter() {
    use super::{SubscriptionDelivery, SubscriptionEntry};

    let subscription_id = Uuid::new_v4();
    let (ready, mut acknowledged) = tokio::sync::oneshot::channel();
    let emitter = Arc::new(|_: &str, _: &str, _: &serde_json::Value| {});
    let entry = SubscriptionEntry {
        subscription_id,
        after_sequence: 0,
        ready: Some(ready),
        delivery: SubscriptionDelivery::HostEvent {
            emitter,
            window_label: "host-test".to_string(),
            channel: "remote-desktop:profile-test:agent-events".to_string(),
            event_name: "agent-events".to_string(),
        },
    };
    let subscriptions = Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::from([
        (subscription_id, entry),
    ])));

    super::ws_mux::dispatch_incoming_frame(
        &subscriptions,
        &serde_json::json!({
            "type": "ready",
            "subscription_id": subscription_id,
        }),
    )
    .await;

    assert_eq!(acknowledged.try_recv().unwrap(), Ok(()));
}

#[tokio::test]
async fn patch_stream_restarts_with_fresh_snapshot_and_surfaces_unexpected_detach() {
    use super::{SubscriptionDelivery, SubscriptionEntry};

    let (tx, mut rx) = mpsc::unbounded_channel();
    let subscription_id = Uuid::new_v4();
    let mut entry = SubscriptionEntry {
        subscription_id,
        after_sequence: 123,
        ready: None,
        delivery: SubscriptionDelivery::EventStream {
            request: serde_json::json!({"resource": "patch_stream", "stream": "projects"}),
            on_event: Arc::new(move |event| tx.send(event).unwrap()),
        },
    };
    entry.prepare_reconnect();
    assert!(
        entry.build_attach_frame()["request"]
            .get("after_sequence")
            .is_none()
    );
    assert_eq!(rx.try_recv().unwrap()["kind"], "reconnect");
    let subscriptions = Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::from([
        (subscription_id, entry),
    ])));
    super::ws_mux::dispatch_incoming_frame(
        &subscriptions,
        &serde_json::json!({"type": "detached", "subscription_id": subscription_id}),
    )
    .await;
    let error = rx.try_recv().unwrap();
    assert_eq!(error["kind"], "subscription_error");
    assert_eq!(error["payload"]["retryable"], true);
    assert!(subscriptions.read().await.is_empty());
}

#[test]
fn failover_filter_excludes_loopback_for_non_ssh_remote_hosts() {
    let candidates = vec![
        "http://127.0.0.1:17891".to_string(),
        "http://localhost:17891".to_string(),
        "http://[::1]:17891".to_string(),
        "http://192.168.1.20:17891".to_string(),
        "https://relay.example/t/host-1".to_string(),
    ];
    let filtered = filter_failover_candidates(&candidates, Some("host-1"), false);
    assert_eq!(
        filtered,
        vec![
            "http://192.168.1.20:17891".to_string(),
            "https://relay.example/t/host-1".to_string(),
        ]
    );
    // SSH tunnels keep loopback candidates.
    let ssh_filtered = filter_failover_candidates(&candidates, Some("host-1"), true);
    assert_eq!(ssh_filtered.len(), candidates.len());
}

#[tokio::test]
async fn same_profile_name_is_isolated_by_desktop_window() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener");
    let address = listener.local_addr().expect("address");
    let router = Router::new().route(
        "/api/v1/call/{command}",
        post(|request: Request| async move {
            let authorization = request
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            Json(CommandResponse::new(
                OperationId::new(),
                serde_json::json!(if authorization.ends_with('a') {
                    "window-a"
                } else {
                    "window-b"
                }),
            ))
        }),
    );
    let _task = tokio::spawn(async move { axum::serve(listener, router).await });
    let registry = RemoteDesktopRegistry::new().expect("registry");
    let base_url = format!("http://{address}");
    registry
        .connect(
            "window-a",
            "shared-name",
            &base_url,
            format!("{}a", "x".repeat(32)),
        )
        .await
        .expect("window a");
    registry
        .connect(
            "window-b",
            "shared-name",
            &base_url,
            format!("{}b", "x".repeat(32)),
        )
        .await
        .expect("window b");

    assert_eq!(
        registry
            .call(
                "window-a",
                "shared-name",
                "ping",
                serde_json::json!({}),
                None
            )
            .await
            .expect("call a"),
        "window-a"
    );
    assert_eq!(
        registry
            .call(
                "window-b",
                "shared-name",
                "ping",
                serde_json::json!({}),
                None
            )
            .await
            .expect("call b"),
        "window-b"
    );
    registry.disconnect_window("window-a").await;
    assert!(
        registry
            .call(
                "window-a",
                "shared-name",
                "ping",
                serde_json::json!({}),
                None
            )
            .await
            .is_err()
    );
    assert!(
        registry
            .call(
                "window-b",
                "shared-name",
                "ping",
                serde_json::json!({}),
                None
            )
            .await
            .is_ok()
    );
    assert_eq!(
        format!("{:?}", RemoteCredential("super-secret".to_string())),
        "RemoteCredential([REDACTED])"
    );
}

#[tokio::test]
async fn remote_calls_stay_on_the_bound_window_and_its_settings() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener");
    let address = listener.local_addr().expect("address");
    let router = Router::new().route(
        "/api/v1/call/{command}",
        post(|_request: Request| async move {
            Json(CommandResponse::new(
                OperationId::new(),
                serde_json::json!("bound"),
            ))
        }),
    );
    let _task = tokio::spawn(async move { axum::serve(listener, router).await });
    let registry = RemoteDesktopRegistry::new().expect("registry");
    let base_url = format!("http://{address}");
    registry
        .connect("host-abc", "active-host-client", &base_url, "x".repeat(32))
        .await
        .expect("host window");

    assert!(
        registry
            .call(
                "main",
                "active-host-client",
                "get_projects",
                serde_json::json!({}),
                None
            )
            .await
            .is_err()
    );
    assert_eq!(
        registry
            .call(
                "host-abc",
                "active-host-client",
                "get_projects",
                serde_json::json!({}),
                None
            )
            .await
            .expect("host window"),
        "bound"
    );
    assert_eq!(
        registry
            .call(
                "settings-host-abc",
                "active-host-client",
                "get_projects",
                serde_json::json!({}),
                None
            )
            .await
            .expect("host settings window"),
        "bound"
    );
    _task.abort();
}

#[tokio::test]
async fn single_ws_multiplexer_shares_one_socket_and_replays_after_sequence_on_reconnect() {
    let ws_connections = Arc::new(AtomicUsize::new(0));
    let observed_protocols = Arc::new(Mutex::new(Vec::<String>::new()));
    let observed_attaches = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let drop_first_socket = Arc::new(std::sync::atomic::AtomicBool::new(true));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");

    let ws_count = Arc::clone(&ws_connections);
    let protos = Arc::clone(&observed_protocols);
    let attaches = Arc::clone(&observed_attaches);
    let drop_flag = Arc::clone(&drop_first_socket);

    let router = Router::new()
        .route(
            "/api/v1/auth/ws-ticket",
            post(|| async {
                Json(crate::ws_ticket::IssuedWsTicket {
                    ticket: "single-use-ticket-123".to_string(),
                    expires_at_ms: u64::MAX,
                })
            }),
        )
        .route(
            "/api/v1/ws",
            get(move |headers: HeaderMap, upgrade: WebSocketUpgrade| {
                let ws_count = Arc::clone(&ws_count);
                let protos = Arc::clone(&protos);
                let attaches = Arc::clone(&attaches);
                let drop_flag = Arc::clone(&drop_flag);
                async move {
                    let conn_num = ws_count.fetch_add(1, Ordering::SeqCst) + 1;
                    if let Some(proto) = headers
                        .get("sec-websocket-protocol")
                        .and_then(|v| v.to_str().ok())
                    {
                        protos.lock().await.push(proto.to_string());
                    }
                    upgrade
                        .protocols(["dimo.v1"])
                        .on_upgrade(move |socket: WebSocket| async move {
                            let (mut tx, mut rx) = socket.split();
                            let mut seen_subs = 0usize;
                            while let Some(Ok(AxumWsMessage::Text(text))) = rx.next().await {
                                let msg: serde_json::Value =
                                    serde_json::from_str(&text).expect("json");
                                if msg.get("type").and_then(|v| v.as_str()) == Some("attach") {
                                    let req = msg["request"].clone();
                                    attaches.lock().await.push(req.clone());
                                    let sub_id =
                                        req["subscription_id"].as_str().unwrap().to_string();
                                    let resource = req["resource"].as_str().unwrap().to_string();
                                    let seq = if conn_num == 1 { 7 } else { 8 };
                                    let event = serde_json::json!({
                                        "type": "event",
                                        "subscription_id": sub_id,
                                        "event": {
                                            "sequence": seq,
                                            "kind": resource,
                                            "payload": { "conn": conn_num, "seq": seq }
                                        }
                                    });
                                    let _ = tx
                                        .send(AxumWsMessage::Text(event.to_string().into()))
                                        .await;
                                    seen_subs += 1;
                                    // After all 3 subscriptions attach on conn 1, drop socket to test reconnect replay.
                                    if conn_num == 1
                                        && seen_subs == 3
                                        && drop_flag.swap(false, Ordering::SeqCst)
                                    {
                                        let _ = tx.close().await;
                                        break;
                                    }
                                }
                            }
                        })
                }
            }),
        );
    let server_task = tokio::spawn(async move { axum::serve(listener, router).await });

    let registry = RemoteDesktopRegistry::new().expect("registry");
    let base_url = format!("http://{addr}");
    registry
        .connect("host-1", "active-host-client", &base_url, "t".repeat(32))
        .await
        .expect("connect");

    let (host_tx, mut host_rx) = mpsc::unbounded_channel();
    let (conv1_tx, mut conv1_rx) = mpsc::unbounded_channel();
    let (conv2_tx, mut conv2_rx) = mpsc::unbounded_channel();

    let host_sub_id = Uuid::new_v4();
    let conv1_sub_id = Uuid::new_v4();
    let conv2_sub_id = Uuid::new_v4();

    registry
        .listen_host_event(
            Arc::new(move |_win, _chan, payload| {
                let _ = host_tx.send(payload.clone());
            }),
            "host-1",
            "active-host-client",
            "projects-changed".to_string(),
            host_sub_id,
        )
        .await
        .expect("host listen");

    registry
        .subscribe_events(
            "host-1",
            "active-host-client",
            serde_json::json!({
                "resource": "conversation",
                "conversation_id": Uuid::new_v4(),
                "after_sequence": 0
            }),
            Arc::new(move |ev| {
                let _ = conv1_tx.send(ev);
            }),
            conv1_sub_id,
        )
        .await
        .expect("conv1 sub");

    registry
        .subscribe_events(
            "host-1",
            "active-host-client",
            serde_json::json!({
                "resource": "conversation",
                "conversation_id": Uuid::new_v4(),
                "after_sequence": 0
            }),
            Arc::new(move |ev| {
                let _ = conv2_tx.send(ev);
            }),
            conv2_sub_id,
        )
        .await
        .expect("conv2 sub");

    // All 3 receive conn 1 (seq 7) over a SINGLE WS, then reconnect and receive conn 2 (seq 8).
    let h1 = tokio::time::timeout(std::time::Duration::from_secs(3), host_rx.recv())
        .await
        .expect("h1 timeout")
        .expect("h1");
    let c1 = tokio::time::timeout(std::time::Duration::from_secs(3), conv1_rx.recv())
        .await
        .expect("c1 timeout")
        .expect("c1");
    let c2 = tokio::time::timeout(std::time::Duration::from_secs(3), conv2_rx.recv())
        .await
        .expect("c2 timeout")
        .expect("c2");
    assert_eq!(h1["seq"], 7);
    assert_eq!(c1["sequence"], 7);
    assert_eq!(c2["sequence"], 7);

    // Wait for reconnect delivery (conn 2, seq 8).
    let h2 = tokio::time::timeout(std::time::Duration::from_secs(4), host_rx.recv())
        .await
        .expect("h2 timeout")
        .expect("h2");
    let c1_2 = tokio::time::timeout(std::time::Duration::from_secs(4), conv1_rx.recv())
        .await
        .expect("c1_2 timeout")
        .expect("c1_2");
    let c2_2 = tokio::time::timeout(std::time::Duration::from_secs(4), conv2_rx.recv())
        .await
        .expect("c2_2 timeout")
        .expect("c2_2");
    assert_eq!(h2["seq"], 8);
    assert_eq!(c1_2["sequence"], 8);
    assert_eq!(c2_2["sequence"], 8);

    // Verify ticket protocol was used and exactly 2 connections total (1 initial + 1 reconnect).
    assert_eq!(ws_connections.load(Ordering::SeqCst), 2);
    let protos_guard = observed_protocols.lock().await;
    assert!(
        protos_guard
            .iter()
            .all(|p| p.contains("dimo.ticket.single-use-ticket-123"))
    );

    // Verify reconnect replayed after_sequence == 7 for all 3 subscriptions!
    let attaches_guard = observed_attaches.lock().await;
    let replayed: Vec<_> = attaches_guard
        .iter()
        .filter(|req| req["after_sequence"] == 7)
        .collect();
    assert_eq!(replayed.len(), 3, "attaches were: {:?}", *attaches_guard);

    // Verify cancel_subscription detaches and emits subscription_closed.
    registry.cancel_subscription(conv1_sub_id).await;
    let closed = tokio::time::timeout(std::time::Duration::from_secs(2), conv1_rx.recv())
        .await
        .expect("closed timeout")
        .expect("closed");
    assert_eq!(closed["kind"], "subscription_closed");
    assert!(
        registry
            .subscription_owners
            .read()
            .await
            .get(&conv1_sub_id)
            .is_none()
    );

    registry.disconnect("host-1", "active-host-client").await;
    server_task.abort();
}

#[tokio::test]
async fn ws_ticket_404_falls_back_to_legacy_token_protocol() {
    let observed_proto = Arc::new(Mutex::new(None::<String>));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let proto_capture = Arc::clone(&observed_proto);

    let router = Router::new()
        .route(
            "/api/v1/auth/ws-ticket",
            post(|| async { StatusCode::NOT_FOUND }),
        )
        .route(
            "/api/v1/ws",
            get(move |headers: HeaderMap, upgrade: WebSocketUpgrade| {
                let proto_capture = Arc::clone(&proto_capture);
                async move {
                    if let Some(proto) = headers
                        .get("sec-websocket-protocol")
                        .and_then(|v| v.to_str().ok())
                    {
                        *proto_capture.lock().await = Some(proto.to_string());
                    }
                    upgrade.protocols(["dimo.v1"]).on_upgrade(
                        |mut socket: WebSocket| async move {
                            while let Some(Ok(AxumWsMessage::Text(text))) = socket.recv().await {
                                let msg: serde_json::Value =
                                    serde_json::from_str(&text).unwrap();
                                if msg["type"] == "attach" {
                                    let sub_id = msg["request"]["subscription_id"]
                                        .as_str()
                                        .unwrap();
                                    let ev = serde_json::json!({
                                        "type": "event",
                                        "subscription_id": sub_id,
                                        "event": { "sequence": 1, "kind": "ok", "payload": "legacy" }
                                    });
                                    let _ = socket
                                        .send(AxumWsMessage::Text(ev.to_string().into()))
                                        .await;
                                }
                            }
                        },
                    )
                }
            }),
        );
    let server_task = tokio::spawn(async move { axum::serve(listener, router).await });

    let registry = RemoteDesktopRegistry::new().expect("registry");
    let token = "legacy-token-0123456789abcdefghij".to_string();
    let expected_proto = super::token_protocol(&token);
    registry
        .connect(
            "host-legacy",
            "active-host-client",
            &format!("http://{addr}"),
            token,
        )
        .await
        .expect("connect");

    let (tx, mut rx) = mpsc::unbounded_channel();
    registry
        .subscribe_events(
            "host-legacy",
            "active-host-client",
            serde_json::json!({
                "resource": "conversation",
                "conversation_id": Uuid::new_v4(),
                "after_sequence": 0
            }),
            Arc::new(move |ev| {
                let _ = tx.send(ev);
            }),
            Uuid::new_v4(),
        )
        .await
        .expect("subscribe");

    let ev = tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
        .await
        .expect("timeout")
        .expect("event");
    assert_eq!(ev["payload"], "legacy");

    let seen = observed_proto.lock().await.clone().expect("proto");
    assert!(seen.contains(&expected_proto), "got proto: {seen}");

    registry
        .disconnect("host-legacy", "active-host-client")
        .await;
    server_task.abort();
}

#[tokio::test]
async fn bound_json_uses_verified_http_fallback_and_restricts_routes() {
    let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fallback = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary = format!("http://{}", dead.local_addr().unwrap());
    let alternate = format!("http://{}", fallback.local_addr().unwrap());
    drop(dead);
    let router = Router::new()
        .route(
            "/health",
            get(|| async { Json(serde_json::json!({"ok":true,"host_id":"test-host"})) }),
        )
        .route(
            "/api/v1/mcp-oauth/grants",
            get(|| async { Json(serde_json::json!({"grants":[]})) }),
        )
        .route(
            "/api/v1/secrets/{id}/decline",
            post(|| async { StatusCode::NO_CONTENT }),
        );
    let server = tokio::spawn(async move { axum::serve(fallback, router).await });
    let registry = RemoteDesktopRegistry::new().unwrap();
    registry
        .connect_with_options(
            "host-test",
            "active",
            &primary,
            "x".repeat(32),
            RemoteConnectOptions {
                candidate_endpoints: vec![alternate.clone()],
                expected_host_id: Some("test-host".into()),
                is_ssh: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let grants = "/api/v1/mcp-oauth/grants";
    assert!(
        registry
            .request_json("host-other", "active", grants, None, None)
            .await
            .is_err()
    );
    let result = registry
        .request_json("settings-host-test", "active", grants, None, None)
        .await
        .unwrap();
    assert_eq!(result, serde_json::json!({"grants":[]}));
    assert_eq!(
        registry
            .active_route_info("host-test", "active")
            .await
            .unwrap()
            .0,
        alternate
    );
    assert!(
        registry
            .request_json(
                "host-test",
                "active",
                "/api/v1/secrets/req-1/decline",
                Some("POST"),
                None
            )
            .await
            .unwrap()
            .is_null()
    );
    for path in [
        "/api/v1/desktop/invoke/test",
        "/api/v1/secrets/%2e%2e/submit",
        "//invalid",
        "/api/v1/mcp-oauth/grants",
    ] {
        assert!(super::remote_json_method(path, Some("POST")).is_err());
    }
    server.abort();
}

#[tokio::test]
async fn active_route_failover_switches_from_dead_primary_to_healthy_fallback() {
    // Reserve a dead primary port by binding and immediately dropping the listener.
    let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("dead bind");
    let dead_addr = dead_listener.local_addr().expect("dead addr");
    drop(dead_listener);

    // Start a healthy fallback server.
    let fallback_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("fallback bind");
    let fallback_addr = fallback_listener.local_addr().expect("fallback addr");

    let fallback_router = Router::new()
        .route(
            "/health",
            get(|| async {
                Json(serde_json::json!({
                    "status": "ok",
                    "host_id": "host-failover-1",
                    "name": "Fallback Host"
                }))
            }),
        )
        .route(
            "/api/v1/auth/ws-ticket",
            post(|| async {
                Json(crate::ws_ticket::IssuedWsTicket {
                    ticket: "fallback-ticket-999".to_string(),
                    expires_at_ms: u64::MAX,
                })
            }),
        )
        .route(
            "/api/v1/ws",
            get(|upgrade: WebSocketUpgrade| async move {
                upgrade
                    .protocols(["dimo.v1"])
                    .on_upgrade(|mut socket: WebSocket| async move {
                        while let Some(Ok(AxumWsMessage::Text(text))) = socket.recv().await {
                            let msg: serde_json::Value = serde_json::from_str(&text).unwrap();
                            if msg["type"] == "attach" {
                                let sub_id = msg["request"]["subscription_id"].as_str().unwrap();
                                let ev = serde_json::json!({
                                    "type": "event",
                                    "subscription_id": sub_id,
                                    "event": {
                                        "sequence": 42,
                                        "kind": "failover_ok",
                                        "payload": "from-fallback"
                                    }
                                });
                                let _ = socket
                                    .send(AxumWsMessage::Text(ev.to_string().into()))
                                    .await;
                            }
                        }
                    })
            }),
        );
    let fallback_task =
        tokio::spawn(async move { axum::serve(fallback_listener, fallback_router).await });

    let bus = Arc::new(crate::HostEventBus::new());
    let mut bus_rx = bus.subscribe();
    let registry = RemoteDesktopRegistry::new().expect("registry");
    registry.attach_event_bus(Arc::clone(&bus));

    let dead_url = format!("http://{dead_addr}");
    let fallback_url = format!("http://{fallback_addr}");

    registry
        .connect_with_options(
            "host-failover",
            "active-host-client",
            &dead_url,
            "z".repeat(32),
            RemoteConnectOptions {
                candidate_endpoints: vec![dead_url.clone(), fallback_url.clone()],
                expected_host_id: Some("host-failover-1".to_string()),
                expected_host_pubkey: None,
                security_floor: SecurityFloor::PlaintextAllowed,
                // Use is_ssh=true here so local 127.0.0.1 test servers are probed during failover.
                is_ssh: true,
                active_route_kind: Some("direct".to_string()),
            },
        )
        .await
        .expect("connect");

    let (tx, mut rx) = mpsc::unbounded_channel();
    registry
        .subscribe_events(
            "host-failover",
            "active-host-client",
            serde_json::json!({
                "resource": "conversation",
                "conversation_id": Uuid::new_v4(),
                "after_sequence": 0
            }),
            Arc::new(move |ev| {
                let _ = tx.send(ev);
            }),
            Uuid::new_v4(),
        )
        .await
        .expect("subscribe");

    let ev = tokio::time::timeout(std::time::Duration::from_secs(6), rx.recv())
        .await
        .expect("failover event timeout")
        .expect("event");
    assert_eq!(ev["payload"], "from-fallback");

    let (active_url, _kind, epoch) = registry
        .active_route_info("host-failover", "active-host-client")
        .await
        .expect("route info");
    assert_eq!(active_url, fallback_url);
    assert!(epoch >= 1);

    // Verify host-client-route-changed event was emitted on HostEventBus.
    let route_event = tokio::time::timeout(std::time::Duration::from_secs(2), bus_rx.recv())
        .await
        .expect("route event timeout")
        .expect("route event");
    assert_eq!(route_event.channel, HOST_CLIENT_ROUTE_CHANGED);
    assert_eq!(route_event.payload["previousBaseUrl"], dead_url);
    assert_eq!(route_event.payload["baseUrl"], fallback_url);

    registry
        .disconnect("host-failover", "active-host-client")
        .await;
    fallback_task.abort();
}

#[tokio::test]
async fn e2ee_required_security_floor_fails_closed_when_handshake_unavailable() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let router = Router::new().route(
        "/api/v1/e2ee/handshake",
        get(|| async { StatusCode::NOT_FOUND.into_response() }),
    );
    let task = tokio::spawn(async move { axum::serve(listener, router).await });

    let registry = RemoteDesktopRegistry::new().expect("registry");
    registry
        .connect_with_options(
            "host-e2ee",
            "active-host-client",
            &format!("http://{addr}"),
            "k".repeat(32),
            RemoteConnectOptions {
                security_floor: SecurityFloor::E2eeRequired,
                ..Default::default()
            },
        )
        .await
        .expect("connect");

    let err = registry
        .call(
            "host-e2ee",
            "active-host-client",
            "ping",
            serde_json::json!({}),
            None,
        )
        .await
        .expect_err("must fail closed when E2eeRequired");
    assert!(err.to_string().contains("E2EE"), "got: {err}");

    task.abort();
}

#[test]
fn pong_deadline_triggers_at_45_seconds() {
    use std::time::Duration;
    let base = tokio::time::Instant::now();
    assert!(!super::pong_deadline_exceeded(
        base,
        base + Duration::from_secs(44)
    ));
    assert!(super::pong_deadline_exceeded(
        base,
        base + Duration::from_secs(45)
    ));
    assert!(super::pong_deadline_exceeded(
        base,
        base + Duration::from_secs(90)
    ));
}
