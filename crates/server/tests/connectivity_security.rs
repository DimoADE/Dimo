use std::{
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use application::{ApplicationCore, SqliteConversationRepository};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State, WebSocketUpgrade},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use db::models::conversation_event::{AppendConversationEvent, ConversationEventRecord};
use ring::{
    agreement::{ECDH_P256, EphemeralPrivateKey},
    rand::SystemRandom,
};
use server::{
    AuthenticatedCredential, ServerConfig, ServerRuntime, ServerToken,
    desktop::remote_desktop::{RemoteConnectOptions, RemoteDesktopRegistry, SecurityFloor},
    e2ee::{
        HEADER_E2EE, HEADER_E2EE_CLIENT_PUB, HEADER_E2EE_HOST_ID, HEADER_E2EE_HOST_PUB,
        HEADER_E2EE_SERVER_PUB, HEADER_E2EE_SERVER_SIG, HEADER_E2EE_SESSION, HEADER_E2EE_TS,
        get_or_create_session_for_client_pub,
    },
    host_identity::{HostIdentity, global_host_identity},
    ws_ticket::{
        IssuedWsTicket, WsTicketError, WsTicketStore, now_ms, parse_ws_ticket_request,
        resolve_requested_e2ee_session_id, ws_e2ee_session_from_protocols,
        ws_ticket_from_protocols,
    },
};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tokio::sync::{Mutex, mpsc};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error as WebSocketError, client::IntoClientRequest},
};
use uuid::Uuid;

const TEST_TOKEN: &str = "connectivity-security-secret-token-32bytes";

async fn test_sqlite_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory database");
    sqlx::migrate!("../db/migrations")
        .run(&pool)
        .await
        .expect("migrations");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .expect("disable foreign keys for test fixture");
    pool
}

async fn append_conversation_event(pool: &SqlitePool, conversation_id: Uuid, kind: &str) {
    let normalized_json = format!(r#"{{"kind":"{kind}"}}"#);
    ConversationEventRecord::append(
        pool,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: None,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            source: "host",
            event_kind: kind,
            normalized_json: &normalized_json,
            raw_json: None,
            idempotency_key: None,
        },
    )
    .await
    .expect("append event");
}

fn generate_p256_pub_b64() -> String {
    let rng = SystemRandom::new();
    let priv_key = EphemeralPrivateKey::generate(&ECDH_P256, &rng).expect("generate P-256 key");
    let pub_key = priv_key
        .compute_public_key()
        .expect("compute P-256 public key");
    BASE64.encode(pub_key.as_ref())
}

async fn spawn_router(router: Router) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral loopback port");
    let addr = listener.local_addr().expect("listener local_addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (addr, handle)
}

#[derive(Clone)]
enum MitmAttackMode {
    /// Replace `x-dimo-e2ee-server-pub` with an attacker P-256 key while leaving
    /// the real Host's Ed25519 signature and Host public key untouched.
    TamperServerPubOnly,
    /// Replace `x-dimo-e2ee-server-pub` with an attacker P-256 key, swap
    /// `x-dimo-e2ee-host-pub` to a rogue Ed25519 key, and re-sign the transcript.
    ResignWithRogueEd25519(Arc<HostIdentity>),
}

#[derive(Clone)]
struct MitmProxyState {
    upstream_base_url: String,
    http: reqwest::Client,
    mode: MitmAttackMode,
    intercepted_count: Arc<AtomicUsize>,
}

async fn mitm_handshake_proxy(State(state): State<MitmProxyState>, headers: HeaderMap) -> Response {
    state.intercepted_count.fetch_add(1, Ordering::SeqCst);

    let client_pub = headers
        .get(HEADER_E2EE_CLIENT_PUB)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let upstream_resp = state
        .http
        .get(format!("{}/api/v1/e2ee/handshake", state.upstream_base_url))
        .header(HEADER_E2EE_CLIENT_PUB, &client_pub)
        .send()
        .await
        .expect("MITM upstream handshake request");

    let status = upstream_resp.status();
    let upstream_headers = upstream_resp.headers().clone();
    let body_bytes = upstream_resp
        .bytes()
        .await
        .expect("MITM upstream handshake body");

    let mut response = Response::builder()
        .status(status)
        .body(Body::from(body_bytes))
        .expect("build MITM response");
    for (name, value) in &upstream_headers {
        if let (Ok(axum_name), Ok(axum_val)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            response.headers_mut().insert(axum_name, axum_val);
        }
    }

    // Generate an attacker-controlled valid NIST P-256 uncompressed public key.
    let attacker_server_pub = generate_p256_pub_b64();
    response.headers_mut().insert(
        HeaderName::from_static(HEADER_E2EE_SERVER_PUB),
        HeaderValue::from_str(&attacker_server_pub).expect("attacker server pub header"),
    );

    if let MitmAttackMode::ResignWithRogueEd25519(rogue_identity) = &state.mode {
        let host_id = response
            .headers()
            .get(HEADER_E2EE_HOST_ID)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let session_id = response
            .headers()
            .get(HEADER_E2EE_SESSION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let unix_ts = response
            .headers()
            .get(HEADER_E2EE_TS)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .expect("upstream unix ts");

        let rogue_sig = rogue_identity.sign_e2ee_v2_handshake(
            &host_id,
            &session_id,
            &client_pub,
            &attacker_server_pub,
            unix_ts,
        );
        response.headers_mut().insert(
            HeaderName::from_static(HEADER_E2EE_HOST_PUB),
            HeaderValue::from_str(&rogue_identity.public_key_b64url()).expect("rogue pub header"),
        );
        response.headers_mut().insert(
            HeaderName::from_static(HEADER_E2EE_SERVER_SIG),
            HeaderValue::from_str(&rogue_sig).expect("rogue sig header"),
        );
    }

    response
}

#[tokio::test]
async fn relay_mitm_tampered_server_pub_is_rejected() {
    let pool = test_sqlite_pool().await;
    let core = ApplicationCore::new(SqliteConversationRepository::new(pool));
    let config = ServerConfig::default().with_host_identity("host-mitm-target", Vec::new());
    let runtime = ServerRuntime::new(config, ServerToken::new(TEST_TOKEN), core);
    let (real_addr, real_handle) = spawn_router(runtime.router()).await;
    let real_base_url = format!("http://{real_addr}");
    let real_host_pubkey = global_host_identity().public_key_b64url();

    let registry = RemoteDesktopRegistry::new().expect("registry");

    // Positive control: connecting directly to the real Host with pinned Ed25519 key succeeds.
    registry
        .connect_with_options(
            "win-direct",
            "profile-direct",
            &real_base_url,
            TEST_TOKEN.to_string(),
            RemoteConnectOptions {
                expected_host_id: Some("host-mitm-target".to_string()),
                expected_host_pubkey: Some(real_host_pubkey.clone()),
                security_floor: SecurityFloor::E2eeRequired,
                ..Default::default()
            },
        )
        .await
        .expect("connect direct");
    let caps = registry
        .capabilities("win-direct", "profile-direct")
        .await
        .expect("direct pinned E2EE v2 capabilities must succeed");
    assert_eq!(
        caps.host_identity_pubkey.as_deref(),
        Some(real_host_pubkey.as_str())
    );
    let direct_session = registry
        .active_e2ee_session("win-direct", "profile-direct")
        .await
        .expect("direct E2EE session established");
    assert_eq!(format!("{:?}", direct_session.version), "V2");

    // Sub-case A: MITM replaces x-dimo-e2ee-server-pub with a valid attacker P-256 key,
    // leaving the real Host's Ed25519 signature intact.
    let tamper_hits = Arc::new(AtomicUsize::new(0));
    let tamper_proxy = Router::new()
        .route("/api/v1/e2ee/handshake", get(mitm_handshake_proxy))
        .with_state(MitmProxyState {
            upstream_base_url: real_base_url.clone(),
            http: reqwest::Client::new(),
            mode: MitmAttackMode::TamperServerPubOnly,
            intercepted_count: Arc::clone(&tamper_hits),
        });
    let (tamper_addr, tamper_handle) = spawn_router(tamper_proxy).await;

    // Both pinned and unpinned E2eeRequired clients must reject the tampered signature.
    for (window, pinned) in [
        ("win-mitm-a-pinned", Some(real_host_pubkey.clone())),
        ("win-mitm-a-unpinned", None),
    ] {
        registry
            .connect_with_options(
                window,
                "profile-mitm",
                &format!("http://{tamper_addr}"),
                TEST_TOKEN.to_string(),
                RemoteConnectOptions {
                    expected_host_id: Some("host-mitm-target".to_string()),
                    expected_host_pubkey: pinned,
                    security_floor: SecurityFloor::E2eeRequired,
                    ..Default::default()
                },
            )
            .await
            .expect("register profile");
        let err = registry
            .capabilities(window, "profile-mitm")
            .await
            .expect_err("MITM tampered server_pub must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("signature verification failed"),
            "expected Ed25519 signature failure, got: {msg}"
        );
        assert!(
            registry
                .active_e2ee_session(window, "profile-mitm")
                .await
                .is_none(),
            "rejected MITM handshake must not cache an E2EE session"
        );
    }
    assert_eq!(tamper_hits.load(Ordering::SeqCst), 2);

    // Sub-case B: MITM replaces x-dimo-e2ee-server-pub AND re-signs with a rogue Ed25519 key.
    // A client that pinned the real Host's expected_host_pubkey must reject it.
    let rogue_dir = tempfile::tempdir().expect("rogue tempdir");
    let rogue_identity = Arc::new(
        HostIdentity::load_or_create_at(&rogue_dir.path().join("rogue-host-identity.json"))
            .expect("create rogue identity"),
    );
    assert_ne!(
        rogue_identity.public_key_b64url(),
        real_host_pubkey,
        "rogue Ed25519 key must differ from real Host key"
    );

    let rogue_hits = Arc::new(AtomicUsize::new(0));
    let rogue_proxy = Router::new()
        .route("/api/v1/e2ee/handshake", get(mitm_handshake_proxy))
        .with_state(MitmProxyState {
            upstream_base_url: real_base_url,
            http: reqwest::Client::new(),
            mode: MitmAttackMode::ResignWithRogueEd25519(rogue_identity),
            intercepted_count: Arc::clone(&rogue_hits),
        });
    let (rogue_addr, rogue_handle) = spawn_router(rogue_proxy).await;

    registry
        .connect_with_options(
            "win-mitm-b",
            "profile-mitm",
            &format!("http://{rogue_addr}"),
            TEST_TOKEN.to_string(),
            RemoteConnectOptions {
                expected_host_id: Some("host-mitm-target".to_string()),
                expected_host_pubkey: Some(real_host_pubkey),
                security_floor: SecurityFloor::E2eeRequired,
                ..Default::default()
            },
        )
        .await
        .expect("register rogue profile");
    let err = registry
        .capabilities("win-mitm-b", "profile-mitm")
        .await
        .expect_err("MITM rogue Ed25519 re-sign must be rejected against pinned key");
    let msg = err.to_string();
    assert!(
        msg.contains("public key mismatch"),
        "expected pinned public key mismatch error, got: {msg}"
    );
    assert!(
        registry
            .active_e2ee_session("win-mitm-b", "profile-mitm")
            .await
            .is_none()
    );
    assert_eq!(rogue_hits.load(Ordering::SeqCst), 1);

    registry.disconnect("win-direct", "profile-direct").await;
    tamper_handle.abort();
    rogue_handle.abort();
    real_handle.abort();
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
type WsHandshakeResponse = tokio_tungstenite::tungstenite::http::Response<Option<Vec<u8>>>;
type WsConnectResult = Result<(WsStream, WsHandshakeResponse), WebSocketError>;

async fn connect_ws_with_protocols(addr: std::net::SocketAddr, protocols: &str) -> WsConnectResult {
    let mut req = format!("ws://{addr}/api/v1/ws")
        .into_client_request()
        .expect("build ws request");
    req.headers_mut().insert(
        "sec-websocket-protocol",
        tokio_tungstenite::tungstenite::http::HeaderValue::from_str(protocols)
            .expect("valid protocol header"),
    );
    connect_async(req).await
}

fn assert_ws_unauthorized(result: WsConnectResult, context: &str) {
    match result {
        Err(WebSocketError::Http(resp)) => {
            assert_eq!(
                resp.status().as_u16(),
                401,
                "{context}: expected HTTP 401, got {}",
                resp.status()
            );
        }
        Err(other) => panic!("{context}: expected HTTP 401 error, got {other:?}"),
        Ok(_) => panic!("{context}: expected 401 Unauthorized, but WebSocket upgraded"),
    }
}

#[tokio::test]
async fn ws_ticket_single_use_replay_expiry_and_session_binding() {
    let pool = test_sqlite_pool().await;
    let core = ApplicationCore::new(SqliteConversationRepository::new(pool));
    let config = ServerConfig::default().with_host_identity("host-ws-ticket-sec", Vec::new());
    let runtime = ServerRuntime::new(config, ServerToken::new(TEST_TOKEN), core);
    let (addr, server_handle) = spawn_router(runtime.router()).await;
    let base_url = format!("http://{addr}");
    let http = reqwest::Client::new();

    // Establish two distinct real E2EE sessions on the Host so both IDs exist in the session store.
    let establish_session = |client: reqwest::Client, url: String| async move {
        let resp = client
            .get(format!("{url}/api/v1/e2ee/handshake"))
            .header(HEADER_E2EE_CLIENT_PUB, generate_p256_pub_b64())
            .send()
            .await
            .expect("handshake");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        resp.headers()
            .get(HEADER_E2EE_SESSION)
            .and_then(|v| v.to_str().ok())
            .expect("session header")
            .to_string()
    };
    let sess_a = establish_session(http.clone(), base_url.clone()).await;
    let sess_b = establish_session(http.clone(), base_url.clone()).await;
    assert_ne!(sess_a, sess_b);

    // Unauthenticated ws-ticket request must be rejected with 401.
    let unauth = http
        .post(format!("{base_url}/api/v1/auth/ws-ticket"))
        .json(&serde_json::json!({ "e2ee_session_id": sess_a }))
        .send()
        .await
        .expect("unauth ws-ticket");
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    let issue_ticket = |client: reqwest::Client, url: String, session_id: String| async move {
        let before = now_ms();
        let resp = client
            .post(format!("{url}/api/v1/auth/ws-ticket"))
            .bearer_auth(TEST_TOKEN)
            .json(&serde_json::json!({ "e2ee_session_id": session_id }))
            .send()
            .await
            .expect("issue ws-ticket");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let issued: IssuedWsTicket = resp.json().await.expect("parse IssuedWsTicket");
        assert!(!issued.ticket.is_empty());
        assert!(issued.expires_at_ms > before);
        issued
    };

    // 1. Valid bound ticket + matching dimo.e2ee.<sess_a> upgrades with 101 Switching Protocols.
    let ticket_1 = issue_ticket(http.clone(), base_url.clone(), sess_a.clone()).await;
    let (mut ws, upgrade_resp) = connect_ws_with_protocols(
        addr,
        &format!(
            "dimo.v1, dimo.ticket.{}, dimo.e2ee.{sess_a}",
            ticket_1.ticket
        ),
    )
    .await
    .expect("valid bound ws ticket must upgrade");
    assert_eq!(upgrade_resp.status().as_u16(), 101);
    assert_eq!(
        upgrade_resp
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok()),
        Some("dimo.v1")
    );
    let _ = ws.close(None).await;

    // 2. Replaying the exact same ticket a second time must be rejected with 401 Unauthorized.
    let replay = connect_ws_with_protocols(
        addr,
        &format!(
            "dimo.v1, dimo.ticket.{}, dimo.e2ee.{sess_a}",
            ticket_1.ticket
        ),
    )
    .await;
    assert_ws_unauthorized(replay, "replayed ws ticket");

    // 3. Presenting a ticket bound to sess_a with dimo.e2ee.<sess_b> must be rejected with 401.
    let ticket_2 = issue_ticket(http.clone(), base_url.clone(), sess_a.clone()).await;
    let wrong_session = connect_ws_with_protocols(
        addr,
        &format!(
            "dimo.v1, dimo.ticket.{}, dimo.e2ee.{sess_b}",
            ticket_2.ticket
        ),
    )
    .await;
    assert_ws_unauthorized(wrong_session, "mismatched e2ee_session_id");

    // 4. Presenting a ticket bound to sess_a WITHOUT dimo.e2ee.<sess_a> must be rejected with 401.
    let ticket_3 = issue_ticket(http.clone(), base_url.clone(), sess_a.clone()).await;
    let missing_session =
        connect_ws_with_protocols(addr, &format!("dimo.v1, dimo.ticket.{}", ticket_3.ticket)).await;
    assert_ws_unauthorized(
        missing_session,
        "missing dimo.e2ee subprotocol for bound ticket",
    );

    server_handle.abort();

    // 5. Expired ticket must be rejected with 401 Unauthorized over real HTTP + WS upgrade
    // (using a short-TTL WsTicketStore so the test completes deterministically in <200ms).
    let short_ttl_store = Arc::new(WsTicketStore::with_limits(50, 16));
    let expired_app = Router::new()
        .route(
            "/api/v1/auth/ws-ticket",
            post({
                let store = Arc::clone(&short_ttl_store);
                move |headers: HeaderMap, body: axum::body::Bytes| {
                    let store = Arc::clone(&store);
                    async move {
                        let req = parse_ws_ticket_request(&body).expect("ws ticket body");
                        let sid = resolve_requested_e2ee_session_id(&req, &headers);
                        let issued = store.issue_with_credential(
                            AuthenticatedCredential::host_console_owner(),
                            sid,
                            now_ms(),
                        );
                        Json(issued)
                    }
                }
            }),
        )
        .route(
            "/api/v1/ws",
            get({
                let store = Arc::clone(&short_ttl_store);
                move |headers: HeaderMap, upgrade: WebSocketUpgrade| {
                    let store = Arc::clone(&store);
                    async move {
                        let protos = headers
                            .get("sec-websocket-protocol")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        let Some(ticket) = ws_ticket_from_protocols(protos) else {
                            return StatusCode::UNAUTHORIZED.into_response();
                        };
                        let presented_sid = ws_e2ee_session_from_protocols(protos);
                        if store
                            .consume_credential(&ticket, presented_sid.as_deref(), now_ms())
                            .is_err()
                        {
                            return StatusCode::UNAUTHORIZED.into_response();
                        }
                        upgrade.protocols(["dimo.v1"]).on_upgrade(|_| async {})
                    }
                }
            }),
        );
    let (exp_addr, exp_handle) = spawn_router(expired_app).await;

    let exp_ticket: IssuedWsTicket = http
        .post(format!("http://{exp_addr}/api/v1/auth/ws-ticket"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .expect("issue short-ttl ticket")
        .json()
        .await
        .expect("parse short-ttl ticket");

    tokio::time::sleep(Duration::from_millis(80)).await;
    let expired_ws = connect_ws_with_protocols(
        exp_addr,
        &format!("dimo.v1, dimo.ticket.{}", exp_ticket.ticket),
    )
    .await;
    assert_ws_unauthorized(expired_ws, "expired ws ticket");

    // Deterministic unit check on WsTicketStore expiry error variant.
    let deterministic = WsTicketStore::with_limits(10, 8);
    let det_issued = deterministic.issue(None, 1_000);
    assert_eq!(
        deterministic.consume(&det_issued.ticket, None, det_issued.expires_at_ms + 1),
        Err(WsTicketError::Expired)
    );

    exp_handle.abort();
}

#[tokio::test]
async fn pinned_e2ee_v2_refuses_v1_and_plaintext_downgrade() {
    let registry = RemoteDesktopRegistry::new().expect("registry");
    let pinned_pubkey = global_host_identity().public_key_b64url();

    // 1. Legacy unsigned E2EE v1 server (valid P-256 handshake headers, NO v2 version/sig headers).
    let v1_protected_hits = Arc::new(AtomicUsize::new(0));
    let v1_router = Router::new()
        .route(
            "/api/v1/e2ee/handshake",
            get(|headers: HeaderMap| async move {
                let client_pub = headers
                    .get(HEADER_E2EE_CLIENT_PUB)
                    .and_then(|v| v.to_str().ok())
                    .expect("client pub header");
                let session = get_or_create_session_for_client_pub(client_pub)
                    .expect("create legacy v1 session");
                let mut resp = StatusCode::OK.into_response();
                resp.headers_mut().insert(
                    HeaderName::from_static(HEADER_E2EE_SESSION),
                    HeaderValue::from_str(&session.session_id).expect("session id header"),
                );
                resp.headers_mut().insert(
                    HeaderName::from_static(HEADER_E2EE_SERVER_PUB),
                    HeaderValue::from_str(&session.server_pub_b64).expect("server pub header"),
                );
                resp
            }),
        )
        .route(
            "/api/v1/capabilities",
            get({
                let hits = Arc::clone(&v1_protected_hits);
                move || {
                    let hits = Arc::clone(&hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }
            }),
        );
    let (v1_addr, v1_handle) = spawn_router(v1_router).await;

    registry
        .connect_with_options(
            "win-v1-downgrade",
            "profile-v1",
            &format!("http://{v1_addr}"),
            TEST_TOKEN.to_string(),
            RemoteConnectOptions {
                expected_host_pubkey: Some(pinned_pubkey),
                security_floor: SecurityFloor::E2eeRequired,
                ..Default::default()
            },
        )
        .await
        .expect("connect pinned v1 target");

    let v1_err = registry
        .capabilities("win-v1-downgrade", "profile-v1")
        .await
        .expect_err("pinned E2EE v2 client must refuse unsigned v1 handshake");
    let v1_msg = v1_err.to_string();
    assert!(
        v1_msg.contains("unsigned E2EE v1") && v1_msg.contains("refusing downgrade"),
        "expected v2->v1 downgrade refusal error, got: {v1_msg}"
    );
    assert!(
        registry
            .active_e2ee_session("win-v1-downgrade", "profile-v1")
            .await
            .is_none()
    );
    assert_eq!(
        v1_protected_hits.load(Ordering::SeqCst),
        0,
        "client must fail closed before sending authenticated requests"
    );

    // 2. Broken handshake server returning HTTP 500: SecurityFloor::E2eeRequired must refuse
    //    to silently downgrade to plaintext.
    let broken_protected_hits = Arc::new(AtomicUsize::new(0));
    let broken_router = Router::new()
        .route(
            "/api/v1/e2ee/handshake",
            get(|| async { StatusCode::INTERNAL_SERVER_ERROR.into_response() }),
        )
        .route(
            "/api/v1/capabilities",
            get({
                let hits = Arc::clone(&broken_protected_hits);
                move || {
                    let hits = Arc::clone(&hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }
            }),
        )
        .route(
            "/api/v1/call/{command}",
            post({
                let hits = Arc::clone(&broken_protected_hits);
                move || {
                    let hits = Arc::clone(&hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }
            }),
        );
    let (broken_addr, broken_handle) = spawn_router(broken_router).await;

    registry
        .connect_with_options(
            "win-plaintext-downgrade",
            "profile-broken",
            &format!("http://{broken_addr}"),
            TEST_TOKEN.to_string(),
            RemoteConnectOptions {
                security_floor: SecurityFloor::E2eeRequired,
                ..Default::default()
            },
        )
        .await
        .expect("connect E2eeRequired profile");

    let cap_err = registry
        .capabilities("win-plaintext-downgrade", "profile-broken")
        .await
        .expect_err("E2eeRequired must fail closed on HTTP 500 handshake");
    let cap_msg = cap_err.to_string();
    assert!(
        cap_msg.contains("E2EE") && cap_msg.contains("500"),
        "expected E2EE fail-closed error mentioning HTTP 500, got: {cap_msg}"
    );

    let call_err = registry
        .call(
            "win-plaintext-downgrade",
            "profile-broken",
            "ping",
            serde_json::json!({}),
            None,
        )
        .await
        .expect_err("E2eeRequired call must fail closed on HTTP 500 handshake");
    assert!(
        call_err.to_string().contains("E2EE"),
        "expected E2EE fail-closed error on call, got: {call_err}"
    );
    assert!(
        registry
            .active_e2ee_session("win-plaintext-downgrade", "profile-broken")
            .await
            .is_none()
    );
    assert_eq!(
        broken_protected_hits.load(Ordering::SeqCst),
        0,
        "client must never fall back to plaintext when SecurityFloor::E2eeRequired"
    );

    v1_handle.abort();
    broken_handle.abort();
}

#[derive(Clone, Debug)]
struct ObservedTicketHeaders {
    e2ee_version: Option<String>,
    e2ee_session: Option<String>,
}

#[derive(Clone, Default)]
struct ObservedMuxTraffic {
    ws_connections: Arc<AtomicUsize>,
    ws_protocols: Arc<Mutex<Vec<String>>>,
    ws_ticket_e2ee_headers: Arc<Mutex<Vec<ObservedTicketHeaders>>>,
}

async fn observe_mux_traffic(
    State(obs): State<ObservedMuxTraffic>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_string();
    if path == "/api/v1/auth/ws-ticket" {
        let e2ee_version = request
            .headers()
            .get(HEADER_E2EE)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let e2ee_session = request
            .headers()
            .get(HEADER_E2EE_SESSION)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        obs.ws_ticket_e2ee_headers
            .lock()
            .await
            .push(ObservedTicketHeaders {
                e2ee_version,
                e2ee_session,
            });
    }
    let captured_ws_proto = if path == "/api/v1/ws" {
        obs.ws_connections.fetch_add(1, Ordering::SeqCst);
        request
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned)
    } else {
        None
    };

    let response = next.run(request).await;

    if let Some(proto) = captured_ws_proto {
        assert_eq!(
            response.status(),
            StatusCode::SWITCHING_PROTOCOLS,
            "expected multiplexed WS upgrade to succeed with 101"
        );
        obs.ws_protocols.lock().await.push(proto);
    }

    response
}

#[tokio::test]
async fn single_ws_mux_e2ee_v2_and_ws_ticket_end_to_end() {
    let pool = test_sqlite_pool().await;
    let conv1 = Uuid::new_v4();
    let conv2 = Uuid::new_v4();
    append_conversation_event(&pool, conv1, "turn_started").await;
    append_conversation_event(&pool, conv2, "turn_started").await;

    let core = ApplicationCore::new(SqliteConversationRepository::new(pool.clone()));
    let config = ServerConfig::default().with_host_identity("host-e2ee-mux-e2e", Vec::new());
    let runtime = ServerRuntime::new(config, ServerToken::new(TEST_TOKEN), core);
    let observed = ObservedMuxTraffic::default();
    let router = runtime.router().layer(middleware::from_fn_with_state(
        observed.clone(),
        observe_mux_traffic,
    ));
    let (addr, server_handle) = spawn_router(router).await;

    let real_host_pubkey = global_host_identity().public_key_b64url();
    let registry = RemoteDesktopRegistry::new().expect("registry");
    registry
        .connect_with_options(
            "win-mux",
            "profile-mux",
            &format!("http://{addr}"),
            TEST_TOKEN.to_string(),
            RemoteConnectOptions {
                expected_host_id: Some("host-e2ee-mux-e2e".to_string()),
                expected_host_pubkey: Some(real_host_pubkey.clone()),
                security_floor: SecurityFloor::E2eeRequired,
                ..Default::default()
            },
        )
        .await
        .expect("connect mux profile");

    let (host_tx, _host_rx) = mpsc::unbounded_channel();
    let (conv1_tx, mut conv1_rx) = mpsc::unbounded_channel();
    let (conv2_tx, mut conv2_rx) = mpsc::unbounded_channel();

    // Open 3 concurrent subscriptions: 1 host event listener + 2 conversation streams.
    registry
        .listen_host_event(
            Arc::new(move |_win, _chan, payload| {
                let _ = host_tx.send(payload.clone());
            }),
            "win-mux",
            "profile-mux",
            "projects-stream".to_string(),
            Uuid::new_v4(),
        )
        .await
        .expect("listen host event");

    registry
        .subscribe_events(
            "win-mux",
            "profile-mux",
            serde_json::json!({
                "resource": "conversation",
                "conversation_id": conv1,
                "after_sequence": 0
            }),
            Arc::new(move |ev| {
                let _ = conv1_tx.send(ev);
            }),
            Uuid::new_v4(),
        )
        .await
        .expect("subscribe conv1");

    registry
        .subscribe_events(
            "win-mux",
            "profile-mux",
            serde_json::json!({
                "resource": "conversation",
                "conversation_id": conv2,
                "after_sequence": 0
            }),
            Arc::new(move |ev| {
                let _ = conv2_tx.send(ev);
            }),
            Uuid::new_v4(),
        )
        .await
        .expect("subscribe conv2");

    // Both conversation streams receive their E2EE-encrypted snapshots over the single mux socket.
    let snap1 = tokio::time::timeout(Duration::from_secs(5), conv1_rx.recv())
        .await
        .expect("conv1 snapshot timeout")
        .expect("conv1 snapshot");
    let snap2 = tokio::time::timeout(Duration::from_secs(5), conv2_rx.recv())
        .await
        .expect("conv2 snapshot timeout")
        .expect("conv2 snapshot");
    assert_eq!(snap1["kind"], "subscription_snapshot");
    assert_eq!(snap1["sequence"], 1);
    assert_eq!(snap2["kind"], "subscription_snapshot");
    assert_eq!(snap2["sequence"], 1);

    // Append live events to both conversations and verify bidirectional E2EE WS delivery.
    append_conversation_event(&pool, conv1, "content_delta").await;
    append_conversation_event(&pool, conv2, "turn_completed").await;

    let live1 = tokio::time::timeout(Duration::from_secs(5), conv1_rx.recv())
        .await
        .expect("conv1 live timeout")
        .expect("conv1 live event");
    let live2 = tokio::time::timeout(Duration::from_secs(5), conv2_rx.recv())
        .await
        .expect("conv2 live timeout")
        .expect("conv2 live event");
    assert_eq!(live1["kind"], "content_delta");
    assert_eq!(live1["sequence"], 2);
    assert_eq!(live2["kind"], "turn_completed");
    assert_eq!(live2["sequence"], 2);

    // 1. Handshake verified E2EE v2 Ed25519 signature and populated active_e2ee_session.
    let session = registry
        .active_e2ee_session("win-mux", "profile-mux")
        .await
        .expect("active_e2ee_session must be populated after E2EE v2 handshake");
    assert_eq!(format!("{:?}", session.version), "V2");
    assert_eq!(
        session.host_identity_pubkey.as_deref(),
        Some(real_host_pubkey.as_str())
    );
    assert_eq!(session.host_id.as_deref(), Some("host-e2ee-mux-e2e"));

    // 2. ws-ticket issuance was itself E2EE-encrypted with the established session.
    let ticket_headers = observed.ws_ticket_e2ee_headers.lock().await;
    assert_eq!(
        ticket_headers.len(),
        1,
        "expected exactly 1 ws-ticket request"
    );
    assert_eq!(ticket_headers[0].e2ee_version.as_deref(), Some("v1"));
    assert_eq!(
        ticket_headers[0].e2ee_session.as_deref(),
        Some(session.session_id.as_str())
    );

    // 3. Exactly 1 WebSocket connection opened for all 3 concurrent subscriptions.
    assert_eq!(
        observed.ws_connections.load(Ordering::SeqCst),
        1,
        "all concurrent subscriptions must multiplex over exactly 1 WebSocket connection"
    );

    // 4. WS upgrade used dimo.ticket.* (NEVER dimo.token.*) AND dimo.e2ee.<session_id>.
    let protos = observed.ws_protocols.lock().await;
    assert_eq!(protos.len(), 1);
    let proto = &protos[0];
    assert!(
        proto.contains("dimo.ticket."),
        "WS upgrade must use dimo.ticket.*, got: {proto}"
    );
    assert!(
        !proto.contains("dimo.token."),
        "WS upgrade must NEVER leak dimo.token.*, got: {proto}"
    );
    assert!(
        proto.contains(&format!("dimo.e2ee.{}", session.session_id)),
        "WS upgrade must bind dimo.e2ee.<session_id>, got: {proto}"
    );

    registry.disconnect("win-mux", "profile-mux").await;
    server_handle.abort();
}
