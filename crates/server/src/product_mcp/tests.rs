use delegation::{
    ChildStatusLookup, ChildStatusRecord, ConnectionSpawner, DelegationBroker,
    DelegationCompletedEvent, DelegationConfig, DelegationError, DelegationEventEmitter,
    DelegationLink, DelegationMetaWriter, DelegationStartedEvent, DepthLookup, SpawnerError,
};

use super::*;

struct NullLookup;
#[async_trait::async_trait]
impl ProductMcpSessionLookup for NullLookup {
    async fn resolve(&self, _conversation_id: Uuid) -> Option<(String, PathBuf)> {
        None
    }
    async fn is_space_session(&self, _conversation_id: Uuid) -> bool {
        false
    }
}

struct NullSpawner;
#[async_trait::async_trait]
impl ConnectionSpawner for NullSpawner {
    async fn spawn(
        &self,
        _: &str,
        _: agents::AgentId,
        _: Option<String>,
        _: Uuid,
    ) -> Result<String, SpawnerError> {
        Err(SpawnerError::Spawn("noop".into()))
    }
    async fn create_child_conversation(
        &self,
        id: Uuid,
        _: &str,
        _: &DelegationLink,
    ) -> Result<Uuid, SpawnerError> {
        Ok(id)
    }
    async fn send_prompt_linked(
        &self,
        _: &str,
        id: Uuid,
        _: String,
        _: DelegationLink,
    ) -> Result<Uuid, SpawnerError> {
        Ok(id)
    }
    async fn cancel(&self, _: &str) -> Result<(), SpawnerError> {
        Ok(())
    }
    async fn release_child(&self, _: Uuid) -> Result<(), SpawnerError> {
        Ok(())
    }
    async fn disconnect(&self, _: &str) -> Result<(), SpawnerError> {
        Ok(())
    }
}

struct NullDepth;
#[async_trait::async_trait]
impl DepthLookup for NullDepth {
    async fn parent_session_id(&self, _: Uuid) -> Result<Option<Uuid>, DelegationError> {
        Ok(None)
    }
    async fn active_durable_children(&self, _: Uuid) -> Result<u32, DelegationError> {
        Ok(0)
    }
}

struct NullStatus;
#[async_trait::async_trait]
impl ChildStatusLookup for NullStatus {
    async fn status_by_call_id(&self, _: &str) -> Option<ChildStatusRecord> {
        None
    }
}

struct NullMeta;
#[async_trait::async_trait]
impl DelegationMetaWriter for NullMeta {
    async fn write_meta(&self, _: &str, _: &str, _: Value) {}
}

struct NullEmitter;
#[async_trait::async_trait]
impl DelegationEventEmitter for NullEmitter {
    async fn emit_started(&self, _: DelegationStartedEvent) {}
    async fn emit_completed(&self, _: DelegationCompletedEvent) {}
}

struct NullParent;
#[async_trait::async_trait]
impl delegation::ParentSessionLookup for NullParent {
    async fn contains_session(&self, _: &str, _: Uuid) -> bool {
        false
    }
}

#[tokio::test]
async fn mcp_endpoint_handles_initialize_and_authenticated_tools_list() {
    let tokens = Arc::new(TokenRegistry::new());
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.publish_binding(plugins::OfficialMcpBinding {
        plugin_id: "dimo.delegation".into(),
        binary_id: "dimo-mcp".into(),
        product: "delegation".into(),
        features: plugins::SESSION_FEAT_ALL,
        token: "test-product-token".into(),
    });

    let broker = Arc::new(DelegationBroker::new(
        Arc::new(NullSpawner),
        Arc::new(NullDepth),
        Arc::new(NullStatus),
        Arc::new(NullMeta),
        Arc::new(NullEmitter),
        DelegationConfig::default(),
    ));
    let listener = Arc::new(DelegationListener::new(
        broker,
        tokens.clone(),
        Arc::new(NullParent),
    ));
    let base = start_product_mcp_gateway_with_isolated_browser(
        listener,
        tokens,
        gate,
        Arc::new(NullLookup),
        ProductMcpCommandHost::default(),
        None,
        BotMcpToolsHost::default(),
        Arc::new(BotSessionTokenRegistry::new()),
        BrowserMcpToolsHost::default(),
    )
    .await
    .expect("start gateway");

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. initialize succeeds without auth.
    let init: Value = client
        .post(format!("{base}/mcp"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        init["result"]["serverInfo"]["name"],
        "dimo-orchestration-mcp"
    );

    // 2. tools/list without bearer token returns 401.
    let unauth = client
        .post(format!("{base}/mcp"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 3. tools/list with valid product token returns all 20 orchestration tools without a browser.
    let list: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth("test-product-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/list",
            "params": {}
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tools = list["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 20);
    assert!(tools.iter().any(|t| t["name"] == "delegate_task"));
    assert!(tools.iter().any(|t| t["name"] == "thread_launch"));
    assert!(
        tools
            .iter()
            .any(|t| t["name"] == "orchestrator_capabilities")
    );
    assert!(tools.iter().any(|t| t["name"] == "environment_links"));
}

#[tokio::test]
async fn remote_mcp_jsonrpc_handles_initialize_and_tools_list() {
    let init_resp = remote_mcp_jsonrpc(
        HeaderMap::new(),
        Json(json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "initialize",
            "params": {}
        })),
    )
    .await;
    assert_eq!(init_resp.status(), StatusCode::OK);
    let init_bytes = axum::body::to_bytes(init_resp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let init_json: Value = serde_json::from_slice(&init_bytes).unwrap();
    assert_eq!(init_json["id"], 7);
    assert_eq!(
        init_json["result"]["serverInfo"]["name"],
        "dimo-remote-orchestration"
    );

    let list_resp = remote_mcp_jsonrpc(
        HeaderMap::new(),
        Json(json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/list",
            "params": {}
        })),
    )
    .await;
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_bytes = axum::body::to_bytes(list_resp.into_body(), 1024 * 256)
        .await
        .unwrap();
    let list_json: Value = serde_json::from_slice(&list_bytes).unwrap();
    assert_eq!(list_json["id"], 8);
    assert_eq!(
        list_json["result"]["tools"]
            .as_array()
            .expect("tools array")
            .len(),
        20
    );
}

#[tokio::test]
async fn internal_secrets_resolver_enforces_product_token_and_conversation_scope() {
    let tokens = Arc::new(TokenRegistry::new());
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.publish_binding(plugins::OfficialMcpBinding {
        plugin_id: "dimo.delegation".into(),
        binary_id: "dimo-mcp".into(),
        product: "delegation".into(),
        features: plugins::SESSION_FEAT_ALL,
        token: "secret-gateway-token".into(),
    });

    let broker = Arc::new(DelegationBroker::new(
        Arc::new(NullSpawner),
        Arc::new(NullDepth),
        Arc::new(NullStatus),
        Arc::new(NullMeta),
        Arc::new(NullEmitter),
        DelegationConfig::default(),
    ));
    let vault = broker.secret_vault();
    let conversation_id = Uuid::new_v4();
    let (request_id, _rx) = vault.create_request(
        conversation_id,
        delegation_proto::SecretRequestSpec {
            title: "API key".into(),
            reason: None,
            fields: vec![delegation_proto::SecretFieldSpec {
                id: "api_key".into(),
                label: "API Key".into(),
                description: None,
                required: true,
                placeholder: None,
                delivery: delegation_proto::SecretDeliveryMode::SecretRef,
            }],
        },
    );
    let summary = vault
        .submit_request(
            &request_id,
            std::collections::HashMap::from([(
                "api_key".to_string(),
                "sk-internal-test-value".to_string(),
            )]),
        )
        .expect("submit secret");
    let secret_ref = match &summary.fields[0] {
        delegation::DeliveredSecretField::SecretRef { secret_ref, .. } => secret_ref.clone(),
        other => panic!("expected secret_ref, got {other:?}"),
    };

    let listener = Arc::new(DelegationListener::new(
        broker,
        tokens.clone(),
        Arc::new(NullParent),
    ));
    let base = start_product_mcp_gateway_with_orchestration_and_secrets(
        listener,
        tokens,
        gate,
        Arc::new(NullLookup),
        ProductMcpCommandHost::default(),
        None,
        vault,
    )
    .await
    .expect("start gateway");

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Missing bearer token -> 401.
    let unauth = client
        .get(format!("{base}/internal/secrets/{secret_ref}"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Wrong conversation scope -> 404.
    let wrong_scope = client
        .get(format!("{base}/internal/secrets/{secret_ref}"))
        .bearer_auth("secret-gateway-token")
        .header("X-Dimo-Conversation-Id", Uuid::new_v4().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_scope.status(), reqwest::StatusCode::NOT_FOUND);

    // Valid product token + matching conversation ID -> 200 with Cache-Control: no-store.
    let ok = client
        .get(format!("{base}/internal/secrets/{secret_ref}"))
        .bearer_auth("secret-gateway-token")
        .header("X-Dimo-Conversation-Id", conversation_id.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), reqwest::StatusCode::OK);
    assert!(
        ok.headers()
            .get(reqwest::header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    let body: Value = ok.json().await.unwrap();
    assert_eq!(body["value"], "sk-internal-test-value");
}

#[test]
fn bot_coordinator_and_worker_scopes_enforce_least_privilege() {
    let superagent = superagent_scopes();
    let coord = bot_coordinator_scopes();
    let worker = bot_worker_scopes();

    // Superagent retains global admin scopes.
    assert!(superagent.contains("plugin.write"));
    assert!(superagent.contains("plugin.surface"));
    assert!(superagent.contains("workspace.write"));
    assert!(superagent.contains("delegation.cancel"));

    // Coordinator gets full Bot v2 management + read-only topology/orchestration,
    // NEVER global admin/plugin/workspace mutation scopes.
    for expected in [
        SCOPE_BOT_ITEM_READ,
        SCOPE_BOT_ITEM_WRITE,
        SCOPE_BOT_WORKER_DISPATCH,
        SCOPE_BOT_WORKER_READ,
        SCOPE_BOT_WORKER_CONTROL,
        SCOPE_BOT_TOPOLOGY_READ,
        SCOPE_BOT_CONNECTOR_OFFER,
        SCOPE_BOT_MEMORY_READ,
        SCOPE_BOT_MEMORY_WRITE,
        SCOPE_BOT_AUTOMATION_READ,
        SCOPE_BOT_AUTOMATION_WRITE,
        "workspace.read",
        "project.read",
        "delegation.read",
        "artifact.read",
    ] {
        assert!(coord.contains(expected), "coordinator missing {expected}");
    }
    for forbidden in [
        "plugin.write",
        "plugin.surface",
        "workspace.write",
        "delegation.cancel",
    ] {
        assert!(
            !coord.contains(forbidden),
            "coordinator must not have {forbidden}"
        );
    }

    // Worker gets minimal read-only scopes and NO Coordinator escalation scopes.
    for expected in [
        SCOPE_BOT_MEMORY_READ,
        SCOPE_BOT_TOPOLOGY_READ,
        SCOPE_BOT_WORKER_SELF_INSPECT,
        "artifact.read",
    ] {
        assert!(worker.contains(expected), "worker missing {expected}");
    }
    for forbidden in [
        SCOPE_BOT_ITEM_WRITE,
        SCOPE_BOT_WORKER_DISPATCH,
        SCOPE_BOT_WORKER_CONTROL,
        SCOPE_BOT_CONNECTOR_OFFER,
        SCOPE_BOT_MEMORY_WRITE,
        SCOPE_BOT_AUTOMATION_READ,
        SCOPE_BOT_AUTOMATION_WRITE,
        "plugin.write",
        "workspace.write",
        "delegation.cancel",
    ] {
        assert!(
            !worker.contains(forbidden),
            "worker must not have {forbidden}"
        );
    }

    let coord_perms = bot_coordinator_token_permissions();
    assert!(coord_perms.delegation);
    assert!(!coord_perms.workspace_write);
    assert!(!coord_perms.session_control);

    let worker_perms = bot_worker_token_permissions();
    assert!(!worker_perms.delegation);
    assert!(!worker_perms.workspace_write);
    assert!(!worker_perms.session_control);
    assert!(!worker_perms.collaboration);
    assert!(!worker_perms.space_session);
}

#[tokio::test]
async fn mcp_endpoint_enforces_coordinator_vs_worker_bot_v2_tools() {
    let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
    let tokens = Arc::new(TokenRegistry::new());
    let gate = Arc::new(OfficialMcpRuntime::default());
    let bot_tools = BotMcpToolsHost::default();
    bot_tools.attach(Arc::new(fx.ctx.clone())).await;
    let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

    let coord_conv = Uuid::new_v4();
    let coord_token = "bot-coord-session-token";
    tokens.register_with_permissions(
        coord_token.to_string(),
        TokenEntry {
            parent_connection_id: "conn-coord".into(),
            parent_conversation_id: coord_conv,
            working_root: PathBuf::from(&fx.bot_a.home_path),
        },
        bot_coordinator_token_permissions(),
    );
    bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator(&fx.bot_a.id));

    let broker = Arc::new(DelegationBroker::new(
        Arc::new(NullSpawner),
        Arc::new(NullDepth),
        Arc::new(NullStatus),
        Arc::new(NullMeta),
        Arc::new(NullEmitter),
        DelegationConfig::default(),
    ));
    let listener = Arc::new(DelegationListener::new(
        broker,
        tokens.clone(),
        Arc::new(NullParent),
    ));
    let base = start_product_mcp_gateway_with_isolated_browser(
        listener,
        tokens.clone(),
        gate,
        Arc::new(NullLookup),
        ProductMcpCommandHost::default(),
        None,
        bot_tools,
        bot_sessions.clone(),
        BrowserMcpToolsHost::default(),
    )
    .await
    .expect("start gateway");

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Coordinator tools/list exposes all 18 Bot v2 tools without a browser.
    let coord_list: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(coord_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/list",
            "params": {}
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let coord_tools = coord_list["result"]["tools"].as_array().unwrap();
    assert_eq!(coord_tools.len(), 18);
    assert!(coord_tools.iter().any(|t| t["name"] == "bot_item_create"));
    assert!(coord_tools.iter().any(|t| t["name"] == "worker_dispatch"));
    assert!(coord_tools.iter().any(|t| t["name"] == "connector_offer"));
    assert!(
        coord_tools
            .iter()
            .any(|t| t["name"] == "google_setup_control")
    );
    assert!(
        coord_tools
            .iter()
            .any(|t| t["name"] == "bot_automation_list")
    );
    assert!(
        coord_tools
            .iter()
            .any(|t| t["name"] == "bot_automation_upsert")
    );
    assert!(
        coord_tools
            .iter()
            .any(|t| t["name"] == "bot_automation_delete")
    );

    // 2. Coordinator creates an item and dispatches a worker via /mcp.
    let created: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(coord_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "bot_item_create",
                "arguments": {
                    "title": "Harden Bot MCP permissions",
                    "priority": "high"
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(created["result"]["isError"], false);
    let item_id = created["result"]["structuredContent"]["item"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let dispatched: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(coord_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "worker_dispatch",
                "arguments": {
                    "item_id": item_id,
                    "prompt": "Verify worker scope isolation",
                    "connector_grants": ["github"]
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dispatched["result"]["isError"], false);
    let worker_run_id = dispatched["result"]["structuredContent"]["worker"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 3. Register a Worker token with least-privilege permissions & claims.
    let worker_conv = Uuid::new_v4();
    let worker_token = "bot-worker-session-token";
    tokens.register_with_permissions(
        worker_token.to_string(),
        TokenEntry {
            parent_connection_id: "conn-worker".into(),
            parent_conversation_id: worker_conv,
            working_root: PathBuf::from(&fx.bot_a.home_path),
        },
        bot_worker_token_permissions(),
    );
    bot_sessions.register_token(
        worker_token,
        BotMcpCallerClaims::worker(&fx.bot_a.id, &worker_run_id, vec!["github".into()]),
    );

    // Worker tools/list only exposes read-only worker tools.
    let worker_list: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(worker_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/list",
            "params": {}
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let worker_tool_names: Vec<&str> = worker_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        worker_tool_names,
        vec![
            "worker_inspect",
            "workspace_topology",
            "memory_read",
            "memory_search",
        ]
    );

    // Worker is DENIED coordinator-only tools and Host delegation tools.
    for denied in [
        "bot_item_create",
        "worker_dispatch",
        "connector_offer",
        "memory_write",
        "delegate_task",
    ] {
        let resp: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(worker_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 14,
                "method": "tools/call",
                "params": {
                    "name": denied,
                    "arguments": {}
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(resp["result"]["isError"], true, "worker denied {denied}");
        assert_eq!(
            resp["result"]["structuredContent"]["error_code"], "forbidden",
            "worker forbidden {denied}"
        );
    }

    // Worker CAN self-inspect and read own Bot memory.
    let self_inspect: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(worker_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "worker_inspect",
                "arguments": { "worker_run_id": worker_run_id }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(self_inspect["result"]["isError"], false);
    assert_eq!(
        self_inspect["result"]["structuredContent"]["worker"]["id"],
        worker_run_id
    );

    // Worker CANNOT read another Bot's memory (cross-bot isolation).
    let cross_bot: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(worker_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 16,
            "method": "tools/call",
            "params": {
                "name": "memory_read",
                "arguments": { "bot_id": fx.bot_b.id }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cross_bot["result"]["isError"], true);
    assert_eq!(
        cross_bot["result"]["structuredContent"]["error_code"],
        "forbidden"
    );
}

#[tokio::test]
async fn mcp_endpoint_rejects_spoofed_conversation_header_and_legacy_tools_for_bots() {
    let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
    let tokens = Arc::new(TokenRegistry::new());
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.publish_binding(plugins::OfficialMcpBinding {
        plugin_id: "dimo.delegation".into(),
        binary_id: "dimo-mcp".into(),
        product: "superagent".into(),
        features: plugins::SESSION_FEAT_ALL,
        token: "shared-product-token".into(),
    });
    let bot_tools = BotMcpToolsHost::default();
    bot_tools.attach(Arc::new(fx.ctx.clone())).await;
    let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

    let coord_conv = Uuid::new_v4();
    let coord_token = "bound-coord-token";
    tokens.register_with_permissions(
        coord_token.to_string(),
        TokenEntry {
            parent_connection_id: "conn-coord".into(),
            parent_conversation_id: coord_conv,
            working_root: PathBuf::from(&fx.bot_a.home_path),
        },
        bot_coordinator_token_permissions(),
    );
    bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator(&fx.bot_a.id));
    bot_sessions.register_conversation(coord_conv, BotMcpCallerClaims::coordinator(&fx.bot_a.id));

    let broker = Arc::new(DelegationBroker::new(
        Arc::new(NullSpawner),
        Arc::new(NullDepth),
        Arc::new(NullStatus),
        Arc::new(NullMeta),
        Arc::new(NullEmitter),
        DelegationConfig::default(),
    ));
    let listener = Arc::new(DelegationListener::new(
        broker,
        tokens.clone(),
        Arc::new(NullParent),
    ));
    let base = start_product_mcp_gateway_with_bot_tools(
        listener,
        tokens,
        gate,
        Arc::new(NullLookup),
        ProductMcpCommandHost::default(),
        None,
        bot_tools,
        bot_sessions,
    )
    .await
    .expect("start gateway");

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Shared product token spoofing X-Dimo-Conversation-Id for a Bot Coordinator -> 403.
    let spoof_list = client
        .post(format!("{base}/mcp"))
        .bearer_auth("shared-product-token")
        .header("x-dimo-conversation-id", coord_conv.to_string())
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/list",
            "params": {}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(spoof_list.status(), reqwest::StatusCode::FORBIDDEN);

    let spoof_call = client
        .post(format!("{base}/mcp"))
        .bearer_auth("shared-product-token")
        .header("x-dimo-conversation-id", coord_conv.to_string())
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "tools/call",
            "params": {
                "name": "bot_item_create",
                "arguments": { "title": "Spoofed item" }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(spoof_call.status(), reqwest::StatusCode::FORBIDDEN);

    // 2. Bound coordinator token sending a mismatched X-Dimo-Conversation-Id -> 403.
    let mismatch_call = client
        .post(format!("{base}/mcp"))
        .bearer_auth(coord_token)
        .header("x-dimo-conversation-id", Uuid::new_v4().to_string())
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 22,
            "method": "tools/call",
            "params": {
                "name": "bot_item_list",
                "arguments": {}
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch_call.status(), reqwest::StatusCode::FORBIDDEN);

    // 3. Authenticated Bot Coordinator is DENIED legacy global orchestration tools.
    for legacy_tool in [
        "delegate_task",
        "thread_launch",
        "create_threads",
        "project_create",
        "thread_send",
    ] {
        let resp: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 23,
                "method": "tools/call",
                "params": {
                    "name": legacy_tool,
                    "arguments": {}
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            resp["result"]["isError"], true,
            "coordinator denied {legacy_tool}"
        );
        assert_eq!(
            resp["result"]["structuredContent"]["error_code"], "forbidden",
            "coordinator forbidden {legacy_tool}"
        );
    }

    // 4. Request X-Dimo-Mode-Limit ceiling is enforced into worker_respond _modeLimit.
    let created: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(coord_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 24,
            "method": "tools/call",
            "params": {
                "name": "bot_item_create",
                "arguments": { "title": "Mode limit check" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let item_id = created["result"]["structuredContent"]["item"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let dispatched: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(coord_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 25,
            "method": "tools/call",
            "params": {
                "name": "worker_dispatch",
                "arguments": { "item_id": item_id, "prompt": "Check ceiling" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let worker_id = dispatched["result"]["structuredContent"]["worker"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let worker_conv_id = dispatched["result"]["structuredContent"]["worker"]["conversationId"]
        .as_str()
        .unwrap()
        .to_string();

    let respond: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(coord_token)
        .header(
            "x-dimo-mode-limit",
            OrchestrationModeLimit::approval_required().to_header_value(),
        )
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 26,
            "method": "tools/call",
            "params": {
                "name": "worker_respond",
                "arguments": {
                    "worker_run_id": worker_id,
                    "response": {
                        "approved": true,
                        "_modeLimit": OrchestrationModeLimit::default().to_header_value()
                    }
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(respond["result"]["isError"], false);
    let captured = fx.adapter.recorded_responses(&worker_conv_id);
    let last_payload = captured
        .last()
        .expect("worker_respond should deliver payload to adapter");
    assert_eq!(
        last_payload["_modeLimit"].as_str(),
        Some(
            OrchestrationModeLimit::approval_required()
                .to_header_value()
                .as_str()
        )
    );
}

#[tokio::test]
async fn companion_endpoint_accepts_bound_bot_session_token_and_rejects_spoofing_or_invalid_token()
{
    let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
    let tokens = Arc::new(TokenRegistry::new());
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.publish_binding(plugins::OfficialMcpBinding {
        plugin_id: "dimo.delegation".into(),
        binary_id: "dimo-mcp".into(),
        product: "superagent".into(),
        features: plugins::SESSION_FEAT_ALL,
        token: "shared-product-token".into(),
    });
    let bot_tools = BotMcpToolsHost::default();
    bot_tools.attach(Arc::new(fx.ctx.clone())).await;
    let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

    let coord_conv = Uuid::new_v4();
    let coord_token = "bound-coord-companion-token";
    tokens.register_with_permissions(
        coord_token.to_string(),
        TokenEntry {
            parent_connection_id: "conn-coord".into(),
            parent_conversation_id: coord_conv,
            working_root: PathBuf::from(&fx.bot_a.home_path),
        },
        bot_coordinator_token_permissions(),
    );
    bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator(&fx.bot_a.id));
    bot_sessions.register_conversation(coord_conv, BotMcpCallerClaims::coordinator(&fx.bot_a.id));

    let broker = Arc::new(DelegationBroker::new(
        Arc::new(NullSpawner),
        Arc::new(NullDepth),
        Arc::new(NullStatus),
        Arc::new(NullMeta),
        Arc::new(NullEmitter),
        DelegationConfig::default(),
    ));
    let listener = Arc::new(DelegationListener::new(
        broker,
        tokens.clone(),
        Arc::new(NullParent),
    ));
    let base = start_product_mcp_gateway_with_bot_tools(
        listener,
        tokens,
        gate,
        Arc::new(NullLookup),
        ProductMcpCommandHost::default(),
        None,
        bot_tools,
        bot_sessions,
    )
    .await
    .expect("start gateway");

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let feedback_msg = BrokerMessage::Feedback(delegation_proto::BrokerFeedbackRequest {
        token: coord_token.to_string(),
    });

    // 1. Bound Bot Coordinator session token succeeds on /internal/companion (HTTP 200).
    let ok_resp = client
        .post(format!("{base}/internal/companion"))
        .bearer_auth(coord_token)
        .header("x-dimo-product", "bot-coordinator")
        .header("x-dimo-conversation-id", coord_conv.to_string())
        .json(&feedback_msg)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let parsed: delegation_proto::BrokerResponse = ok_resp.json().await.unwrap();
    assert!(
        !matches!(parsed, delegation_proto::BrokerResponse::Error { ref code, .. } if code == "missing_conversation" || code == "unauthorized"),
        "bound session token must reach broker without missing_conversation/unauthorized: {parsed:?}"
    );

    // 2. Bound Bot Coordinator token with mismatched X-Dimo-Conversation-Id -> 403.
    let mismatch_resp = client
        .post(format!("{base}/internal/companion"))
        .bearer_auth(coord_token)
        .header("x-dimo-product", "bot-coordinator")
        .header("x-dimo-conversation-id", Uuid::new_v4().to_string())
        .json(&feedback_msg)
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch_resp.status(), StatusCode::FORBIDDEN);

    // 3. Shared product token spoofing a Bot session conversation ID -> 403.
    let spoof_resp = client
        .post(format!("{base}/internal/companion"))
        .bearer_auth("shared-product-token")
        .header("x-dimo-product", "bot-coordinator")
        .header("x-dimo-conversation-id", coord_conv.to_string())
        .json(&feedback_msg)
        .send()
        .await
        .unwrap();
    assert_eq!(spoof_resp.status(), StatusCode::FORBIDDEN);

    // 4. Missing or unknown bearer token -> 401.
    let unauth_resp = client
        .post(format!("{base}/internal/companion"))
        .header("x-dimo-product", "bot-coordinator")
        .json(&feedback_msg)
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    let bad_token_resp = client
        .post(format!("{base}/internal/companion"))
        .bearer_auth("not-a-valid-token")
        .header("x-dimo-product", "bot-coordinator")
        .json(&feedback_msg)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_token_resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn browser_mcp_tools_exposed_globally_and_gated_for_workers_and_settings() {
    use async_trait::async_trait;
    use browser_host::{
        BrowserBounds, BrowserHostError, BrowserService, BrowserSettings, NativeTabs,
    };

    struct StubNative;
    #[async_trait]
    impl NativeTabs for StubNative {
        async fn open(
            &self,
            _: &str,
            _: &str,
            _: &BrowserBounds,
            _: &str,
        ) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn navigate(&self, _: &str, _: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn close(&self, _: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn set_bounds(&self, _: &str, _: &BrowserBounds) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn eval(&self, _: &str, _: &str) -> Result<String, BrowserHostError> {
            Ok(r#"{"generation":"1.0.1.abc","title":"Demo","url":"https://example.com/","viewport":{"width":1280,"height":800,"dpr":1.0},"tree":"- button \"OK\" [ref=e1]","refsCount":1,"truncated":false}"#.to_owned())
        }
        async fn current_url(&self, _: &str) -> Result<String, BrowserHostError> {
            Ok("https://example.com/".to_owned())
        }
        async fn go_back(&self, _: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn go_forward(&self, _: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn reload(&self, _: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn set_zoom(&self, _: &str, _: f64) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn open_devtools(&self, _: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn set_device(&self, _: &str, _: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn inject(&self, _: &str, _: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
    }

    let browser = Arc::new(BrowserService::new(Arc::new(StubNative), true));
    let browser_host = BrowserMcpToolsHost::default();
    browser_host.attach(browser.clone()).await;

    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.publish_binding(plugins::OfficialMcpBinding {
        plugin_id: "host.superagent".into(),
        binary_id: "dimo-mcp".into(),
        product: "superagent".into(),
        features: 0,
        token: "workspace-product-token".into(),
    });

    let tokens = Arc::new(TokenRegistry::new());
    let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

    let coord_token = "browser-test-coord-token";
    let coord_conv = Uuid::new_v4();
    tokens.register_product_token(
        coord_token.into(),
        TokenEntry {
            parent_connection_id: "conn-coord".into(),
            parent_conversation_id: coord_conv,
            working_root: PathBuf::from("/tmp/coord"),
        },
        bot_coordinator_token_permissions(),
        "bot-coordinator",
    );
    bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator("bot-1"));

    let worker_denied_token = "browser-test-worker-denied";
    let worker_denied_conv = Uuid::new_v4();
    tokens.register_product_token(
        worker_denied_token.into(),
        TokenEntry {
            parent_connection_id: "conn-w1".into(),
            parent_conversation_id: worker_denied_conv,
            working_root: PathBuf::from("/tmp/w1"),
        },
        bot_worker_token_permissions(),
        "bot-worker",
    );
    bot_sessions.register_token(
        worker_denied_token,
        BotMcpCallerClaims::worker("bot-1", "wrun-1", vec!["github".into()]),
    );

    let worker_allowed_token = "browser-test-worker-allowed";
    let worker_allowed_conv = Uuid::new_v4();
    tokens.register_product_token(
        worker_allowed_token.into(),
        TokenEntry {
            parent_connection_id: "conn-w2".into(),
            parent_conversation_id: worker_allowed_conv,
            working_root: PathBuf::from("/tmp/w2"),
        },
        bot_worker_token_permissions(),
        "bot-worker",
    );
    bot_sessions.register_token(
        worker_allowed_token,
        BotMcpCallerClaims::worker("bot-1", "wrun-2", vec!["browser".into()]),
    );

    let broker = Arc::new(DelegationBroker::new(
        Arc::new(NullSpawner),
        Arc::new(NullDepth),
        Arc::new(NullStatus),
        Arc::new(NullMeta),
        Arc::new(NullEmitter),
        DelegationConfig::default(),
    ));
    let listener = Arc::new(DelegationListener::new(
        broker,
        tokens.clone(),
        Arc::new(NullParent),
    ));
    let base = start_product_mcp_gateway_with_isolated_browser(
        listener,
        tokens,
        gate,
        Arc::new(NullLookup),
        ProductMcpCommandHost::default(),
        None,
        BotMcpToolsHost::default(),
        bot_sessions,
        browser_host,
    )
    .await
    .expect("start gateway");

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Ordinary Workspace session sees and calls browser tools.
    let ws_list: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth("workspace-product-token")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ws_tools = ws_list["result"]["tools"].as_array().expect("tools");
    assert!(ws_tools.iter().any(|t| t["name"] == "browser_open_tab"));
    assert!(ws_tools.iter().any(|t| t["name"] == "browser_snapshot"));

    let ws_open: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth("workspace-product-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "browser_open_tab", "arguments": { "url": "https://example.com/", "waitForLoad": false } }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ws_open["result"]["isError"], false);

    let ws_snap: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth("workspace-product-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "browser_snapshot", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ws_snap["result"]["isError"], false);

    // 2. Bot Coordinator sees and calls browser_list_tabs.
    let coord_list: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(coord_token)
        .json(&json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        coord_list["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .any(|t| t["name"] == "browser_list_tabs")
    );
    let coord_tabs: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(coord_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "browser_list_tabs", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(coord_tabs["result"]["isError"], false);

    // 3. Bot Worker without 'browser' grant cannot see or call browser tools.
    let w_denied_list: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(worker_denied_token)
        .json(&json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !w_denied_list["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .any(|t| delegation_proto::is_browser_tool(t["name"].as_str().unwrap()))
    );
    let w_denied_call: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(worker_denied_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "browser_list_tabs", "arguments": {} }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(w_denied_call["result"]["isError"], true);
    assert_eq!(
        w_denied_call["result"]["structuredContent"]["error_code"],
        "forbidden"
    );

    // 4. Bot Worker with 'browser' grant sees and calls browser_list_tabs.
    let w_allowed_list: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth(worker_allowed_token)
        .json(&json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        w_allowed_list["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .any(|t| t["name"] == "browser_list_tabs")
    );

    // 5. Disabling toolsEnabled immediately hides all browser_* tools.
    let disabled = BrowserSettings {
        tools_enabled: false,
        ..Default::default()
    };
    browser.apply_settings(disabled);
    let after_disable: Value = client
        .post(format!("{base}/mcp"))
        .bearer_auth("workspace-product-token")
        .json(&json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !after_disable["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .any(|t| t["name"]
                .as_str()
                .unwrap_or_default()
                .starts_with("browser_"))
    );
}

#[tokio::test]
async fn v1_call_accepts_product_session_and_bot_tokens_and_blocks_spoofing() {
    let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
    let tokens = Arc::new(TokenRegistry::new());
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.publish_binding(plugins::OfficialMcpBinding {
        plugin_id: "dimo.delegation".into(),
        binary_id: "dimo-mcp".into(),
        product: "superagent".into(),
        features: plugins::SESSION_FEAT_ALL,
        token: "v1-product-token".into(),
    });
    let bot_tools = BotMcpToolsHost::default();
    bot_tools.attach(Arc::new(fx.ctx.clone())).await;
    let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

    // Regular non-Bot session token registered in TokenRegistry.
    let regular_conv = Uuid::new_v4();
    let regular_token = "dimo_cst_regular_session_tok";
    tokens.register_with_permissions(
        regular_token.to_string(),
        TokenEntry {
            parent_connection_id: "conn-regular".into(),
            parent_conversation_id: regular_conv,
            working_root: PathBuf::from(&fx.bot_a.home_path),
        },
        TokenPermissions::default(),
    );

    // Bound Bot Coordinator session token.
    let coord_conv = Uuid::new_v4();
    let coord_token = "dimo_cst_coord_tok";
    tokens.register_with_permissions(
        coord_token.to_string(),
        TokenEntry {
            parent_connection_id: "conn-coord".into(),
            parent_conversation_id: coord_conv,
            working_root: PathBuf::from(&fx.bot_a.home_path),
        },
        bot_coordinator_token_permissions(),
    );
    bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator(&fx.bot_a.id));
    bot_sessions.register_conversation(coord_conv, BotMcpCallerClaims::coordinator(&fx.bot_a.id));

    // Bound Bot Worker session token.
    let worker_conv = Uuid::new_v4();
    let worker_token = "dimo_cst_worker_tok";
    tokens.register_with_permissions(
        worker_token.to_string(),
        TokenEntry {
            parent_connection_id: "conn-worker".into(),
            parent_conversation_id: worker_conv,
            working_root: PathBuf::from(&fx.bot_a.home_path),
        },
        bot_worker_token_permissions(),
    );
    bot_sessions.register_token(
        worker_token,
        BotMcpCallerClaims::worker(&fx.bot_a.id, "wrun-1", Vec::new()),
    );
    bot_sessions.register_conversation(
        worker_conv,
        BotMcpCallerClaims::worker(&fx.bot_a.id, "wrun-1", Vec::new()),
    );

    let broker = Arc::new(DelegationBroker::new(
        Arc::new(NullSpawner),
        Arc::new(NullDepth),
        Arc::new(NullStatus),
        Arc::new(NullMeta),
        Arc::new(NullEmitter),
        DelegationConfig::default(),
    ));
    let listener = Arc::new(DelegationListener::new(
        broker,
        tokens.clone(),
        Arc::new(NullParent),
    ));
    let base = start_product_mcp_gateway_with_bot_tools(
        listener,
        tokens,
        gate,
        Arc::new(NullLookup),
        ProductMcpCommandHost::default(),
        None,
        bot_tools,
        bot_sessions,
    )
    .await
    .expect("start gateway");

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let body = json!({ "operation_id": Uuid::new_v4().to_string(), "args": {} });

    // 1. Missing or unknown bearer token -> 401.
    let unauth = client
        .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let bad_tok = client
        .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
        .bearer_auth("bogus-token")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_tok.status(), StatusCode::UNAUTHORIZED);

    // 2. Valid product token, regular session token, Bot Coordinator token, and Bot Worker
    //    token all pass auth (reaching host_starting 503 because command_host is unattached).
    for (token, conv_id) in [
        ("v1-product-token", None),
        (regular_token, Some(regular_conv)),
        (coord_token, Some(coord_conv)),
        (worker_token, Some(worker_conv)),
    ] {
        let mut req = client
            .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
            .bearer_auth(token)
            .json(&body);
        if let Some(id) = conv_id {
            req = req.header("x-dimo-conversation-id", id.to_string());
        }
        let resp = req.send().await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "token {token} should pass auth and reach command_host"
        );
    }

    // 3. Mismatched X-Dimo-Conversation-Id on a bound session token -> 403.
    let mismatch = client
        .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
        .bearer_auth(regular_token)
        .header("x-dimo-conversation-id", Uuid::new_v4().to_string())
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::FORBIDDEN);

    // 4. Shared product token spoofing a Bot conversation ID -> 403.
    let spoof = client
        .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
        .bearer_auth("v1-product-token")
        .header("x-dimo-conversation-id", coord_conv.to_string())
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(spoof.status(), StatusCode::FORBIDDEN);

    // 5. Coordinator scopes include Pulse/Workflow/Search/Bot/Group command scopes while
    //    strictly excluding global admin scopes.
    let coord = bot_coordinator_scopes();
    for required in [
        "automation.read",
        "automation.write",
        "workflow.read",
        "workflow.write",
        "workflow.run",
        "workflow.approve",
        "conversation.read",
        "conversation.write",
        "application.call",
    ] {
        assert!(coord.contains(required), "coordinator missing {required}");
    }
}
