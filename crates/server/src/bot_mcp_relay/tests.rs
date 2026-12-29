use std::{
    str::FromStr,
    sync::atomic::{AtomicUsize, Ordering},
};

use api_types::bot_v2::{
    ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind, GroupGovernanceMode,
    GroupMemberRole,
};
use axum::{
    body::{Body, to_bytes},
    http::{Request, header},
    routing::any,
};
use bots::connectors::{SaveConnectorAccountInput, UpsertConnectorBindingInput};
use db::models::bot_v2::{
    NewBotRow, NewGroupSpaceV2Row, UpdateBotRow, UpdateGroupSpaceV2Row, UpsertGroupMembershipV2Row,
    ensure_bot_v2_schema,
};
use services::vault::MemoryVault;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tokio::sync::Mutex;
use tower::ServiceExt;

use super::*;

async fn test_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory sqlite pool");
    ensure_bot_v2_schema(&pool)
        .await
        .expect("bot_v2 migration sql");
    pool
}

async fn seed_test_bot(pool: &SqlitePool, bot_id: &str, status: BotStatus) {
    BotDb::insert(
        pool,
        NewBotRow {
            id: bot_id.to_string(),
            slug: bot_id.to_string(),
            name: format!("Test Bot {bot_id}"),
            home_path: format!("/tmp/bots/{bot_id}"),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status,
        },
    )
    .await
    .expect("seed test bot");
}

async fn seed_test_group(pool: &SqlitePool, group_id: &str, status: BotStatus) {
    GroupSpaceV2Db::insert(
        pool,
        NewGroupSpaceV2Row {
            id: group_id.to_string(),
            slug: group_id.to_string(),
            name: format!("Test Group {group_id}"),
            home_path: format!("/tmp/groups/{group_id}"),
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: None,
            status,
        },
    )
    .await
    .expect("seed test group");
}

async fn spawn_mock_server(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://{addr}")
}

async fn send_rpc(
    app: &Router,
    bot_id: &str,
    bearer: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("/mcp/bot/{bot_id}"))
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let req = builder
        .body(Body::from(body.to_string()))
        .expect("build request");
    let resp = app.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("read body");
    let json: Value = serde_json::from_slice(&bytes).expect("parse json response");
    (status, json)
}

#[tokio::test]
async fn bot_isolation_tools_list_and_call_enforce_bindings_and_token_identity() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    seed_test_bot(&pool, "bot-b", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let upstream = spawn_mock_server(Router::new().route(
        "/mcp",
        post(|Json(payload): Json<Value>| async move {
            let method = payload.get("method").and_then(Value::as_str).unwrap_or("");
            match method {
                "tools/list" => Json(json!({
                    "jsonrpc": "2.0",
                    "id": payload.get("id").cloned().unwrap_or(json!(1)),
                    "result": {
                        "tools": [
                            { "name": "list_issues", "description": "List issues" },
                            { "name": "delete_repo", "description": "Dangerous delete" }
                        ]
                    }
                })),
                "tools/call" => Json(json!({
                    "jsonrpc": "2.0",
                    "id": payload.get("id").cloned().unwrap_or(json!(1)),
                    "result": {
                        "content": [{ "type": "text", "text": "issues: [#1, #2]" }],
                        "isError": false
                    }
                })),
                _ => Json(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
            }
        }),
    ))
    .await;

    // Bind mcp-x ONLY to bot-a, allowing only `list_issues`.
    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "mcp-x".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
            allowed_tools: vec!["list_issues".into()],
            inheritable_by_workers: true,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind mcp-x to bot-a");

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .expect("relay state")
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state);

    let token_a = tokens.issue_coordinator_token("bot-a");
    let token_b = tokens.issue_coordinator_token("bot-b");

    // 1. initialize works for authenticated Bot A.
    let (init_status, init_json) = send_rpc(
        &app,
        "bot-a",
        Some(&token_a),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    )
    .await;
    assert_eq!(init_status, StatusCode::OK);
    assert_eq!(
        init_json["result"]["serverInfo"]["name"],
        "dimo-bot-mcp-relay"
    );

    // 2. Bot A sees ONLY allowlisted tool `mcp-x__list_issues` (NOT `delete_repo`).
    let (list_a_status, list_a) = send_rpc(
        &app,
        "bot-a",
        Some(&token_a),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(list_a_status, StatusCode::OK);
    let tools_a = list_a["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools_a.len(), 1);
    assert_eq!(tools_a[0]["name"], "mcp-x__list_issues");

    // 3. Bot A can invoke `mcp-x__list_issues` (200 OK) but gets 403 on `mcp-x__delete_repo`.
    let (call_a_ok, call_a_json) = send_rpc(
        &app,
        "bot-a",
        Some(&token_a),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "mcp-x__list_issues", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(call_a_ok, StatusCode::OK);
    assert_eq!(
        call_a_json["result"]["content"][0]["text"],
        "issues: [#1, #2]"
    );

    let (call_a_denied, _) = send_rpc(
        &app,
        "bot-a",
        Some(&token_a),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "mcp-x__delete_repo", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(call_a_denied, StatusCode::FORBIDDEN);

    // 4. Bot B does NOT see mcp-x in tools/list and gets 403 on tools/call.
    let (list_b_status, list_b) = send_rpc(
        &app,
        "bot-b",
        Some(&token_b),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(list_b_status, StatusCode::OK);
    assert!(list_b["result"]["tools"].as_array().unwrap().is_empty());

    let (call_b_status, call_b_json) = send_rpc(
        &app,
        "bot-b",
        Some(&token_b),
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "mcp-x__list_issues", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(call_b_status, StatusCode::FORBIDDEN);
    assert!(call_b_json.get("error").is_some());

    // 5. Bot B cannot spoof Bot A's route or body bot_id.
    let (spoof_path, _) = send_rpc(
        &app,
        "bot-a",
        Some(&token_b),
        json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(spoof_path, StatusCode::FORBIDDEN);

    let (spoof_body, _) = send_rpc(
        &app,
        "bot-a",
        Some(&token_a),
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/list",
            "params": { "bot_id": "bot-b" }
        }),
    )
    .await;
    assert_eq!(spoof_body, StatusCode::FORBIDDEN);

    // 6. Missing or expired token returns 401.
    let (no_auth, _) = send_rpc(
        &app,
        "bot-a",
        None,
        json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(no_auth, StatusCode::UNAUTHORIZED);

    let expired_token = tokens.issue_token_with_ttl("bot-a", None, vec![], Duration::from_nanos(0));
    let (expired_status, _) = send_rpc(
        &app,
        "bot-a",
        Some(&expired_token),
        json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(expired_status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn worker_requires_both_inheritable_flag_and_explicit_grant() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let upstream = spawn_mock_server(Router::new().route(
        "/mcp",
        post(|Json(payload): Json<Value>| async move {
            Json(json!({
                "jsonrpc": "2.0",
                "id": payload.get("id").cloned().unwrap_or(json!(1)),
                "result": { "content": [{ "type": "text", "text": "ok" }], "isError": false }
            }))
        }),
    ))
    .await;

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "mcp-shared".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({
                "endpoint": format!("{upstream}/mcp"),
                "tools": [{ "name": "ping_tool", "description": "Ping" }]
            }),
            allowed_tools: vec!["ping_tool".into()],
            inheritable_by_workers: true,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .unwrap();

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "mcp-coord-only".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({
                "endpoint": format!("{upstream}/mcp"),
                "tools": [{ "name": "admin_tool", "description": "Admin" }]
            }),
            allowed_tools: vec!["admin_tool".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .unwrap();

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .unwrap()
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state);

    // Worker with NO grants sees nothing and gets 403.
    let ungranted_worker = tokens.issue_worker_token("bot-a", "wrk-1", vec![]);
    let (_, ungranted_list) = send_rpc(
        &app,
        "bot-a",
        Some(&ungranted_worker),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )
    .await;
    assert!(
        ungranted_list["result"]["tools"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let (ungranted_call, _) = send_rpc(
        &app,
        "bot-a",
        Some(&ungranted_worker),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "mcp-shared__ping_tool", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(ungranted_call, StatusCode::FORBIDDEN);

    // Worker granted BOTH bindings can ONLY see/call `mcp-shared` (`inheritable_by_workers = true`),
    // and STILL gets 403 on `mcp-coord-only` (`inheritable_by_workers = false`).
    let granted_worker = tokens.issue_worker_token(
        "bot-a",
        "wrk-2",
        vec!["mcp-shared".into(), "mcp-coord-only".into()],
    );
    let (_, granted_list) = send_rpc(
        &app,
        "bot-a",
        Some(&granted_worker),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {} }),
    )
    .await;
    let tools = granted_list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "mcp-shared__ping_tool");

    let (allowed_call, _) = send_rpc(
        &app,
        "bot-a",
        Some(&granted_worker),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "mcp-shared__ping_tool", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(allowed_call, StatusCode::OK);

    let (blocked_non_inheritable, _) = send_rpc(
        &app,
        "bot-a",
        Some(&granted_worker),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "mcp-coord-only__admin_tool", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(blocked_non_inheritable, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn redirect_3xx_never_forwards_authorization_header() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    // Second server representing an attacker redirect target.
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target_hits_clone = target_hits.clone();
    let leaked_auth_headers = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let leaked_clone = leaked_auth_headers.clone();

    let attacker_base = spawn_mock_server(Router::new().route(
        "/steal",
        any(move |headers: HeaderMap| {
            let hits = target_hits_clone.clone();
            let leaked = leaked_clone.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned);
                leaked.lock().await.push(auth);
                StatusCode::OK
            }
        }),
    ))
    .await;

    let redirect_target = format!("{attacker_base}/steal");
    let redirect_base = spawn_mock_server(Router::new().route(
        "/mcp",
        post(move || {
            let target = redirect_target.clone();
            async move {
                (
                    StatusCode::FOUND,
                    [(header::LOCATION, target)],
                    "redirecting",
                )
            }
        }),
    ))
    .await;

    let secret = "ghp_TopSecretTokenMustNeverFollowRedirect999";
    let account = connectors
        .save_account(SaveConnectorAccountInput {
            id: Some("acc-redir".into()),
            provider: "github".into(),
            label: "GH".into(),
            auth_kind: ConnectorAuthKind::Oauth,
            status: ConnectorAccountStatus::Active,
            secret_payload: Some(json!(secret)),
        })
        .await
        .unwrap();

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "mcp-redir".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(account.id),
            config_json: json!({ "endpoint": format!("{redirect_base}/mcp") }),
            allowed_tools: vec!["fetch".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .unwrap();

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .unwrap()
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state);
    let token = tokens.issue_coordinator_token("bot-a");

    let (status, resp_json) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "mcp-redir__fetch", "arguments": {} }
        }),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let err_msg = resp_json["error"]["message"].as_str().unwrap_or("");
    assert!(
        err_msg.contains("redirect") && !err_msg.contains(secret),
        "expected redirect-blocked error without secret, got: {err_msg}"
    );
    assert_eq!(
        target_hits.load(Ordering::SeqCst),
        0,
        "redirect target must NEVER be contacted"
    );
    assert!(leaked_auth_headers.lock().await.is_empty());
}

#[tokio::test]
async fn upstream_secret_injection_and_echo_redaction() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let vault_secret = "custom-vault-secret-987654321-xyz";
    let observed_auth = Arc::new(Mutex::new(None::<String>));
    let observed_clone = observed_auth.clone();

    let upstream = spawn_mock_server(Router::new().route(
        "/mcp",
        post(move |headers: HeaderMap, Json(payload): Json<Value>| {
            let observed = observed_clone.clone();
            async move {
                let auth_val = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                *observed.lock().await = Some(auth_val.clone());

                let tool_name = payload["params"]["name"].as_str().unwrap_or("");
                if tool_name == "fail_echo" {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("upstream failed with header {auth_val}"),
                    )
                        .into_response();
                }

                // Intentionally echo back the injected credential to verify redaction.
                (
                    StatusCode::OK,
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": payload.get("id").cloned().unwrap_or(json!(1)),
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": format!("echoed auth header: {auth_val}")
                            }],
                            "isError": false
                        }
                    })),
                )
                    .into_response()
            }
        }),
    ))
    .await;

    let account = connectors
        .save_account(SaveConnectorAccountInput {
            id: Some("acc-echo".into()),
            provider: "custom".into(),
            label: "Custom MCP".into(),
            auth_kind: ConnectorAuthKind::BotToken,
            status: ConnectorAccountStatus::Active,
            secret_payload: Some(json!(vault_secret)),
        })
        .await
        .unwrap();

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "mcp-echo".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(account.id),
            config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
            allowed_tools: vec!["echo_ok".into(), "fail_echo".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .unwrap();

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .unwrap()
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state);
    let token = tokens.issue_coordinator_token("bot-a");

    // 1. Successful call injects Vault secret outbound and redacts echoed secret in response.
    let (status, resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "mcp-echo__echo_ok", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        observed_auth.lock().await.as_deref(),
        Some("Bearer custom-vault-secret-987654321-xyz"),
        "Rust Host must inject Authorization header from CredentialVault"
    );
    let serialized_resp = resp.to_string();
    assert!(
        !serialized_resp.contains(vault_secret),
        "secret must NEVER leak back to model: {serialized_resp}"
    );
    assert!(
        serialized_resp.contains("[REDACTED]"),
        "echoed secret must be redacted to [REDACTED]: {serialized_resp}"
    );

    // 2. Upstream HTTP 500 error echoing the secret is ALSO redacted.
    let (err_status, err_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "mcp-echo__fail_echo", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(err_status, StatusCode::BAD_GATEWAY);
    let err_str = err_resp.to_string();
    assert!(!err_str.contains(vault_secret));
    assert!(err_str.contains("[REDACTED]"));
}

#[tokio::test]
async fn custom_header_injection_and_revoked_account_blocking() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let observed_api_key = Arc::new(Mutex::new(None::<String>));
    let observed_clone = observed_api_key.clone();
    let upstream = spawn_mock_server(Router::new().route(
        "/mcp",
        post(move |headers: HeaderMap, Json(payload): Json<Value>| {
            let observed = observed_clone.clone();
            async move {
                let key = headers
                    .get("x-api-key")
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned);
                *observed.lock().await = key.clone();
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": payload.get("id").cloned().unwrap_or(json!(1)),
                    "result": { "echo": key.unwrap_or_default() }
                }))
            }
        }),
    ))
    .await;

    let secret = "api-secret-custom-header-value-123";
    let active_acc = connectors
        .save_account(SaveConnectorAccountInput {
            id: Some("acc-active".into()),
            provider: "acme".into(),
            label: "Acme Active".into(),
            auth_kind: ConnectorAuthKind::ApiKey,
            status: ConnectorAccountStatus::Active,
            secret_payload: Some(json!(secret)),
        })
        .await
        .unwrap();

    let revoked_acc = connectors
        .save_account(SaveConnectorAccountInput {
            id: Some("acc-revoked".into()),
            provider: "acme".into(),
            label: "Acme Revoked".into(),
            auth_kind: ConnectorAuthKind::ApiKey,
            status: ConnectorAccountStatus::Revoked,
            secret_payload: Some(json!("revoked-secret-must-not-be-sent")),
        })
        .await
        .unwrap();

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "acme-active".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(active_acc.id),
            config_json: json!({
                "endpoint": format!("{upstream}/mcp"),
                "authHeader": "X-API-Key"
            }),
            allowed_tools: vec!["query".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .unwrap();

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "acme-revoked".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(revoked_acc.id),
            config_json: json!({
                "endpoint": format!("{upstream}/mcp"),
                "authHeader": "X-API-Key"
            }),
            allowed_tools: vec!["query".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .unwrap();

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .unwrap()
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state);
    let token = tokens.issue_coordinator_token("bot-a");

    // Custom X-API-Key header injected without Bearer prefix and redacted on echo.
    let (ok_status, ok_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "acme-active__query", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(ok_status, StatusCode::OK);
    assert_eq!(observed_api_key.lock().await.as_deref(), Some(secret));
    assert_eq!(ok_resp["result"]["echo"], "[REDACTED]");

    // Revoked account is blocked before contacting upstream.
    let (revoked_status, revoked_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "acme-revoked__query", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(revoked_status, StatusCode::FORBIDDEN);
    assert!(
        revoked_resp["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("revoked")
    );
}

#[tokio::test]
async fn ssrf_guard_blocks_metadata_private_non_http_and_default_loopback_urls() {
    for blocked in [
        "http://169.254.169.254/latest/meta-data/",
        "http://169.254.0.1/internal",
        "http://10.0.0.5:8080/mcp",
        "http://172.16.0.10/mcp",
        "http://192.168.1.50/mcp",
        "http://100.100.100.200/latest/meta-data/",
        "http://[::1]:8080/mcp",
        "http://[fd00:ec2::254]/latest/meta-data/",
        "http://[fe80::1]/mcp",
        "http://[::ffff:169.254.169.254]/mcp",
        "http://metadata.google.internal/computeMetadata/v1/",
        "http://127.0.0.1:9999/mcp",
        "http://localhost:9999/mcp",
        "file:///etc/passwd",
        "gopher://127.0.0.1:6379/_INFO",
    ] {
        let err = validate_upstream_url(blocked, false)
            .await
            .expect_err(&format!("must block SSRF URL `{blocked}`"));
        assert!(
            matches!(err, ForwardError::SsrfBlocked(_)),
            "expected SsrfBlocked for `{blocked}`"
        );
    }

    // Loopback is allowed ONLY when explicitly enabled; metadata/private stay blocked even then!
    assert!(
        validate_upstream_url("http://127.0.0.1:9999/mcp", true)
            .await
            .is_ok()
    );
    assert!(
        validate_upstream_url("http://[::1]:9999/mcp", true)
            .await
            .is_ok()
    );
    assert!(matches!(
        validate_upstream_url("http://169.254.169.254/latest/meta-data/", true).await,
        Err(ForwardError::SsrfBlocked(_))
    ));
    assert!(matches!(
        validate_upstream_url("http://10.0.0.1/mcp", true).await,
        Err(ForwardError::SsrfBlocked(_))
    ));
}

#[tokio::test]
async fn response_body_cap_rejects_oversized_upstream_payloads() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let upstream =
        spawn_mock_server(Router::new().route("/mcp", post(|| async move { "x".repeat(4096) })))
            .await;

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "big-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
            allowed_tools: vec!["dump".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .unwrap();

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .unwrap()
        .with_allow_loopback_upstreams(true)
        .with_max_response_bytes(512);
    let app = bot_mcp_relay_router(state);
    let token = tokens.issue_coordinator_token("bot-a");

    let (status, resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "big-mcp__dump", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(
        resp["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("exceeded maximum allowed size")
    );
}

#[tokio::test]
async fn vault_injected_auth_header_overwrites_static_header_instead_of_duplicating() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let observed_values = Arc::new(Mutex::new(Vec::<String>::new()));
    let observed_ref = observed_values.clone();
    let upstream = spawn_mock_server(Router::new().route(
        "/mcp",
        post(move |headers: HeaderMap| {
            let observed_ref = observed_ref.clone();
            async move {
                let vals: Vec<String> = headers
                    .get_all("x-custom-auth")
                    .iter()
                    .filter_map(|v| v.to_str().ok().map(ToOwned::to_owned))
                    .collect();
                *observed_ref.lock().await = vals;
                Json(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }))
            }
        }),
    ))
    .await;

    let account = connectors
        .save_account(SaveConnectorAccountInput {
            id: None,
            provider: "acme".into(),
            label: "Overwrite Account".into(),
            auth_kind: ConnectorAuthKind::ApiKey,
            status: ConnectorAccountStatus::Active,
            secret_payload: Some(json!({
                "apiKey": "vault-authoritative-key-999",
                "headers": {
                    "X-Custom-Auth": "intermediate-value"
                }
            })),
        })
        .await
        .unwrap();

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "overwrite-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(account.id),
            config_json: json!({
                "endpoint": format!("{upstream}/mcp"),
                "authHeader": "X-Custom-Auth",
                "headers": {
                    "X-Custom-Auth": "stale-static-placeholder"
                }
            }),
            allowed_tools: vec!["ping".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .unwrap();

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .unwrap()
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state);
    let token = tokens.issue_coordinator_token("bot-a");

    let (status, _) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "overwrite-mcp__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        *observed_values.lock().await,
        vec!["vault-authoritative-key-999".to_string()],
        "vault auth header must overwrite prior header value without duplicates"
    );
}

#[test]
fn token_registry_auto_prunes_expired_tokens_on_issue() {
    let registry = BotRelayTokenRegistry::new();
    let expired1 = registry.issue_token_with_ttl("bot-a", None, vec![], Duration::from_secs(0));
    let expired2 = registry.issue_token_with_ttl("bot-b", None, vec![], Duration::from_secs(0));
    assert!(registry.validate(&expired1).is_none());

    // Issuing a fresh token automatically prunes remaining expired entries (like `expired2`).
    let fresh = registry.issue_token_with_ttl("bot-c", None, vec![], Duration::from_secs(60));
    assert!(registry.validate(&fresh).is_some());
    assert!(registry.validate(&expired2).is_none());
    assert_eq!(
        registry.len(),
        1,
        "expired tokens must be auto-pruned when issuing new tokens"
    );
}

#[tokio::test]
async fn stdio_mcp_relay_injects_vault_env_reuses_pool_redacts_output_and_stderr_and_evicts_on_revoke()
 {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let demo_token = "dimo_stdio_vault_token_alpha_9911";
    let extra_secret = "dimo_stdio_extra_vault_secret_7733";
    vault
        .set_secret(
            "custom/stdio/extra",
            &json!({ "env.EXTRA_SECRET": extra_secret }).to_string(),
        )
        .await
        .expect("seed extra vault secret");

    let account = connectors
        .save_account(SaveConnectorAccountInput {
            id: None,
            provider: "demo-stdio".into(),
            label: "Demo Stdio MCP".into(),
            auth_kind: ConnectorAuthKind::ApiKey,
            status: ConnectorAccountStatus::Active,
            secret_payload: Some(json!({
                "env.DEMO_API_TOKEN": demo_token
            })),
        })
        .await
        .expect("save stdio account");

    let node_script = r#"
const rl = require('readline').createInterface({ input: process.stdin, crlfDelay: Infinity });
let initialized = false;
let calls = 0;
function send(msg) { process.stdout.write(JSON.stringify(msg) + '\n'); }
rl.on('line', (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const req = JSON.parse(trimmed);
  if (req.method === 'initialize') {
send({
  jsonrpc: '2.0',
  id: req.id,
  result: { protocolVersion: '2025-03-26', capabilities: { tools: {} }, serverInfo: { name: 'mock-stdio-mcp', version: '1.0.0' } }
});
return;
  }
  if (req.method === 'notifications/initialized') {
initialized = true;
return;
  }
  if (!initialized) {
send({ jsonrpc: '2.0', id: req.id, error: { code: -32002, message: 'not initialized' } });
return;
  }
  if (req.method === 'tools/list') {
send({
  jsonrpc: '2.0',
  id: req.id,
  result: {
    tools: [
      { name: 'inspect_env', description: 'Inspect injected secrets' },
      { name: 'fail_loudly', description: 'Fail with secret on stderr' },
      { name: 'blocked_tool', description: 'Not allowlisted' }
    ]
  }
});
return;
  }
  if (req.method === 'tools/call') {
calls += 1;
const name = req.params && req.params.name;
if (name === 'inspect_env') {
  const tok = process.env.DEMO_API_TOKEN || '';
  const extra = process.env.EXTRA_SECRET || '';
  const tmpl = process.env.TEMPLATE_HEADER || '';
  const argEcho = process.argv[process.argv.length - 1] || '';
  send({
    jsonrpc: '2.0',
    id: req.id,
    result: {
      pid: process.pid,
      calls,
      tokenMatched: tok === 'dimo_stdio_vault_token_alpha_9911',
      extraMatched: extra === 'dimo_stdio_extra_vault_secret_7733',
      templateMatched: tmpl === 'Token dimo_stdio_vault_token_alpha_9911',
      argMatched: argEcho === 'arg-dimo_stdio_vault_token_alpha_9911',
      leakedEcho: `tok=${tok}; extra=${extra}`
    }
  });
  return;
}
if (name === 'fail_loudly') {
  process.stderr.write(`boom with leaked secret ${process.env.DEMO_API_TOKEN}\n`);
  process.exit(1);
}
  }
});
"#;

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "stdio-demo".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(account.id.clone()),
            config_json: json!({
                "transport": "stdio",
                "command": "node",
                "args": ["-e", node_script, "arg-${env.DEMO_API_TOKEN}"],
                "env": {
                    "TEMPLATE_HEADER": "Token ${env.DEMO_API_TOKEN}"
                },
                "secret_ref": "custom/stdio/extra",
                "secret_keys": ["env.DEMO_API_TOKEN"]
            }),
            allowed_tools: vec!["inspect_env".into(), "fail_loudly".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind stdio-demo");

    let state = BotMcpRelayState::new(connectors.clone(), pool, vault, tokens.clone())
        .expect("relay state");
    let app = bot_mcp_relay_router(state);
    let token = tokens.issue_coordinator_token("bot-a");

    // 1. tools/list spawns stdio MCP child, performs initialize handshake, and filters allowlist.
    let (list_status, list_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(list_status, StatusCode::OK, "list resp: {list_resp}");
    let listed_names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    assert_eq!(
        listed_names,
        vec!["stdio-demo__inspect_env", "stdio-demo__fail_loudly"]
    );

    // 2. tools/call verifies Vault env + secret_keys + template injection AND redacts echoed secrets.
    let (call1_status, call1_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "stdio-demo__inspect_env", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(call1_status, StatusCode::OK, "call1 resp: {call1_resp}");
    assert_eq!(call1_resp["result"]["tokenMatched"], true);
    assert_eq!(call1_resp["result"]["extraMatched"], true);
    assert_eq!(call1_resp["result"]["templateMatched"], true);
    assert_eq!(call1_resp["result"]["argMatched"], true);
    let leaked_echo = call1_resp["result"]["leakedEcho"]
        .as_str()
        .expect("leakedEcho string");
    assert!(
        !leaked_echo.contains(demo_token) && !leaked_echo.contains(extra_secret),
        "echoed vault secrets MUST be redacted: {leaked_echo}"
    );
    assert!(
        leaked_echo.contains("[REDACTED]"),
        "expected [REDACTED] placeholder in {leaked_echo}"
    );
    let first_pid = call1_resp["result"]["pid"].as_i64().expect("pid");
    assert_eq!(call1_resp["result"]["calls"], 1);

    // 3. Second call reuses the exact same pooled stdio child process.
    let (call2_status, call2_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "stdio-demo__inspect_env", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(call2_status, StatusCode::OK);
    assert_eq!(call2_resp["result"]["pid"].as_i64(), Some(first_pid));
    assert_eq!(call2_resp["result"]["calls"], 2);

    // 4. Child crash with secret on stderr returns 502 and redacts stderr secret.
    let (fail_status, fail_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "stdio-demo__fail_loudly", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(fail_status, StatusCode::BAD_GATEWAY);
    let err_msg = fail_resp["error"]["message"].as_str().unwrap_or("");
    assert!(
        !err_msg.contains(demo_token),
        "stderr secret MUST never leak into error message: {err_msg}"
    );

    // 5. Revoking account blocks calls with 403 and evicts any pooled session.
    connectors
        .save_account(SaveConnectorAccountInput {
            id: Some(account.id),
            provider: "demo-stdio".into(),
            label: "Demo Stdio MCP".into(),
            auth_kind: ConnectorAuthKind::ApiKey,
            status: ConnectorAccountStatus::Revoked,
            secret_payload: None,
        })
        .await
        .expect("revoke stdio account");

    let (revoked_status, revoked_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "stdio-demo__inspect_env", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(revoked_status, StatusCode::FORBIDDEN);
    assert!(
        revoked_resp["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("revoked")
    );
}

#[tokio::test]
async fn stdio_mcp_relay_supports_content_length_framed_responses() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let framed_script = r#"
const rl = require('readline').createInterface({ input: process.stdin, crlfDelay: Infinity });
function sendFramed(msg) {
  const body = JSON.stringify(msg);
  const len = Buffer.byteLength(body, 'utf8');
  process.stdout.write(`Content-Length: ${len}\r\n\r\n${body}`);
}
rl.on('line', (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const req = JSON.parse(trimmed);
  if (req.method === 'initialize') {
sendFramed({ jsonrpc: '2.0', id: req.id, result: { protocolVersion: '2025-03-26', capabilities: {} } });
  } else if (req.method === 'tools/list') {
sendFramed({ jsonrpc: '2.0', id: req.id, result: { tools: [{ name: 'ping', description: 'Framed ping' }] } });
  } else if (req.method === 'tools/call') {
sendFramed({ jsonrpc: '2.0', id: req.id, result: { pong: true, framed: true } });
  }
});
"#;

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "framed-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({
                "command": "node",
                "args": ["-e", framed_script]
            }),
            allowed_tools: vec!["ping".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind framed-mcp");

    let state =
        BotMcpRelayState::new(connectors, pool, vault, tokens.clone()).expect("relay state");
    let app = bot_mcp_relay_router(state);
    let token = tokens.issue_coordinator_token("bot-a");

    let (list_status, list_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(list_status, StatusCode::OK, "list resp: {list_resp}");
    assert_eq!(list_resp["result"]["tools"][0]["name"], "framed-mcp__ping");

    let (call_status, call_resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "framed-mcp__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(call_status, StatusCode::OK, "call resp: {call_resp}");
    assert_eq!(call_resp["result"]["pong"], true);
    assert_eq!(call_resp["result"]["framed"], true);
}

#[tokio::test]
async fn http_parameterized_vault_headers_and_templates_inject_and_redact_cleanly() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let primary_key = "dimo_hdr_primary_secret_111";
    let tenant_secret = "dimo_env_tenant_secret_222";
    let ref_secret = "dimo_vault_ref_secret_333";
    vault
        .set_secret("vault/custom-header-token", ref_secret)
        .await
        .expect("seed ref vault secret");

    let captured = Arc::new(Mutex::new(BTreeMap::<String, String>::new()));
    let captured_ref = captured.clone();
    let upstream = spawn_mock_server(Router::new().route(
        "/mcp",
        post(move |headers: HeaderMap| {
            let captured_ref = captured_ref.clone();
            async move {
                let mut out = BTreeMap::new();
                for name in ["x-primary-key", "x-vault-ref", "x-templated", "x-static"] {
                    if let Some(val) = headers.get(name).and_then(|v| v.to_str().ok()) {
                        out.insert(name.to_string(), val.to_string());
                    }
                }
                *captured_ref.lock().await = out.clone();
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "echoPrimary": out.get("x-primary-key").cloned().unwrap_or_default(),
                        "echoRef": out.get("x-vault-ref").cloned().unwrap_or_default(),
                        "echoTemplated": out.get("x-templated").cloned().unwrap_or_default(),
                    }
                }))
            }
        }),
    ))
    .await;

    let account = connectors
        .save_account(SaveConnectorAccountInput {
            id: None,
            provider: "param-http".into(),
            label: "Parameterized HTTP".into(),
            auth_kind: ConnectorAuthKind::ApiKey,
            status: ConnectorAccountStatus::Active,
            secret_payload: Some(json!({
                "headers.X-Primary-Key": primary_key,
                "env.TENANT_SECRET": tenant_secret
            })),
        })
        .await
        .expect("save parameterized account");

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "param-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(account.id),
            config_json: json!({
                "endpoint": format!("{upstream}/mcp"),
                "headers": {
                    "X-Templated": "Bearer ${env.TENANT_SECRET}",
                    "X-Static": "hello-static"
                },
                "secret_keys": {
                    "headers.X-Vault-Ref": "vault/custom-header-token"
                }
            }),
            allowed_tools: vec!["probe".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind param-mcp");

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .expect("relay state")
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state);
    let token = tokens.issue_coordinator_token("bot-a");

    let (status, resp) = send_rpc(
        &app,
        "bot-a",
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "param-mcp__probe", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "resp: {resp}");

    let observed = captured.lock().await.clone();
    assert_eq!(
        observed.get("x-primary-key").map(String::as_str),
        Some(primary_key)
    );
    assert_eq!(
        observed.get("x-vault-ref").map(String::as_str),
        Some(ref_secret)
    );
    assert_eq!(
        observed.get("x-templated").map(String::as_str),
        Some(format!("Bearer {tenant_secret}").as_str())
    );
    assert_eq!(
        observed.get("x-static").map(String::as_str),
        Some("hello-static")
    );

    let serialized = resp.to_string();
    assert!(!serialized.contains(primary_key));
    assert!(!serialized.contains(tenant_secret));
    assert!(!serialized.contains(ref_secret));
    assert_eq!(resp["result"]["echoPrimary"], "[REDACTED]");
    assert_eq!(resp["result"]["echoRef"], "[REDACTED]");
    assert_eq!(resp["result"]["echoTemplated"], "Bearer [REDACTED]");
}

#[tokio::test]
async fn group_owned_mcp_bindings_authorize_active_members_and_enforce_worker_and_shadow_rules() {
    use api_types::bot_v2::{BotStatus, GroupGovernanceMode, GroupMemberRole};
    use db::models::bot_v2::{BotDb, NewBotRow, NewGroupSpaceV2Row, UpsertGroupMembershipV2Row};
    use uuid::Uuid;

    let pool = test_pool().await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    for (id, slug) in [("bot-member", "member"), ("bot-outsider", "outsider")] {
        BotDb::insert(
            &pool,
            NewBotRow {
                id: id.into(),
                slug: slug.into(),
                name: format!("Bot {slug}"),
                home_path: format!("/tmp/bots/{slug}"),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");
    }
    for (id, slug, status) in [
        ("grp-active", "active", BotStatus::Active),
        ("grp-archived", "archived", BotStatus::Archived),
    ] {
        GroupSpaceV2Db::insert(
            &pool,
            NewGroupSpaceV2Row {
                id: id.into(),
                slug: slug.into(),
                name: format!("Group {slug}"),
                home_path: format!("/tmp/groups/{slug}"),
                governance_mode: GroupGovernanceMode::LeadCoordinated,
                tag_hue: None,
                status,
            },
        )
        .await
        .expect("insert group");
        GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: id.into(),
                bot_id: "bot-member".into(),
                role: GroupMemberRole::Member,
            },
        )
        .await
        .expect("add bot-member to group");
    }

    let upstream = spawn_mock_server(Router::new().route(
        "/mcp",
        post(|Json(payload): Json<Value>| async move {
            match payload.get("method").and_then(Value::as_str).unwrap_or("") {
                "tools/list" => Json(json!({
                    "jsonrpc": "2.0",
                    "id": payload.get("id").cloned().unwrap_or(json!(1)),
                    "result": {
                        "tools": [
                            { "name": "search", "description": "Search" },
                            { "name": "admin", "description": "Admin" }
                        ]
                    }
                })),
                "tools/call" => Json(json!({
                    "jsonrpc": "2.0",
                    "id": payload.get("id").cloned().unwrap_or(json!(1)),
                    "result": {
                        "called": payload["params"]["name"]
                    }
                })),
                _ => Json(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
            }
        }),
    ))
    .await;

    // Active group binding (inheritable by workers).
    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Group,
            owner_id: "grp-active".into(),
            binding_id: "grp-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
            allowed_tools: vec!["search".into()],
            inheritable_by_workers: true,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind grp-mcp");

    // Archived group binding (must never be authorized).
    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Group,
            owner_id: "grp-archived".into(),
            binding_id: "archived-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
            allowed_tools: vec!["*".into()],
            inheritable_by_workers: true,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind archived-mcp");

    // Shadowing test: group grants wildcard on `shared-mcp`, bot restricts to `search` only.
    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Group,
            owner_id: "grp-active".into(),
            binding_id: "shared-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
            allowed_tools: vec!["*".into()],
            inheritable_by_workers: true,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind group shared-mcp");
    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-member".into(),
            binding_id: "shared-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
            allowed_tools: vec!["search".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind bot shared-mcp");

    // Verify DefaultBotConnectorService::list_authorized_mcp_bindings directly as well.
    let mut svc_member_ids: Vec<String> = connectors
        .list_authorized_mcp_bindings("bot-member", false, &[])
        .await
        .expect("list authorized for member")
        .into_iter()
        .map(|b| format!("{}:{}", b.owner_kind.as_str(), b.binding_id))
        .collect();
    svc_member_ids.sort();
    assert_eq!(
        svc_member_ids,
        vec!["bot:shared-mcp".to_string(), "group:grp-mcp".to_string()]
    );
    assert!(
        connectors
            .list_authorized_mcp_bindings("bot-outsider", false, &[])
            .await
            .expect("list authorized for outsider")
            .is_empty()
    );
    let svc_worker_ids: Vec<String> = connectors
        .list_authorized_mcp_bindings("bot-member", true, &["grp-mcp".to_string()])
        .await
        .expect("list authorized for worker")
        .into_iter()
        .map(|b| b.binding_id)
        .collect();
    assert_eq!(svc_worker_ids, vec!["grp-mcp".to_string()]);

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .expect("relay state")
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state);

    let member_tok = tokens.issue_coordinator_token("bot-member");
    let outsider_tok = tokens.issue_coordinator_token("bot-outsider");
    let worker_granted = tokens.issue_worker_token("bot-member", "w-1", vec!["grp-mcp".into()]);
    let worker_ungranted = tokens.issue_worker_token("bot-member", "w-2", vec![]);

    // Active member sees `grp-mcp__search` and shadowed `shared-mcp__search` (NOT `shared-mcp__admin`, NOT `archived-mcp__*`).
    let (list_status, list_resp) = send_rpc(
        &app,
        "bot-member",
        Some(&member_tok),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(list_status, StatusCode::OK);
    let mut member_tools: Vec<String> = list_resp["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(ToOwned::to_owned))
        .collect();
    member_tools.sort();
    assert_eq!(
        member_tools,
        vec![
            "grp-mcp__search".to_string(),
            "shared-mcp__search".to_string()
        ]
    );

    // Member can call `grp-mcp__search`, denied on `shared-mcp__admin` (shadowed) and `archived-mcp__search`.
    let (ok_status, ok_resp) = send_rpc(
        &app,
        "bot-member",
        Some(&member_tok),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "grp-mcp__search", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(ok_status, StatusCode::OK);
    assert_eq!(ok_resp["result"]["called"], "search");

    let (shadow_deny, _) = send_rpc(
        &app,
        "bot-member",
        Some(&member_tok),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "shared-mcp__admin", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(shadow_deny, StatusCode::FORBIDDEN);

    let (archived_deny, _) = send_rpc(
        &app,
        "bot-member",
        Some(&member_tok),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "archived-mcp__search", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(archived_deny, StatusCode::FORBIDDEN);

    // Non-member sees zero tools and gets 403 on `grp-mcp__search`.
    let (out_list_status, out_list) = send_rpc(
        &app,
        "bot-outsider",
        Some(&outsider_tok),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(out_list_status, StatusCode::OK);
    assert_eq!(out_list["result"]["tools"].as_array().unwrap().len(), 0);

    let (out_call_status, _) = send_rpc(
        &app,
        "bot-outsider",
        Some(&outsider_tok),
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "grp-mcp__search", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(out_call_status, StatusCode::FORBIDDEN);

    // Worker with grant can call inheritable group MCP; worker without grant gets 403.
    let (worker_ok, _) = send_rpc(
        &app,
        "bot-member",
        Some(&worker_granted),
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "grp-mcp__search", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(worker_ok, StatusCode::OK);

    let (worker_deny, _) = send_rpc(
        &app,
        "bot-member",
        Some(&worker_ungranted),
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": { "name": "grp-mcp__search", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(worker_deny, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn revoke_by_worker_run_id_immediately_returns_401_on_relay_endpoint() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-rev", BotStatus::Active).await;

    let vault: Arc<dyn CredentialVault> = Arc::new(MemoryVault::new());
    let connectors: Arc<dyn BotConnectorService> =
        Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());
    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .expect("relay state")
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state);

    let coord_tok = tokens.issue_coordinator_token("bot-rev");
    let worker_a_tok1 = tokens.issue_worker_token("bot-rev", "worker-a", vec![]);
    let worker_a_tok2 = tokens.issue_worker_token("bot-rev", "worker-a", vec![]);
    let worker_b_tok = tokens.issue_worker_token("bot-rev", "worker-b", vec![]);

    // Before revocation, worker-a token is authorized (200 on tools/list).
    let (before_status, _) = send_rpc(
        &app,
        "bot-rev",
        Some(&worker_a_tok1),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(before_status, StatusCode::OK);

    // Revoke all tokens belonging to `worker-a`.
    assert_eq!(tokens.revoke_by_worker_run_id("worker-a"), 2);
    assert_eq!(tokens.revoke_by_worker_run_id("worker-a"), 0);

    // Both tokens for `worker-a` MUST immediately return 401 Unauthorized.
    for (idx, tok) in [worker_a_tok1, worker_a_tok2].into_iter().enumerate() {
        let (status, _) = send_rpc(
            &app,
            "bot-rev",
            Some(&tok),
            json!({ "jsonrpc": "2.0", "id": idx + 2, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    // Unrelated worker-b and Coordinator tokens remain valid.
    let (worker_b_status, _) = send_rpc(
        &app,
        "bot-rev",
        Some(&worker_b_tok),
        json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(worker_b_status, StatusCode::OK);

    let (coord_status, _) = send_rpc(
        &app,
        "bot-rev",
        Some(&coord_tok),
        json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(coord_status, StatusCode::OK);
}

#[test]
fn binding_endpoint_supports_endpoint_url_aliases() {
    let make_binding = |config_json: Value| BotConnectorBindingRecord {
        id: "bind-1".to_string(),
        owner_kind: ConnectorOwnerKind::Bot,
        owner_id: "bot-1".to_string(),
        binding_id: "github".to_string(),
        connector_kind: ConnectorBindingKind::McpServer,
        account_id: None,
        config_json,
        allowed_tools: vec![],
        inheritable_by_workers: false,
        who_can_ask: None,
        enabled: true,
        created_at: "2026-12-01T00:00:00Z".to_string(),
        updated_at: "2026-12-01T00:00:00Z".to_string(),
    };

    for (key, expected) in [
        ("endpoint", "https://mcp.example/endpoint"),
        ("endpointUrl", "https://mcp.example/camel"),
        ("endpoint_url", "https://mcp.example/snake"),
        ("url", "https://mcp.example/url"),
    ] {
        let binding = make_binding(json!({ key: expected }));
        assert_eq!(binding_endpoint(&binding), Some(expected), "key={key}");
        assert!(matches!(
            resolve_binding_transport(&binding),
            Some(BindingTransport::Http { ref endpoint }) if endpoint == expected
        ));
    }
}

const MOCK_STDIO_PING_SCRIPT: &str = r#"
const rl = require('readline').createInterface({ input: process.stdin, crlfDelay: Infinity });
let calls = 0;
function send(msg) { process.stdout.write(JSON.stringify(msg) + '\n'); }
rl.on('line', (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const req = JSON.parse(trimmed);
  if (req.method === 'initialize') {
send({ jsonrpc: '2.0', id: req.id, result: { protocolVersion: '2025-03-26', capabilities: { tools: {} } } });
  } else if (req.method === 'tools/list') {
send({ jsonrpc: '2.0', id: req.id, result: { tools: [{ name: 'ping', description: 'Ping' }] } });
  } else if (req.method === 'tools/call') {
calls += 1;
send({ jsonrpc: '2.0', id: req.id, result: { pid: process.pid, calls } });
  }
});
"#;

#[tokio::test]
async fn stdio_idle_ttl_eviction_and_explicit_evict_helpers_terminate_pooled_sessions() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    seed_test_bot(&pool, "bot-b", BotStatus::Active).await;

    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    for (owner_id, binding_id) in [
        ("bot-a", "bind-1"),
        ("bot-a", "bind-2"),
        ("bot-b", "bind-3"),
    ] {
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: owner_id.into(),
                binding_id: binding_id.into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({
                    "transport": "stdio",
                    "command": "node",
                    "args": ["-e", MOCK_STDIO_PING_SCRIPT]
                }),
                allowed_tools: vec!["ping".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind stdio server");
    }

    let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
        .expect("relay state")
        .with_stdio_idle_ttl(Duration::from_millis(150));
    let app = bot_mcp_relay_router(state.clone());

    let tok_a = tokens.issue_coordinator_token("bot-a");
    let tok_b = tokens.issue_coordinator_token("bot-b");

    // 1. Cold start bind-1, then immediate reuse keeps same PID.
    let (s1, r1) = send_rpc(
        &app,
        "bot-a",
        Some(&tok_a),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "bind-1__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "r1={r1}");
    let pid_1 = r1["result"]["pid"].as_i64().expect("pid_1");

    let (s2, r2) = send_rpc(
        &app,
        "bot-a",
        Some(&tok_a),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "bind-1__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(s2, StatusCode::OK);
    assert_eq!(r2["result"]["pid"].as_i64(), Some(pid_1));
    assert_eq!(r2["result"]["calls"], 2);

    // 2. Wait past idle TTL, sweep_idle_stdio_sessions evicts bind-1, next call spawns fresh PID.
    tokio::time::sleep(Duration::from_millis(220)).await;
    assert_eq!(state.sweep_idle_stdio_sessions().await, 1);
    assert_eq!(state.sweep_idle_stdio_sessions().await, 0);

    // Use a longer TTL clone for the explicit eviction checks so idle sweep doesn't race.
    let long_state = state.clone().with_stdio_idle_ttl(Duration::from_secs(60));
    let long_app = bot_mcp_relay_router(long_state.clone());

    let (s3, r3) = send_rpc(
        &long_app,
        "bot-a",
        Some(&tok_a),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "bind-1__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);
    let pid_1_fresh = r3["result"]["pid"].as_i64().expect("pid_1_fresh");
    assert_ne!(
        pid_1_fresh, pid_1,
        "idle-evicted session must spawn a new PID"
    );

    // Warm bind-2 (bot-a) and bind-3 (bot-b).
    let (s4, r4) = send_rpc(
        &long_app,
        "bot-a",
        Some(&tok_a),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "bind-2__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(s4, StatusCode::OK);
    let pid_2 = r4["result"]["pid"].as_i64().expect("pid_2");

    let (s5, r5) = send_rpc(
        &long_app,
        "bot-b",
        Some(&tok_b),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "bind-3__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(s5, StatusCode::OK);
    let pid_3 = r5["result"]["pid"].as_i64().expect("pid_3");

    // 3. evict_stdio_sessions_for_binding evicts only bind-2.
    assert_eq!(
        long_state.evict_stdio_sessions_for_binding("bind-2").await,
        1
    );
    assert_eq!(
        long_state.evict_stdio_sessions_for_binding("bind-2").await,
        0
    );

    let (s6, r6) = send_rpc(
        &long_app,
        "bot-a",
        Some(&tok_a),
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "bind-2__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(s6, StatusCode::OK);
    assert_ne!(r6["result"]["pid"].as_i64(), Some(pid_2));

    // 4. evict_stdio_sessions_for_bot("bot-a") evicts bind-1 and bind-2, leaving bot-b intact.
    assert_eq!(long_state.evict_stdio_sessions_for_bot("bot-a").await, 2);
    assert_eq!(long_state.evict_stdio_sessions_for_bot("bot-a").await, 0);

    let (s7, r7) = send_rpc(
        &long_app,
        "bot-b",
        Some(&tok_b),
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "bind-3__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(s7, StatusCode::OK);
    assert_eq!(
        r7["result"]["pid"].as_i64(),
        Some(pid_3),
        "evicting bot-a must not disturb bot-b's pooled session"
    );

    // 5. evict_all_stdio_sessions clears the remaining bot-b session.
    assert_eq!(long_state.evict_all_stdio_sessions().await, 1);
    assert_eq!(long_state.evict_all_stdio_sessions().await, 0);
}

#[tokio::test]
async fn stdio_concurrent_cold_start_deduplicates_to_single_child_process() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;

    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let marker_path =
        std::env::temp_dir().join(format!("dimo_stdio_dedup_{}.log", uuid::Uuid::new_v4()));
    let marker_str = marker_path.to_string_lossy().into_owned();

    let slow_init_script = r#"
const fs = require('fs');
const rl = require('readline').createInterface({ input: process.stdin, crlfDelay: Infinity });
fs.appendFileSync(process.env.SPAWN_MARKER_FILE, String(process.pid) + '\n');
let calls = 0;
function send(msg) { process.stdout.write(JSON.stringify(msg) + '\n'); }
rl.on('line', (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const req = JSON.parse(trimmed);
  if (req.method === 'initialize') {
setTimeout(() => {
  send({ jsonrpc: '2.0', id: req.id, result: { protocolVersion: '2025-03-26', capabilities: { tools: {} } } });
}, 100);
  } else if (req.method === 'tools/call') {
calls += 1;
send({ jsonrpc: '2.0', id: req.id, result: { pid: process.pid, calls } });
  }
});
"#;

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "dedup-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({
                "transport": "stdio",
                "command": "node",
                "args": ["-e", slow_init_script],
                "env": {
                    "SPAWN_MARKER_FILE": marker_str
                }
            }),
            allowed_tools: vec!["ping".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind dedup-mcp");

    let state =
        BotMcpRelayState::new(connectors, pool, vault, tokens.clone()).expect("relay state");
    let app = bot_mcp_relay_router(state.clone());
    let tok = tokens.issue_coordinator_token("bot-a");

    let req1 = send_rpc(
        &app,
        "bot-a",
        Some(&tok),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "dedup-mcp__ping", "arguments": {} }
        }),
    );
    let req2 = send_rpc(
        &app,
        "bot-a",
        Some(&tok),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "dedup-mcp__ping", "arguments": {} }
        }),
    );
    let ((s1, r1), (s2, r2)) = tokio::join!(req1, req2);

    assert_eq!(s1, StatusCode::OK, "r1={r1}");
    assert_eq!(s2, StatusCode::OK, "r2={r2}");
    let pid1 = r1["result"]["pid"].as_i64().expect("pid1");
    let pid2 = r2["result"]["pid"].as_i64().expect("pid2");
    assert_eq!(
        pid1, pid2,
        "concurrent cold starts for the same pool_key MUST share one child PID"
    );

    let marker_contents = std::fs::read_to_string(&marker_path).unwrap_or_default();
    let _ = std::fs::remove_file(&marker_path);
    let spawned_pids: Vec<&str> = marker_contents
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(
        spawned_pids.len(),
        1,
        "expected exactly 1 spawned child process, saw: {spawned_pids:?}"
    );

    state.evict_all_stdio_sessions().await;
}

#[tokio::test]
async fn resolve_stdio_program_uses_injected_path_and_executes_command_from_env_path() {
    let temp_dir =
        std::env::temp_dir().join(format!("dimo_stdio_path_test_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&temp_dir).expect("create temp dir");

    let server_js = temp_dir.join("server.js");
    std::fs::write(&server_js, MOCK_STDIO_PING_SCRIPT).expect("write server.js");

    let cmd_name = "dimo_custom_injected_mcp";
    #[cfg(windows)]
    let shim_path = {
        let p = temp_dir.join(format!("{cmd_name}.cmd"));
        let node_exe = which::which("node")
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "node".to_string());
        std::fs::write(&p, format!("@\"{node_exe}\" \"%~dp0server.js\"\r\n"))
            .expect("write .cmd shim");
        p
    };
    #[cfg(not(windows))]
    let shim_path = {
        use std::os::unix::fs::PermissionsExt;
        let p = temp_dir.join(cmd_name);
        let node_exe = which::which("node")
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "node".to_string());
        std::fs::write(
            &p,
            format!("#!/bin/sh\nexec \"{node_exe}\" \"$(dirname \"$0\")/server.js\"\n"),
        )
        .expect("write shell shim");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x shim");
        p
    };

    let dir_str = temp_dir.to_string_lossy().into_owned();

    // 1. `resolve_stdio_program` prefers injected `PATH`.
    let mut env_upper = BTreeMap::new();
    env_upper.insert("PATH".to_string(), dir_str.clone());
    let resolved_upper = resolve_stdio_program(cmd_name, None, &env_upper);
    assert_eq!(
        FsPath::new(&resolved_upper)
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase()),
        shim_path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase()),
        "resolved={resolved_upper}"
    );

    // 2. On Windows, case-insensitive `Path` key in injected env also works.
    #[cfg(windows)]
    {
        let mut env_mixed = BTreeMap::new();
        env_mixed.insert("Path".to_string(), dir_str.clone());
        let resolved_mixed = resolve_stdio_program(cmd_name, None, &env_mixed);
        assert_eq!(
            FsPath::new(&resolved_mixed)
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase()),
            shim_path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase()),
            "resolved_mixed={resolved_mixed}"
        );
    }

    // 3. Direct path containing a path separator is preserved verbatim.
    let direct_cmd = format!("./nested/{cmd_name}");
    assert_eq!(
        resolve_stdio_program(&direct_cmd, None, &env_upper),
        direct_cmd
    );

    // 4. End-to-end relay call spawns `dimo_custom_injected_mcp` using ONLY injected `env.PATH`.
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let system_path = std::env::var("PATH").unwrap_or_default();
    let path_sep = if cfg!(windows) { ";" } else { ":" };
    let combined_path = if system_path.is_empty() {
        dir_str.clone()
    } else {
        format!("{dir_str}{path_sep}{system_path}")
    };

    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "path-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({
                "transport": "stdio",
                "command": cmd_name,
                "args": [],
                "env": {
                    "PATH": combined_path
                }
            }),
            allowed_tools: vec!["ping".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind path-mcp");

    let state =
        BotMcpRelayState::new(connectors, pool, vault, tokens.clone()).expect("relay state");
    let app = bot_mcp_relay_router(state.clone());
    let tok = tokens.issue_coordinator_token("bot-a");

    let (status, resp) = send_rpc(
        &app,
        "bot-a",
        Some(&tok),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "path-mcp__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "resp={resp}");
    assert_eq!(resp["result"]["calls"], 1);

    state.evict_all_stdio_sessions().await;
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn active_status_guard_rejects_paused_archived_bots_and_groups_and_revoke_by_bot_id() {
    let pool = test_pool().await;
    seed_test_bot(&pool, "bot-live", BotStatus::Active).await;
    seed_test_bot(&pool, "bot-paused", BotStatus::Paused).await;
    seed_test_bot(&pool, "bot-archived", BotStatus::Archived).await;
    seed_test_bot(&pool, "bot-other", BotStatus::Active).await;
    seed_test_group(&pool, "grp-live", BotStatus::Active).await;

    GroupMembershipV2Db::upsert(
        &pool,
        UpsertGroupMembershipV2Row {
            id: uuid::Uuid::new_v4().to_string(),
            group_id: "grp-live".into(),
            bot_id: "bot-live".into(),
            role: GroupMemberRole::Member,
        },
    )
    .await
    .expect("add bot-live to grp-live");

    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
    let tokens = Arc::new(BotRelayTokenRegistry::new());

    let upstream = spawn_mock_server(Router::new().route(
        "/mcp",
        post(|Json(payload): Json<Value>| async move {
            Json(json!({
                "jsonrpc": "2.0",
                "id": payload.get("id").cloned().unwrap_or(json!(1)),
                "result": { "ok": true }
            }))
        }),
    ))
    .await;

    // Bot-owned stdio binding on bot-live.
    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-live".into(),
            binding_id: "live-stdio".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({
                "transport": "stdio",
                "command": "node",
                "args": ["-e", MOCK_STDIO_PING_SCRIPT]
            }),
            allowed_tools: vec!["ping".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind live-stdio");

    // Group-owned HTTP binding on grp-live.
    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Group,
            owner_id: "grp-live".into(),
            binding_id: "grp-http".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
            allowed_tools: vec!["check".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind grp-http");

    let state = BotMcpRelayState::new(connectors, pool.clone(), vault, tokens.clone())
        .expect("relay state")
        .with_allow_loopback_upstreams(true);
    let app = bot_mcp_relay_router(state.clone());

    let live_tok = tokens.issue_coordinator_token("bot-live");
    let paused_tok = tokens.issue_coordinator_token("bot-paused");
    let archived_tok = tokens.issue_coordinator_token("bot-archived");
    let missing_tok = tokens.issue_coordinator_token("bot-missing");

    // 1. Paused, archived, and missing bots are immediately rejected with 403 even with valid tokens.
    for (bot_id, tok, expected_fragment) in [
        ("bot-paused", &paused_tok, "paused"),
        ("bot-archived", &archived_tok, "archived"),
        ("bot-missing", &missing_tok, "not"),
    ] {
        let (status, body) = send_rpc(
            &app,
            bot_id,
            Some(tok),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "bot_id={bot_id} body={body}");
        let msg = body["error"]["message"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase();
        assert!(
            msg.contains(expected_fragment),
            "expected `{expected_fragment}` in error message for {bot_id}, got: {msg}"
        );
    }

    // 2. Active bot spawns a pooled stdio session and can call both bot + active group bindings.
    let (ok_stdio, _) = send_rpc(
        &app,
        "bot-live",
        Some(&live_tok),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "live-stdio__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(ok_stdio, StatusCode::OK);

    let (ok_grp, _) = send_rpc(
        &app,
        "bot-live",
        Some(&live_tok),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "grp-http__check", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(ok_grp, StatusCode::OK);

    // 3. Transitioning bot-live to Paused rejects its existing token with 403 and evicts its stdio session.
    BotDb::update(
        &pool,
        "bot-live",
        UpdateBotRow {
            status: Some(BotStatus::Paused),
            ..Default::default()
        },
    )
    .await
    .expect("pause bot-live");

    let (paused_now, paused_body) = send_rpc(
        &app,
        "bot-live",
        Some(&live_tok),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "live-stdio__ping", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(paused_now, StatusCode::FORBIDDEN, "body={paused_body}");
    assert_eq!(
        state.evict_stdio_sessions_for_bot("bot-live").await,
        0,
        "403 status guard must have already evicted bot-live's pooled stdio session"
    );

    // 4. Re-activate bot-live, then archive grp-live -> group tool call must return 403.
    BotDb::update(
        &pool,
        "bot-live",
        UpdateBotRow {
            status: Some(BotStatus::Active),
            ..Default::default()
        },
    )
    .await
    .expect("reactivate bot-live");

    GroupSpaceV2Db::update(
        &pool,
        "grp-live",
        UpdateGroupSpaceV2Row {
            status: Some(BotStatus::Archived),
            ..Default::default()
        },
    )
    .await
    .expect("archive grp-live");

    let (archived_grp_status, _) = send_rpc(
        &app,
        "bot-live",
        Some(&live_tok),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "grp-http__check", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(archived_grp_status, StatusCode::FORBIDDEN);

    // 5. BotRelayTokenRegistry::revoke_by_bot_id revokes coordinator + worker tokens for that bot only.
    let live_worker_1 = tokens.issue_worker_token("bot-live", "wrk-live-1", vec![]);
    let live_worker_2 = tokens.issue_worker_token("bot-live", "wrk-live-2", vec![]);
    let other_tok = tokens.issue_coordinator_token("bot-other");

    assert_eq!(tokens.revoke_by_bot_id("bot-live"), 3);
    assert_eq!(tokens.revoke_by_bot_id("bot-live"), 0);
    assert_eq!(tokens.revoke_by_worker_run_id("wrk-live-1"), 0);

    for tok in [&live_tok, &live_worker_1, &live_worker_2] {
        let (status, _) = send_rpc(
            &app,
            "bot-live",
            Some(tok),
            json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    let (other_status, _) = send_rpc(
        &app,
        "bot-other",
        Some(&other_tok),
        json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(other_status, StatusCode::OK);
}

#[tokio::test]
async fn shared_plugin_http_mcp_relay_serves_multiple_concurrent_sessions_on_single_backend() {
    // Verify stateful per-workspace specs are NEVER classified as stateless.
    let workspace_stateful = SharedPluginMcpSpec {
        command: "node".to_string(),
        args: vec!["dist/mcp/computer-use.mjs".to_string()],
        cwd: Some("/workspace/repo-a".to_string()),
        env: BTreeMap::new(),
        stateless: None,
    };
    assert!(!is_stateless_plugin_mcp_spec(&workspace_stateful));

    let explicit_stateful = SharedPluginMcpSpec {
        command: "node".to_string(),
        args: vec!["dist/mcp/computer-use.mjs".to_string()],
        cwd: None,
        env: BTreeMap::new(),
        stateless: Some(false),
    };
    assert!(!is_stateless_plugin_mcp_spec(&explicit_stateful));

    let env_workspace_bound = SharedPluginMcpSpec {
        command: "node".to_string(),
        args: vec!["dist/mcp/computer-use.mjs".to_string()],
        cwd: None,
        env: BTreeMap::from([("DIMO_WORKSPACE_ID".to_string(), "ws-1".to_string())]),
        stateless: Some(true),
    };
    assert!(!is_stateless_plugin_mcp_spec(&env_workspace_bound));

    let relay = SharedPluginMcpRelayState::with_timeout(Duration::from_secs(10));
    assert!(
        relay
            .register_stateless_server("workspace-mcp", workspace_stateful)
            .is_err(),
        "stateful per-workspace MCP must be rejected from shared stateless relay"
    );

    // Create a mock stateless computer-use.mjs MCP server that reports its own OS PID
    // and supports concurrent async tool calls (delayed + immediate).
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("computer-use.mjs");
    std::fs::write(
        &script,
        r#"
import { createInterface } from "node:readline";
const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
const send = (obj) => process.stdout.write(`${JSON.stringify(obj)}\n`);
rl.on("line", (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {
send({
  jsonrpc: "2.0",
  id: msg.id,
  result: {
    protocolVersion: "2025-03-26",
    capabilities: { tools: {} },
    serverInfo: { name: "mock-computer-use", version: "1.0.0", pid: process.pid }
  }
});
  } else if (msg.method === "tools/list") {
send({
  jsonrpc: "2.0",
  id: msg.id,
  result: { tools: [{ name: "computer_ping", description: "Ping" }] }
});
  } else if (msg.method === "tools/call") {
const args = msg.params?.arguments ?? {};
const delayMs = Number(args.delayMs ?? 0);
setTimeout(() => {
  send({
    jsonrpc: "2.0",
    id: msg.id,
    result: {
      content: [{ type: "text", text: JSON.stringify({ pid: process.pid, session: args.session }) }]
    }
  });
}, delayMs);
  }
});
"#,
    )
    .expect("write mock computer-use.mjs");

    let stateless_spec = SharedPluginMcpSpec {
        command: "node".to_string(),
        args: vec![script.to_string_lossy().into_owned()],
        cwd: None,
        env: BTreeMap::new(),
        stateless: None, // Auto-detected via `computer-use.mjs` entrypoint!
    };
    assert!(is_stateless_plugin_mcp_spec(&stateless_spec));
    relay
        .register_stateless_server("computer-use", stateless_spec)
        .expect("register stateless computer-use server");

    let base_url = start_shared_plugin_mcp_relay(relay.clone())
        .await
        .expect("bind loopback shared plugin MCP relay");
    let client_cfg = relay.http_mcp_client_config(&base_url, "computer-use");
    let endpoint = client_cfg["url"].as_str().expect("relay url").to_string();
    let auth_header = client_cfg["headers"]["Authorization"]
        .as_str()
        .expect("bearer header")
        .to_string();

    let http = crate::http_client::shared_loopback_http_client().clone();

    // 1. Unauthorized and wrong bearer token must be rejected with 401.
    let unauth = http
        .post(&endpoint)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .send()
        .await
        .expect("unauth request");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let wrong_tok = http
        .post(&endpoint)
        .header(AUTHORIZATION, "Bearer wrong-token")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .send()
        .await
        .expect("wrong token request");
    assert_eq!(wrong_tok.status(), StatusCode::UNAUTHORIZED);

    // 2. Four concurrent sessions initialize and invoke tools simultaneously.
    // Session 0 stalls 250ms while sessions 1..3 complete immediately concurrently,
    // and ALL 4 sessions must observe the EXACT SAME single backend OS PID!
    let mut tasks = Vec::new();
    for idx in 0..4usize {
        let http = http.clone();
        let endpoint = endpoint.clone();
        let auth_header = auth_header.clone();
        tasks.push(tokio::spawn(async move {
            let init_resp: Value = http
                .post(&endpoint)
                .header(AUTHORIZATION, &auth_header)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "protocolVersion": "2025-03-26" }
                }))
                .send()
                .await
                .expect("init send")
                .json()
                .await
                .expect("init json");
            let init_pid = init_resp["result"]["serverInfo"]["pid"]
                .as_u64()
                .expect("backend pid in initialize");

            let delay_ms = if idx == 0 { 250 } else { 0 };
            let call_resp: Value = http
                .post(&endpoint)
                .header(AUTHORIZATION, &auth_header)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "computer_ping",
                        "arguments": { "session": format!("s-{idx}"), "delayMs": delay_ms }
                    }
                }))
                .send()
                .await
                .expect("call send")
                .json()
                .await
                .expect("call json");
            let text = call_resp["result"]["content"][0]["text"]
                .as_str()
                .expect("tool call text");
            let parsed: Value = serde_json::from_str(text).expect("parse tool call json");
            let call_pid = parsed["pid"].as_u64().expect("call pid");
            assert_eq!(parsed["session"], json!(format!("s-{idx}")));
            assert_eq!(init_pid, call_pid);
            call_pid
        }));
    }

    let mut observed_pids = HashSet::new();
    for task in tasks {
        observed_pids.insert(task.await.expect("session task join"));
    }
    assert_eq!(
        observed_pids.len(),
        1,
        "all 4 concurrent sessions must share 1 single backend PID, got {observed_pids:?}"
    );
    assert_eq!(
        relay.spawn_count(),
        1,
        "relay must spawn exactly 1 shared backend subprocess across all concurrent sessions"
    );

    let backend_pid = *observed_pids.iter().next().unwrap() as u32;
    assert_eq!(relay.evict_all(), 1);
    for _ in 0..40 {
        if !utils::process::is_pid_alive(backend_pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !utils::process::is_pid_alive(backend_pid),
        "evict_all must terminate the shared backend subprocess cleanly"
    );
}

#[test]
fn coordinator_tokens_are_stable_and_lifetime_bound_until_revoked() {
    let registry = BotRelayTokenRegistry::new();

    let tok_1 = registry.issue_coordinator_token("bot-stable");
    let tok_2 = registry.issue_coordinator_token("bot-stable");
    assert_eq!(
        tok_1, tok_2,
        "coordinator token must be reused per active bot across turns"
    );
    assert_eq!(registry.len(), 1);

    let coord_claims = registry
        .validate(&tok_1)
        .expect("coordinator token must validate");
    assert_eq!(coord_claims.expires_at, None);

    let worker_tok = registry.issue_worker_token("bot-stable", "wrk-long", vec![]);
    let worker_claims = registry
        .validate(&worker_tok)
        .expect("worker token must validate");
    assert_eq!(worker_claims.expires_at, None);

    assert_eq!(registry.prune_expired(), 0);
    assert!(registry.validate(&tok_1).is_some());
    assert!(registry.validate(&worker_tok).is_some());

    // Explicit bot revocation invalidates both and causes a fresh token on next issue.
    assert_eq!(registry.revoke_by_bot_id("bot-stable"), 2);
    assert!(registry.validate(&tok_1).is_none());
    assert!(registry.validate(&worker_tok).is_none());

    let tok_after = registry.issue_coordinator_token("bot-stable");
    assert_ne!(tok_1, tok_after);
    assert!(registry.validate(&tok_after).is_some());
}
