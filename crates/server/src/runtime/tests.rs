use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use remote_protocol::ReachabilityOrigin;

use super::{
    ServerConfig, origin_allowed, origin_matches_request_host, set_extra_browser_origins,
    set_published_reachability, with_published_reachability,
};

fn config(listen: &str, allow_lan: bool) -> ServerConfig {
    ServerConfig::default()
        .with_listen_addr(listen.parse::<SocketAddr>().expect("listen"), allow_lan)
        .expect("listen policy")
}

#[test]
fn loopback_listen_accepts_the_browser_origin() {
    set_extra_browser_origins(Vec::<String>::new());
    let config = ServerConfig::default();
    assert!(origin_allowed(&config, "http://127.0.0.1:17891"));
    assert!(origin_allowed(&config, "http://localhost:17891"));
    assert!(origin_allowed(&config, "http://127.0.0.1:3001"));
    assert!(!origin_allowed(&config, "http://192.168.1.20:17891"));
    assert!(!origin_allowed(&config, "https://attacker.invalid"));
}

#[test]
fn unspecified_listen_accepts_loopback_and_lan_on_the_same_port() {
    set_extra_browser_origins(Vec::<String>::new());
    let config = config("0.0.0.0:17891", true);
    assert!(origin_allowed(&config, "http://127.0.0.1:17891"));
    assert!(origin_allowed(&config, "http://localhost:17891"));
    assert!(origin_allowed(&config, "http://127.0.0.1:3001"));
    assert!(origin_allowed(&config, "http://192.168.1.20:17891"));
    assert!(!origin_allowed(&config, "http://192.168.1.20:3001"));
    assert!(!origin_allowed(&config, "https://attacker.invalid"));
    assert!(!origin_allowed(&config, "http://8.8.8.8:17891"));
}

#[test]
fn bearer_token_trims_and_accepts_common_prefixes() {
    use super::bearer_token;
    assert_eq!(
        bearer_token("Bearer secret-token"),
        Some("secret-token".to_string())
    );
    assert_eq!(
        bearer_token("  bearer secret-token  "),
        Some("secret-token".to_string())
    );
    assert_eq!(bearer_token("Bearer "), None);
    assert_eq!(bearer_token("Basic abc"), None);
}

#[test]
fn published_reachability_is_accepted() {
    set_extra_browser_origins(Vec::<String>::new());
    let config = ServerConfig {
        listen_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 17891),
        reachability: vec![ReachabilityOrigin {
            origin: "https://host.example.ts.net".to_string(),
            kind: "tailscale".to_string(),
        }],
        ..ServerConfig::default()
    };
    assert!(origin_allowed(&config, "https://host.example.ts.net"));
}

#[test]
fn public_tunnel_origin_matching_host_header_is_allowed() {
    set_extra_browser_origins(Vec::<String>::new());
    assert!(origin_matches_request_host(
        "http://47.109.140.92:13630",
        Some("47.109.140.92:13630")
    ));
    assert!(!origin_matches_request_host(
        "http://attacker.invalid",
        Some("47.109.140.92:13630")
    ));
}

#[test]
fn live_published_tunnel_joins_pairing_reachability() {
    set_published_reachability(Vec::<ReachabilityOrigin>::new());
    set_published_reachability([ReachabilityOrigin::published("http://47.109.140.92:13630")]);
    let merged =
        with_published_reachability(&[ReachabilityOrigin::lan("http://192.168.1.20:17891")]);
    assert_eq!(
        merged
            .iter()
            .map(|item| item.origin.as_str())
            .collect::<Vec<_>>(),
        vec!["http://47.109.140.92:13630", "http://192.168.1.20:17891"]
    );
    set_published_reachability(Vec::<ReachabilityOrigin>::new());
}

#[test]
fn extra_browser_origin_can_use_a_public_tunnel_port() {
    set_extra_browser_origins(["http://47.109.140.92:13630"]);
    let config = ServerConfig::default();
    assert!(origin_allowed(&config, "http://47.109.140.92:13630"));
    assert!(!origin_allowed(&config, "http://8.8.8.8:17891"));
    set_extra_browser_origins(Vec::<String>::new());
}

#[tokio::test]
async fn call_route_accepts_payloads_above_default_axum_body_limit() {
    use std::str::FromStr;

    use application::{ApplicationCore, SqliteConversationRepository};
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use tower::ServiceExt;

    use super::{ServerRuntime, ServerToken};

    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory database");
    let core = ApplicationCore::new(SqliteConversationRepository::new(pool));
    let app = ServerRuntime::new(
        ServerConfig::default(),
        ServerToken::new("call-secret-with-at-least-32-bytes"),
        core,
    )
    .router();

    // 3 MiB JSON body exceeds Axum's 2 MiB default limit and must reach the
    // command handler (returning 404 for unknown command) rather than 413.
    let large_value = "a".repeat(3 * 1024 * 1024);
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/call/nonexistent_large_upload_check")
                .header("authorization", "Bearer call-secret-with-at-least-32-bytes")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "operation_id": remote_protocol::OperationId::new(),
                        "args": { "payload": large_value }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_ne!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn ws_ticket_and_e2ee_v2_runtime_integration() {
    use std::str::FromStr;

    use application::{ApplicationCore, SqliteConversationRepository};
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use tower::ServiceExt;

    use super::{ServerRuntime, ServerToken};

    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory database");
    let core = ApplicationCore::new(SqliteConversationRepository::new(pool));
    let token = "ws-ticket-test-secret-with-32-bytes";
    let config = ServerConfig::default()
        .with_host_identity("host-ws-ticket-test", Vec::new())
        .with_allowed_origins(["https://web.example"]);
    let app = ServerRuntime::new(config, ServerToken::new(token), core).router();

    // 1. /health exposes host_identity_pubkey and CORS exposes all 5 E2EE v2 headers.
    let health_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/health")
                .header("origin", "https://web.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(health_resp.status(), StatusCode::OK);
    let exposed = health_resp
        .headers()
        .get("access-control-expose-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    for hdr in [
        crate::e2ee::HEADER_E2EE_VERSION,
        crate::e2ee::HEADER_E2EE_HOST_ID,
        crate::e2ee::HEADER_E2EE_HOST_PUB,
        crate::e2ee::HEADER_E2EE_TS,
        crate::e2ee::HEADER_E2EE_SERVER_SIG,
    ] {
        assert!(exposed.contains(hdr), "CORS must expose {hdr}");
    }
    let health_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(health_resp.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    let expected_pub =
        crate::host::connectivity::host_identity::global_host_identity().public_key_b64url();
    assert_eq!(health_json["host_identity_pubkey"], expected_pub);

    // 2. /api/v1/capabilities exposes host_identity_pubkey.
    let caps_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/capabilities")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(caps_resp.status(), StatusCode::OK);
    let caps: remote_protocol::ServerCapabilities =
        serde_json::from_slice(&to_bytes(caps_resp.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(
        caps.host_identity_pubkey.as_deref(),
        Some(expected_pub.as_str())
    );

    // 3. Issue a single-use WS ticket with empty body.
    let ticket_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/ws-ticket")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ticket_resp.status(), StatusCode::OK);
    let issued: crate::ws_ticket::IssuedWsTicket = serde_json::from_slice(
        &to_bytes(ticket_resp.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(!issued.ticket.is_empty());

    // 4. First use on /api/v1/ws authenticates (reaches ws_handler -> 400 missing upgrade headers, not 401).
    let first_ws = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/ws")
                .header(
                    "sec-websocket-protocol",
                    format!("dimo.v1, dimo.ticket.{}", issued.ticket),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(first_ws.status(), StatusCode::UNAUTHORIZED);

    // 5. Replaying the same ticket is rejected with 401, even if a valid dimo.token.* is also present.
    let valid_token_b64 = URL_SAFE_NO_PAD.encode(token.as_bytes());
    let replay_ws = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/ws")
                .header(
                    "sec-websocket-protocol",
                    format!(
                        "dimo.v1, dimo.ticket.{}, dimo.token.{valid_token_b64}",
                        issued.ticket
                    ),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(replay_ws.status(), StatusCode::UNAUTHORIZED);

    // 6. Legacy dimo.token.* without dimo.ticket.* still authenticates.
    let legacy_ws = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/ws")
                .header(
                    "sec-websocket-protocol",
                    format!("dimo.v1, dimo.token.{valid_token_b64}"),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(legacy_ws.status(), StatusCode::UNAUTHORIZED);
}
