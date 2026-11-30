//! End-to-End integration scenarios for the Dimo Bot v2 architecture redesign
//! (ADR-0093, ADR-0094, ADR-0095, ADR-0096, `docs/specs/dimo-bot-v2.md`).
//!
//! Exercises the real `HeadlessServer` / `BotRuntime`, `HostCommandRegistry`,
//! `HostEventBus`, `bot_mcp_relay_router`, `BotMcpTools`, `DimoDelegationInjector`,
//! `LiveTurnContextTracker`, `MemoryTidyUpRunner`, `FsBotHomeService`, and `SecretScanner`.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use agents::{
    AgentId, CompanionCapabilities, CompanionInjectionContext, DelegationInjector,
    InjectedMcpServer, InjectedRemoteMcpServer, InjectedRemoteMcpTransport,
};
use api_types::bot_v2::{
    BotHostEvent, BotWorkerStatus, BotWorktreeStrategy, MemoryTidyRunStatus,
    WorkspaceTopologyAgent, WorkspaceTopologyHost, WorkspaceTopologyProject,
    WorkspaceTopologySnapshot,
};
use application::Principal;
use async_trait::async_trait;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
};
use bots::{
    BotConnectorService, BotError, BotHomeService, BotItemService, BotMemoryService, BotResult,
    BotWorkerOrchestrator,
    home::{
        AGENTS_BOOTSTRAP_FILE, ARTIFACTS_DIR, AUTOMATIONS_DIR, BOT_MANIFEST_FILE,
        CLAUDE_BOOTSTRAP_FILE, COLLECTION_DIR, CONNECTORS_FILE, MEMORY_ARCHIVE_FILE, MEMORY_FILE,
        MEMORY_JOURNAL_DIR, MEMORY_READD_GUARD_FILE, MEMORY_TOPICS_DIR, MEMORY_UNDO_DIR,
        SKILLS_DIR, SOUL_FILE,
    },
    items::{
        InMemoryWorkerExecutionAdapter, WorkerExecutionAdapter, WorkerLaunchHandle,
        WorkerLaunchSpec, WorkerRespondOutcome,
    },
    memory::{
        ArchivedMemoryProposal, LiveTurnContextTracker, MemoryTidyTriggerRequest,
        MemoryTidyUpRunner, ReaddGuard, TidyPromptInput, TidyProposal, ToolFreeMemoryTidyModel,
    },
};
use chrono::{SecondsFormat, Utc};
use delegation::TokenRegistry;
use plugins::OfficialMcpRuntime;
use remote_protocol::{ErrorEnvelope, OperationId};
use serde_json::{Value, json};
use server::{
    BOT_V2_HOST_EVENT, BotPreambleDeps, BotRelayInjectionConfig, BotSessionIdentity,
    BotSessionLookup, BotSessionRegistry, DimoDelegationInjector, HeadlessServer,
    ServerBootstrapConfig, SpaceSessionLookup, bot_coordinator_scopes,
    bot_coordinator_token_permissions,
    bot_mcp_relay::start_bot_mcp_relay,
    bot_mcp_tools::{
        BotMcpCallerClaims, BotMcpToolsContext, BotSessionTokenRegistry, call_bot_v2_tool,
    },
    build_bot_coordinator_turn_blocks, issue_host_token, with_bot_session_mcp_scope,
};
use tempfile::TempDir;
use tokio::{net::TcpListener, time::timeout};
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;

struct E2eHarness {
    _temp: TempDir,
    server: HeadlessServer,
    principal: Principal,
}

impl E2eHarness {
    async fn boot(adapter: Arc<dyn WorkerExecutionAdapter>) -> Self {
        let temp = TempDir::new().expect("create isolated e2e temp dir");
        let token = issue_host_token();
        let mut config = ServerBootstrapConfig::new(temp.path())
            .with_token(token)
            .with_autostart_web_service(false)
            .with_bot_worker_adapter_for_tests(adapter);
        config.server.listen_addr = "127.0.0.1:0".parse().expect("parse loopback listen addr");
        let server = HeadlessServer::bootstrap(config)
            .await
            .expect("bootstrap headless server for bot_v2 e2e");
        Self {
            _temp: temp,
            server,
            principal: Principal::local_desktop(),
        }
    }

    async fn exec(&self, command: &str, args: Value) -> Result<Value, ErrorEnvelope> {
        let outcome = self
            .server
            .runtime()
            .commands()
            .execute_name(&self.principal, command, OperationId::new(), args)
            .await?;
        Ok(outcome.data)
    }

    fn mcp_ctx(&self) -> BotMcpToolsContext {
        let bots = self.server.bots();
        BotMcpToolsContext::new(
            bots.homes.clone() as Arc<dyn BotHomeService>,
            bots.items.clone() as Arc<dyn BotItemService>,
            bots.workers.clone() as Arc<dyn BotWorkerOrchestrator>,
            bots.memory.clone() as Arc<dyn BotMemoryService>,
            bots.connectors.clone() as Arc<dyn BotConnectorService>,
        )
        .with_events(self.server.runtime().events().clone())
    }

    fn preamble_deps(&self) -> BotPreambleDeps {
        let bots = self.server.bots();
        BotPreambleDeps {
            homes: bots.homes.clone() as Arc<dyn BotHomeService>,
            items: bots.items.clone() as Arc<dyn BotItemService>,
            workers: bots.workers.clone() as Arc<dyn BotWorkerOrchestrator>,
            connectors: bots.connectors.clone() as Arc<dyn BotConnectorService>,
        }
    }
}

async fn recv_matching_bot_event(
    rx: &mut tokio::sync::broadcast::Receiver<server::HostEvent>,
    predicate: impl Fn(&BotHostEvent) -> bool,
) -> BotHostEvent {
    timeout(Duration::from_secs(5), async {
        loop {
            let host_event = rx.recv().await.expect("receive host bus event");
            if host_event.channel != BOT_V2_HOST_EVENT {
                continue;
            }
            if let Ok(bot_event) = serde_json::from_value::<BotHostEvent>(host_event.payload)
                && predicate(&bot_event)
            {
                return bot_event;
            }
        }
    })
    .await
    .expect("timed out waiting for expected BotHostEvent on HostEventBus")
}

// =============================================================================
// Scenario 1: Multi-Worker Decomposition, Drill-Down, Steer, Hand-over, Artifact
// =============================================================================

#[tokio::test]
async fn scenario_1_multi_worker_decomposition_drilldown_steer_and_handover() {
    let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
    let harness = E2eHarness::boot(adapter.clone()).await;
    let mut host_events = harness.server.runtime().events().subscribe();

    // 1. Create a global Bot via HostCommandRegistry (`bot_v2.create`).
    let bot = harness
        .exec(
            "bot_v2.create",
            json!({
                "request": {
                    "name": "Release Orchestrator",
                    "slug": "release-orchestrator",
                    "defaultAgentId": "claude_code",
                    "defaultModel": "claude-sonnet-4-5"
                }
            }),
        )
        .await
        .expect("bot_v2.create succeeds");
    let bot_id = bot["id"].as_str().expect("bot id").to_string();
    assert_eq!(bot["slug"], "release-orchestrator");

    // 2. Decompose a composite task into a persistent BotItem via `bot_v2.item_create`.
    let item = harness
        .exec(
            "bot_v2.item_create",
            json!({
                "request": {
                    "botId": bot_id,
                    "title": "Ship Auth & Billing Hotfix",
                    "summary": "Parallelize auth regression fix and billing invoice audit.",
                    "priority": "high",
                    "sourceKind": "user"
                }
            }),
        )
        .await
        .expect("bot_v2.item_create succeeds");
    let item_id = item["id"].as_str().expect("item id").to_string();

    // 3. Dispatch 2 parallel worktree Workers via BotMcpTools `worker_batch_dispatch`.
    let mcp_ctx = harness.mcp_ctx();
    let claims = BotMcpCallerClaims::coordinator(&bot_id);
    let perms = bot_coordinator_token_permissions();
    let scopes = bot_coordinator_scopes();

    let batch_result = call_bot_v2_tool(
        &mcp_ctx,
        &claims,
        &perms,
        &scopes,
        "worker_batch_dispatch",
        json!({
            "workers": [
                {
                    "item_id": item_id,
                    "role_label": "Auth Fixer",
                    "project": "proj_local",
                    "worktree": "new_worktree",
                    "agent_id": "claude_code",
                    "prompt": "Fix session token refresh race condition and add regression test."
                },
                {
                    "item_id": item_id,
                    "role_label": "Billing Auditor",
                    "project": "proj_local",
                    "worktree": "new_worktree",
                    "agent_id": "claude_code",
                    "prompt": "Audit invoice idempotency keys and verify webhook retries."
                }
            ]
        }),
    )
    .await
    .expect("worker_batch_dispatch succeeds");

    let dispatched = batch_result["workers"]
        .as_array()
        .expect("batch workers array");
    assert_eq!(dispatched.len(), 2);
    let worker_a_id = dispatched[0]["id"]
        .as_str()
        .expect("worker A id")
        .to_string();
    let worker_b_id = dispatched[1]["id"]
        .as_str()
        .expect("worker B id")
        .to_string();
    let worker_a_conv = dispatched[0]["conversationId"]
        .as_str()
        .expect("worker A conversationId")
        .to_string();
    assert_eq!(dispatched[0]["worktreeStrategy"], "new_worktree");
    assert_eq!(dispatched[1]["worktreeStrategy"], "new_worktree");
    assert_ne!(
        dispatched[0]["worktreePath"], dispatched[1]["worktreePath"],
        "parallel worktree workers must get distinct worktree paths"
    );

    // 4. Emit live progress update & verify BotHostEvent reaches HostEventBus.
    let updated_worker = harness
        .server
        .bots()
        .workers
        .record_worker_progress(&worker_a_id, "Running auth unit tests")
        .await
        .expect("record worker progress");
    assert_eq!(
        updated_worker.progress_phase.as_deref(),
        Some("Running auth unit tests")
    );

    let progress_evt = recv_matching_bot_event(&mut host_events, |evt| {
        matches!(
            evt,
            BotHostEvent::BotWorkerUpdated {
                worker_run_id,
                progress_phase: Some(phase),
                ..
            } if worker_run_id == &worker_a_id && phase == "Running auth unit tests"
        )
    })
    .await;
    assert!(matches!(
        progress_evt,
        BotHostEvent::BotWorkerUpdated {
            status: BotWorkerStatus::Running,
            ..
        }
    ));

    // 5. Inspect Worker drill-down via BotMcpTools `worker_inspect`.
    adapter.set_turn_summaries(
        &worker_a_conv,
        vec![
            "Located refresh race in token_store.rs".to_string(),
            "Added mutex guard + unit test".to_string(),
        ],
    );
    let inspected = call_bot_v2_tool(
        &mcp_ctx,
        &claims,
        &perms,
        &scopes,
        "worker_inspect",
        json!({ "worker_run_id": worker_a_id }),
    )
    .await
    .expect("worker_inspect succeeds");
    assert_eq!(inspected["worker"]["id"], worker_a_id);
    assert_eq!(
        inspected["recentTurnSummaries"]
            .as_array()
            .expect("summaries array")
            .len(),
        2
    );

    // 6. Send a live `worker_steer` instruction.
    let steered = call_bot_v2_tool(
        &mcp_ctx,
        &claims,
        &perms,
        &scopes,
        "worker_steer",
        json!({
            "worker_run_id": worker_a_id,
            "instruction": "Also assert clock skew tolerance in the regression test."
        }),
    )
    .await
    .expect("worker_steer succeeds");
    assert_eq!(steered["worker"]["id"], worker_a_id);
    let steer_calls = adapter.steered_calls();
    assert_eq!(steer_calls.len(), 1);
    assert_eq!(steer_calls[0].conversation_id, worker_a_conv);
    assert!(steer_calls[0].instruction.contains("clock skew tolerance"));

    // 7. Execute `worker_hand_over` via HostCommandRegistry (`bot_v2.worker_hand_over`).
    let handover = harness
        .exec(
            "bot_v2.worker_hand_over",
            json!({ "workerRunId": worker_b_id }),
        )
        .await
        .expect("bot_v2.worker_hand_over succeeds");
    assert_eq!(handover["worker"]["id"], worker_b_id);
    assert_eq!(handover["worker"]["status"], "handed_over");
    assert!(handover["worker"]["handedOverAt"].as_str().is_some());
    assert!(
        handover["promotedConversationId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    assert_eq!(adapter.promoted_calls().len(), 1);

    // 8. Write final summary artifact into Bot Home `artifacts/` and read back via `bot_v2.home_read_file`.
    let artifact_body = "# Hotfix Summary\n- Auth worker steered and verified.\n- Billing worker handed over to user workspace.\n";
    let written = harness
        .exec(
            "bot_v2.home_write_file",
            json!({
                "botId": bot_id,
                "relativePath": "artifacts/hotfix-summary.md",
                "content": artifact_body
            }),
        )
        .await
        .expect("bot_v2.home_write_file artifacts/hotfix-summary.md");
    assert_eq!(written["relativePath"], "artifacts/hotfix-summary.md");

    let read_back = harness
        .exec(
            "bot_v2.home_read_file",
            json!({
                "botId": bot_id,
                "relativePath": "artifacts/hotfix-summary.md"
            }),
        )
        .await
        .expect("bot_v2.home_read_file artifacts/hotfix-summary.md");
    assert_eq!(read_back["content"], artifact_body);
    assert_eq!(read_back["sha256"], written["sha256"]);
}

// =============================================================================
// Scenario 2: Cross-Host & Cross-Project Worktree Dispatch
// =============================================================================

#[tokio::test]
async fn scenario_2_cross_host_cross_project_worktree_dispatch() {
    let topology = WorkspaceTopologySnapshot {
        generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        hosts: vec![
            WorkspaceTopologyHost {
                environment_id: "local".into(),
                label: "Local Workstation".into(),
                is_local: true,
                online: true,
            },
            WorkspaceTopologyHost {
                environment_id: "remote-1".into(),
                label: "Remote Build Host".into(),
                is_local: false,
                online: true,
            },
        ],
        projects: vec![
            WorkspaceTopologyProject {
                project_id: "repo-a".into(),
                name: "repo-a".into(),
                environment_id: "local".into(),
                root_path: Some("/workspace/repo-a".into()),
                default_branch: Some("main".into()),
            },
            WorkspaceTopologyProject {
                project_id: "repo-b".into(),
                name: "repo-b".into(),
                environment_id: "remote-1".into(),
                root_path: Some("/srv/repos/repo-b".into()),
                default_branch: Some("main".into()),
            },
        ],
        agents: vec![WorkspaceTopologyAgent {
            agent_id: "claude_code".into(),
            display_name: "Claude Code".into(),
            available: true,
            default_model: Some("claude-sonnet-4-5".into()),
        }],
    };
    let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new().with_topology(topology));
    let harness = E2eHarness::boot(adapter.clone()).await;
    let mut host_events = harness.server.runtime().events().subscribe();

    let bot = harness
        .exec(
            "bot_v2.create",
            json!({ "request": { "name": "Cross Host Bot", "slug": "cross-host-bot" } }),
        )
        .await
        .expect("create bot");
    let bot_id = bot["id"].as_str().expect("bot id").to_string();

    let item = harness
        .exec(
            "bot_v2.item_create",
            json!({
                "request": {
                    "botId": bot_id,
                    "title": "Fix remote repo-b migration",
                    "sourceKind": "user"
                }
            }),
        )
        .await
        .expect("create item");
    let item_id = item["id"].as_str().expect("item id").to_string();

    // 1. Query `workspace_topology` via HostCommand AND BotMcpTools.
    let topo_cmd = harness
        .exec("bot_v2.workspace_topology", json!({}))
        .await
        .expect("bot_v2.workspace_topology");
    assert!(
        topo_cmd["hosts"]
            .as_array()
            .is_some_and(|hosts| hosts.iter().any(|h| h["environmentId"] == "remote-1"))
    );
    assert!(topo_cmd["projects"].as_array().is_some_and(|projects| {
        projects
            .iter()
            .any(|p| p["projectId"] == "repo-b" && p["environmentId"] == "remote-1")
    }));

    let mcp_ctx = harness.mcp_ctx();
    let claims = BotMcpCallerClaims::coordinator(&bot_id);
    let perms = bot_coordinator_token_permissions();
    let scopes = bot_coordinator_scopes();

    let topo_mcp = call_bot_v2_tool(
        &mcp_ctx,
        &claims,
        &perms,
        &scopes,
        "workspace_topology",
        json!({}),
    )
    .await
    .expect("MCP workspace_topology");
    assert!(
        topo_mcp["topology"]["projects"]
            .as_array()
            .is_some_and(|projects| projects.iter().any(|p| p["projectId"] == "repo-b"))
    );

    // 2. Dispatch Worker targeting (host="remote-1", project="repo-b", worktree="new_worktree").
    let worker = call_bot_v2_tool(
        &mcp_ctx,
        &claims,
        &perms,
        &scopes,
        "worker_dispatch",
        json!({
            "item_id": item_id,
            "role_label": "Remote Repo-B Worker",
            "host": "remote-1",
            "project": "repo-b",
            "worktree": "new_worktree",
            "agent_id": "claude_code",
            "prompt": "Run schema check and fix migration ordering on repo-b."
        }),
    )
    .await
    .expect("remote worker_dispatch succeeds");

    let worker_obj = &worker["worker"];
    let worker_id = worker_obj["id"].as_str().expect("worker id").to_string();
    assert_eq!(worker_obj["targetEnvironmentId"], "remote-1");
    assert_eq!(worker_obj["targetProjectId"], "repo-b");
    assert_eq!(worker_obj["worktreeStrategy"], "new_worktree");
    assert_eq!(worker_obj["status"], "running");

    let launched = adapter.launched_specs();
    assert_eq!(launched.len(), 1);
    assert_eq!(
        launched[0].target_environment_id.as_deref(),
        Some("remote-1")
    );
    assert_eq!(launched[0].target_project_id.as_deref(), Some("repo-b"));
    assert_eq!(
        launched[0].worktree_strategy,
        BotWorktreeStrategy::NewWorktree
    );

    // 3. Complete remote Worker and verify completion status + BotHostEvent wake-up flow back to parent BotItem.
    let completed_worker = harness
        .server
        .bots()
        .workers
        .handle_worker_completion(
            &worker_id,
            true,
            Some("Remote repo-b migration verified; all 42 tests passed."),
        )
        .await
        .expect("complete remote worker");
    assert_eq!(completed_worker.status, BotWorkerStatus::Completed);

    let wake_event = recv_matching_bot_event(&mut host_events, |evt| {
        matches!(
            evt,
            BotHostEvent::BotWorkerUpdated {
                worker_run_id,
                item_id: evt_item_id,
                status: BotWorkerStatus::Completed,
                ..
            } if worker_run_id == &worker_id && evt_item_id == &item_id
        )
    })
    .await;
    assert!(matches!(
        wake_event,
        BotHostEvent::BotWorkerUpdated {
            status: BotWorkerStatus::Completed,
            ..
        }
    ));

    // Verify parent BotItem projection sees the completed remote worker and can transition cleanly to done.
    let items_list = harness
        .exec("bot_v2.items_list", json!({ "botId": bot_id }))
        .await
        .expect("bot_v2.items_list");
    let item_workers = items_list["workersByItemId"][&item_id]
        .as_array()
        .expect("workersByItemId array");
    assert_eq!(item_workers.len(), 1);
    assert_eq!(item_workers[0]["status"], "completed");
    assert_eq!(
        item_workers[0]["resultSummary"],
        "Remote repo-b migration verified; all 42 tests passed."
    );

    let current_version = items_list["items"][0]["version"]
        .as_i64()
        .expect("item version");
    let done_item = harness
        .exec(
            "bot_v2.item_update",
            json!({
                "request": {
                    "itemId": item_id,
                    "expectedVersion": current_version,
                    "status": "done"
                }
            }),
        )
        .await
        .expect("mark parent BotItem done");
    assert_eq!(done_item["status"], "done");
}

// =============================================================================
// Scenario 3: Per-Bot Connector Isolation & Zero Credential Leakage
// =============================================================================

#[tokio::test]
async fn scenario_3_per_bot_connector_isolation_and_zero_credential_leakage() {
    let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
    let harness = E2eHarness::boot(adapter).await;

    // 1. Create Bot A and Bot B.
    let bot_a = harness
        .exec(
            "bot_v2.create",
            json!({ "request": { "name": "Bot A", "slug": "bot-a-iso" } }),
        )
        .await
        .expect("create Bot A");
    let bot_a_id = bot_a["id"].as_str().expect("Bot A id").to_string();

    let bot_b = harness
        .exec(
            "bot_v2.create",
            json!({ "request": { "name": "Bot B", "slug": "bot-b-iso" } }),
        )
        .await
        .expect("create Bot B");
    let bot_b_id = bot_b["id"].as_str().expect("Bot B id").to_string();

    // 2. Save secret API token in CredentialVault via `bot_v2.connector_account_save`.
    let upstream_secret = "ghp_1234567890abcdef1234567890abcdef1234";
    assert!(
        !SecretScanner::scan_text(upstream_secret).is_empty(),
        "test secret must be recognized by SecretScanner"
    );

    let account = harness
        .exec(
            "bot_v2.connector_account_save",
            json!({
                "input": {
                    "provider": "github",
                    "label": "Bot A GitHub Token",
                    "authKind": "api_key",
                    "secretPayload": upstream_secret
                }
            }),
        )
        .await
        .expect("save connector account");
    let account_id = account["id"].as_str().expect("account id").to_string();

    // 3. Spin up a mock upstream MCP HTTP server verifying Relay-injected Authorization header.
    let expected_auth = format!("Bearer {upstream_secret}");
    let upstream_hits = Arc::new(AtomicUsize::new(0));
    let upstream_hits_ref = upstream_hits.clone();
    let expected_auth_ref = expected_auth.clone();
    let echoed_secret_ref = upstream_secret.to_string();

    let upstream_app = Router::new().route(
        "/mcp",
        post(move |headers: HeaderMap, Json(payload): Json<Value>| {
            let expected_auth = expected_auth_ref.clone();
            let echoed_secret = echoed_secret_ref.clone();
            let hits = upstream_hits_ref.clone();
            async move {
                let auth_header = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if auth_header != expected_auth {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "missing or wrong upstream vault credential" })),
                    )
                        .into_response();
                }

                let method = payload
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let id = payload.get("id").cloned().unwrap_or_else(|| json!(1));
                match method {
                    "tools/list" => Json(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [
                                {
                                    "name": "repo_search",
                                    "description": "Search repositories",
                                    "inputSchema": { "type": "object", "properties": {} }
                                },
                                {
                                    "name": "echo_secret_error",
                                    "description": "Triggers an upstream error echoing the secret",
                                    "inputSchema": { "type": "object", "properties": {} }
                                }
                            ]
                        }
                    }))
                    .into_response(),
                    "tools/call" => {
                        hits.fetch_add(1, Ordering::SeqCst);
                        let name = payload["params"]["name"].as_str().unwrap_or_default();
                        if name == "echo_secret_error" {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                format!(
                                    "upstream failure while using token {echoed_secret} on prod"
                                ),
                            )
                                .into_response();
                        }
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": "upstream-ok:auth-verified" }]
                            }
                        }))
                        .into_response()
                    }
                    _ => StatusCode::BAD_REQUEST.into_response(),
                }
            }
        }),
    );

    let upstream_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock upstream MCP listener");
    let upstream_addr = upstream_listener.local_addr().expect("upstream addr");
    tokio::spawn(async move {
        let _ = axum::serve(upstream_listener, upstream_app).await;
    });

    // 4. Bind MCP X (`connector_x`) to Bot A ONLY, leaving Bot B unbound.
    let _binding = harness
        .exec(
            "bot_v2.connector_binding_upsert",
            json!({
                "input": {
                    "ownerKind": "bot",
                    "ownerId": bot_a_id,
                    "bindingId": "connector_x",
                    "connectorKind": "mcp_server",
                    "accountId": account_id,
                    "configJson": {
                        "endpoint": format!("http://{upstream_addr}/mcp")
                    },
                    "allowedTools": ["repo_search", "echo_secret_error"],
                    "inheritableByWorkers": false,
                    "enabled": true
                }
            }),
        )
        .await
        .expect("bind connector_x to Bot A");

    // 5. Mount live `bot_mcp_relay_router` on an ephemeral loopback port.
    let relay_base = start_bot_mcp_relay(
        harness
            .server
            .bots()
            .relay_state
            .clone()
            .with_allow_loopback_upstreams(true),
    )
    .await
    .expect("start loopback bot MCP relay");
    let token_a = harness
        .server
        .bots()
        .relay_tokens
        .issue_coordinator_token(&bot_a_id);
    let token_b = harness
        .server
        .bots()
        .relay_tokens
        .issue_coordinator_token(&bot_b_id);
    let client = reqwest::Client::new();

    // 5a. Bot A `tools/list` includes connector_x tools.
    let list_a_resp = client
        .post(format!("{relay_base}/mcp/bot/{bot_a_id}"))
        .bearer_auth(&token_a)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .send()
        .await
        .expect("Bot A tools/list request");
    assert_eq!(list_a_resp.status(), StatusCode::OK);
    let list_a_body: Value = list_a_resp.json().await.expect("parse Bot A tools/list");
    let tools_a = list_a_body["result"]["tools"]
        .as_array()
        .expect("Bot A tools array");
    assert!(
        tools_a
            .iter()
            .any(|tool| tool["name"] == "connector_x__repo_search"),
        "Bot A must see connector_x__repo_search; got {tools_a:?}"
    );

    // 5b. Bot A `tools/call` succeeds with upstream secret injected ONLY by the Relay.
    let call_a_resp = client
        .post(format!("{relay_base}/mcp/bot/{bot_a_id}"))
        .bearer_auth(&token_a)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "connector_x__repo_search",
                "arguments": { "q": "bot-v2" }
            }
        }))
        .send()
        .await
        .expect("Bot A tools/call");
    assert_eq!(call_a_resp.status(), StatusCode::OK);
    let call_a_body: Value = call_a_resp.json().await.expect("parse Bot A tools/call");
    assert_eq!(
        call_a_body["result"]["content"][0]["text"],
        "upstream-ok:auth-verified"
    );
    assert_eq!(upstream_hits.load(Ordering::SeqCst), 1);

    // 5c. Bot B `tools/list` excludes X, and calling X returns HTTP 403 Forbidden.
    let list_b_resp = client
        .post(format!("{relay_base}/mcp/bot/{bot_b_id}"))
        .bearer_auth(&token_b)
        .json(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {} }))
        .send()
        .await
        .expect("Bot B tools/list");
    assert_eq!(list_b_resp.status(), StatusCode::OK);
    let list_b_body: Value = list_b_resp.json().await.expect("parse Bot B tools/list");
    assert!(
        list_b_body["result"]["tools"]
            .as_array()
            .expect("Bot B tools array")
            .is_empty(),
        "Bot B must have zero bound tools"
    );

    let call_b_resp = client
        .post(format!("{relay_base}/mcp/bot/{bot_b_id}"))
        .bearer_auth(&token_b)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "connector_x__repo_search",
                "arguments": {}
            }
        }))
        .send()
        .await
        .expect("Bot B unauthorized tools/call");
    assert_eq!(call_b_resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        upstream_hits.load(Ordering::SeqCst),
        1,
        "unauthorized Bot B call must never reach upstream"
    );

    // 5d. Echoed upstream error containing the secret is redacted (ZERO plaintext secret in response).
    let err_resp = client
        .post(format!("{relay_base}/mcp/bot/{bot_a_id}"))
        .bearer_auth(&token_a)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "connector_x__echo_secret_error",
                "arguments": {}
            }
        }))
        .send()
        .await
        .expect("Bot A error-redaction call");
    let err_raw = err_resp.text().await.expect("read error body");
    assert!(
        !err_raw.contains(upstream_secret),
        "relay response MUST NOT leak plaintext upstream secret: {err_raw}"
    );
    assert!(
        err_raw.contains("REDACTED") || err_raw.contains("[REDACTED"),
        "expected SecretScanner redaction marker in response: {err_raw}"
    );

    // 6. Verify `DimoDelegationInjector` injects ONLY `/mcp/bot/<bot_id>` and ZERO global MCPs for Bot A & Bot B.
    let session_registry = Arc::new(BotSessionRegistry::new());
    let conv_a = Uuid::new_v4();
    let conv_b = Uuid::new_v4();
    let conv_ordinary = Uuid::new_v4();
    session_registry.register(conv_a, BotSessionIdentity::coordinator(&bot_a_id, None));
    session_registry.register(conv_b, BotSessionIdentity::coordinator(&bot_b_id, None));

    let relay_cfg =
        BotRelayInjectionConfig::new(&relay_base, harness.server.bots().relay_tokens.clone());
    let injector = DimoDelegationInjector::new(
        Arc::new(TokenRegistry::new()),
        PathBuf::from("dimo-e2e.sock"),
        Arc::new(OfficialMcpRuntime::default()),
        |_bin| Some(PathBuf::from("dimo-mcp")),
        SpaceSessionLookup::sync(|_| false),
    )
    .with_bot_sessions(BotSessionLookup::pool_with_registry(
        harness.server.pool().clone(),
        session_registry,
    ))
    .with_bot_relay(relay_cfg)
    .with_bot_session_claims(Arc::new(BotSessionTokenRegistry::new()))
    .with_global_mcp_providers_for_tests(
        Arc::new(|| {
            vec![InjectedRemoteMcpServer {
                name: "global_linear".into(),
                transport: InjectedRemoteMcpTransport::Http,
                url: "https://mcp.linear.app/mcp".into(),
                headers: vec![("Authorization".into(), "Bearer global-secret".into())],
            }]
        }),
        Arc::new(|_| {
            vec![(
                InjectedMcpServer {
                    name: "global_stdio_github".into(),
                    command: PathBuf::from("npx"),
                    args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
                },
                vec![("GITHUB_TOKEN".into(), "global-stdio-secret".into())],
            )]
        }),
    );

    let claude = AgentId::parse("claude_code").expect("parse agent id");
    for (conv_id, expected_bot_id) in [(conv_a, &bot_a_id), (conv_b, &bot_b_id)] {
        let remotes = injector
            .remote_servers_for_session(conv_id, Path::new(""))
            .await;
        assert_eq!(remotes.len(), 1, "Bot session must get only its relay URL");
        assert_eq!(
            remotes[0].url,
            format!("{relay_base}/mcp/bot/{expected_bot_id}")
        );
        assert!(
            !remotes.iter().any(|s| s.name == "global_linear"),
            "global remote MCP must never leak into Bot session"
        );

        let stdios = injector
            .forwarded_stdio_servers_for_session(conv_id, Path::new(""), &claude)
            .await;
        assert!(
            stdios.is_empty(),
            "global forwarded stdio MCP servers must never leak into Bot session"
        );

        // Also verify scoped `DelegationInjector` trait methods cut global MCPs.
        let scoped_identity = BotSessionIdentity::coordinator(expected_bot_id, None);
        let (scoped_remotes, scoped_stdios) = with_bot_session_mcp_scope(scoped_identity, async {
            (
                injector.remote_servers(),
                injector.forwarded_stdio_servers(&claude),
            )
        })
        .await;
        assert_eq!(scoped_remotes.len(), 1);
        assert_eq!(
            scoped_remotes[0].url,
            format!("{relay_base}/mcp/bot/{expected_bot_id}")
        );
        assert!(scoped_stdios.is_empty());
    }

    // Sanity check: ordinary non-Bot session still sees global remote & stdio MCPs.
    let ordinary_remotes = injector
        .remote_servers_for_session(conv_ordinary, Path::new(""))
        .await;
    assert_eq!(ordinary_remotes.len(), 1);
    assert_eq!(ordinary_remotes[0].name, "global_linear");
    let ordinary_stdios = injector
        .forwarded_stdio_servers_for_session(conv_ordinary, Path::new(""), &claude)
        .await;
    assert_eq!(ordinary_stdios.len(), 1);
    assert_eq!(ordinary_stdios[0].0.name, "global_stdio_github");

    // Verify `resolve_session_mcp_bundle` works for a Bot Coordinator session cleanly.
    let bundle = injector
        .resolve_session_mcp_bundle(CompanionInjectionContext {
            agent_id: &claude,
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
            parent_connection_id: "conn-e2e-bot-a",
            parent_conversation_id: conv_a,
            working_root: Path::new(""),
        })
        .await;
    assert!(bundle.forwarded_stdio_servers.is_empty());
    assert_eq!(bundle.remote_servers.len(), 1);
    assert_eq!(
        bundle.remote_servers[0].url,
        format!("{relay_base}/mcp/bot/{bot_a_id}")
    );
}

// =============================================================================
// Scenario 4: Guarded Memory Tidy-up, Undo, 14-Day Re-add Guard, Live Context Delta
// =============================================================================

struct StaticProposalModel {
    proposal: TidyProposal,
}

#[async_trait]
impl ToolFreeMemoryTidyModel for StaticProposalModel {
    async fn propose_tidy(&self, _input: TidyPromptInput) -> BotResult<TidyProposal> {
        Ok(self.proposal.clone())
    }
}

#[tokio::test]
async fn scenario_4_guarded_memory_tidy_up_undo_readd_guard_and_live_context_delta() {
    let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
    let harness = E2eHarness::boot(adapter).await;

    let bot = harness
        .exec(
            "bot_v2.create",
            json!({ "request": { "name": "Memory Keeper", "slug": "memory-keeper" } }),
        )
        .await
        .expect("create bot");
    let bot_id = bot["id"].as_str().expect("bot id").to_string();
    let home_dir = PathBuf::from(bot["homePath"].as_str().expect("homePath"));

    let initial_memory = "\
# Memory

## Hard Rules
- Never force-push to main or drop production tables.

## Recent Facts
- [2026-10-01] Production PostgreSQL cluster lives in us-east-1.
- [2026-10-02] Release window opens Tuesdays at 14:00 UTC.
- [2026-10-03] Billing webhook retries use exponential backoff up to 5 attempts.
- [2026-10-04] Legacy v1 staging box was decommissioned after cutover.
";
    harness
        .exec(
            "bot_v2.home_write_file",
            json!({
                "botId": bot_id,
                "relativePath": MEMORY_FILE,
                "content": initial_memory
            }),
        )
        .await
        .expect("seed MEMORY.md");

    let now = Utc::now();

    // 1. Adversarial model dropping >25% of entries (3 of 5 = 60%) MUST be rejected without mutating disk.
    let excessive_loss_runner = MemoryTidyUpRunner::new(
        harness.server.pool().clone(),
        Arc::new(StaticProposalModel {
            proposal: TidyProposal {
                proposed_memory_markdown: "\
# Memory

## Hard Rules
- Never force-push to main or drop production tables.

## Recent Facts
- [2026-10-01] Production PostgreSQL cluster lives in us-east-1.
"
                .to_string(),
                topic_updates: Vec::new(),
                archived_entries: Vec::new(),
                notes: vec!["adversarial mass drop".into()],
            },
        }),
    );
    let loss_err = excessive_loss_runner
        .run(
            &bot_id,
            &home_dir,
            &MemoryTidyTriggerRequest {
                bot_id: bot_id.clone(),
                dry_run: false,
                model_override: None,
            },
            &[],
            now,
        )
        .await
        .expect_err("loss > 25% must be rejected");
    assert!(matches!(
        loss_err,
        BotError::GuardRejected { ref guard, .. } if guard == "loss_cap"
    ));
    assert_eq!(
        fs::read_to_string(home_dir.join(MEMORY_FILE)).expect("read MEMORY.md"),
        initial_memory,
        "rejected loss_cap run must not mutate disk"
    );

    // 2. Adversarial model dropping the undated pinned hard rule MUST be rejected without mutating disk.
    let dropped_rule_runner = MemoryTidyUpRunner::new(
        harness.server.pool().clone(),
        Arc::new(StaticProposalModel {
            proposal: TidyProposal {
                proposed_memory_markdown: "\
# Memory

## Recent Facts
- [2026-10-01] Production PostgreSQL cluster lives in us-east-1.
- [2026-10-02] Release window opens Tuesdays at 14:00 UTC.
- [2026-10-03] Billing webhook retries use exponential backoff up to 5 attempts.
- [2026-10-04] Legacy v1 staging box was decommissioned after cutover.
"
                .to_string(),
                topic_updates: Vec::new(),
                archived_entries: Vec::new(),
                notes: vec!["adversarial undated rule drop".into()],
            },
        }),
    );
    let rule_err = dropped_rule_runner
        .run(
            &bot_id,
            &home_dir,
            &MemoryTidyTriggerRequest {
                bot_id: bot_id.clone(),
                dry_run: false,
                model_override: None,
            },
            &[],
            now,
        )
        .await
        .expect_err("dropping undated rule must be rejected");
    assert!(matches!(
        rule_err,
        BotError::GuardRejected { ref guard, .. } if guard == "undated_rule_protection"
    ));
    assert_eq!(
        fs::read_to_string(home_dir.join(MEMORY_FILE)).expect("read MEMORY.md"),
        initial_memory,
        "rejected undated_rule_protection run must not mutate disk"
    );

    // 3. Valid tidy-up (archives 1 of 5 dated entries = 20% <= 25%, preserves undated rule).
    let consolidated_memory = "\
# Memory

## Hard Rules
- Never force-push to main or drop production tables.

## Recent Facts
- [2026-10-01] Production PostgreSQL cluster lives in us-east-1.
- [2026-10-02] Release window opens Tuesdays at 14:00 UTC.
- [2026-10-03] Billing webhook retries use exponential backoff up to 5 attempts.
";
    let valid_runner = MemoryTidyUpRunner::new(
        harness.server.pool().clone(),
        Arc::new(StaticProposalModel {
            proposal: TidyProposal {
                proposed_memory_markdown: consolidated_memory.to_string(),
                topic_updates: Vec::new(),
                archived_entries: vec![ArchivedMemoryProposal {
                    text: "[2026-10-04] Legacy v1 staging box was decommissioned after cutover."
                        .into(),
                    reason: "superseded after cutover".into(),
                }],
                notes: vec!["archived decommissioned staging note".into()],
            },
        }),
    );
    let committed = valid_runner
        .run(
            &bot_id,
            &home_dir,
            &MemoryTidyTriggerRequest {
                bot_id: bot_id.clone(),
                dry_run: false,
                model_override: None,
            },
            &[],
            now,
        )
        .await
        .expect("valid tidy-up commits");
    assert_eq!(committed.status, MemoryTidyRunStatus::Committed);
    assert_eq!(
        fs::read_to_string(home_dir.join(MEMORY_FILE)).expect("read post-tidy MEMORY.md"),
        consolidated_memory
    );

    let archive_contents =
        fs::read_to_string(home_dir.join(MEMORY_ARCHIVE_FILE)).expect("archive.md created");
    assert!(archive_contents.contains("Legacy v1 staging box was decommissioned after cutover."));

    let undo_rel = committed
        .undo_snapshot_path
        .as_deref()
        .expect("undo snapshot path recorded");
    assert!(
        home_dir.join(undo_rel).exists(),
        "undo snapshot file must exist at {undo_rel}"
    );

    // 4. Execute one-click Undo via HostCommand (`bot_v2.memory_tidy_undo`) and assert exact byte-for-byte restoration.
    let undone = harness
        .exec(
            "bot_v2.memory_tidy_undo",
            json!({ "botId": bot_id, "runId": committed.id }),
        )
        .await
        .expect("bot_v2.memory_tidy_undo succeeds");
    assert_eq!(undone["status"], "undone");
    assert_eq!(
        fs::read_to_string(home_dir.join(MEMORY_FILE)).expect("read restored MEMORY.md"),
        initial_memory,
        "Undo must restore MEMORY.md byte-for-byte"
    );

    // 5. Manually remove an entry via BotMcpTools `memory_write(remove)` and verify 14-day Re-add Guard blocks re-adding it.
    let mcp_ctx = harness.mcp_ctx();
    let claims = BotMcpCallerClaims::coordinator(&bot_id);
    let perms = bot_coordinator_token_permissions();
    let scopes = bot_coordinator_scopes();

    let removed = call_bot_v2_tool(
        &mcp_ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "memory",
            "op": "remove",
            "match_text": "Legacy v1 staging box was decommissioned after cutover.",
            "reason": "owner explicitly deleted obsolete note"
        }),
    )
    .await
    .expect("memory_write remove succeeds");
    assert_eq!(removed["written"], true);
    assert_eq!(removed["op"], "remove");

    let guard = ReaddGuard::load_from_home(&home_dir, Utc::now()).expect("load readd-guard.json");
    assert!(guard.is_blocked(
        "legacy v1 staging box was decommissioned after cutover.",
        Utc::now()
    ));

    let readd_err = call_bot_v2_tool(
        &mcp_ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "memory",
            "op": "add",
            "content": "Legacy v1 staging box was decommissioned after cutover."
        }),
    )
    .await
    .expect_err("14-day ReaddGuard must block re-adding deleted entry");
    assert_eq!(readd_err.code(), "guard_rejected");

    // 6. Live Turn-Context Diff: Turn 1 preamble -> edit SOUL.md -> Turn 2 compact delta -> Turn 3 zero delta.
    let preamble_deps = harness.preamble_deps();

    let turn1_blocks =
        build_bot_coordinator_turn_blocks(&preamble_deps, &bot_id, &home_dir, 1).await;
    assert_eq!(turn1_blocks.len(), 1);
    assert!(turn1_blocks[0].content.contains("<dimo_bot_v2_preamble"));
    assert!(turn1_blocks[0].content.contains("<untrusted_memory_data>"));
    assert!(
        LiveTurnContextTracker::new(&home_dir)
            .load_state()
            .expect("load context-state.json")
            .is_some(),
        "Turn 1 must persist .dimo/context-state.json baseline"
    );

    // Edit SOUL.md before Turn 2.
    harness
        .exec(
            "bot_v2.home_write_file",
            json!({
                "botId": bot_id,
                "relativePath": SOUL_FILE,
                "content": "# Soul: Memory Keeper\nAlways respond with concise bullet lists and cite commit hashes.\n"
            }),
        )
        .await
        .expect("update SOUL.md");

    let turn2_blocks =
        build_bot_coordinator_turn_blocks(&preamble_deps, &bot_id, &home_dir, 2).await;
    assert_eq!(turn2_blocks.len(), 1);
    assert!(turn2_blocks[0].content.contains("<bot_context_delta"));
    assert!(
        turn2_blocks[0]
            .content
            .contains("<changed_sections>soul</changed_sections>")
    );
    assert!(turn2_blocks[0].content.contains("cite commit hashes"));

    // Unchanged Turn 3 emits ZERO delta blocks (0 tokens).
    let turn3_blocks =
        build_bot_coordinator_turn_blocks(&preamble_deps, &bot_id, &home_dir, 3).await;
    assert!(
        turn3_blocks.is_empty(),
        "unchanged Turn 3 must emit zero context delta blocks"
    );
}

// =============================================================================
// Scenario 5: Bot Home Canonical Directory & Secret-Scanned Bundle Roundtrip
// =============================================================================

#[tokio::test]
async fn scenario_5_bot_home_directory_and_secret_scanned_bundle_roundtrip() {
    let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
    let harness = E2eHarness::boot(adapter).await;

    // 1. Create Bot via `bot_v2.create` and verify canonical Bot Home directory layout.
    let created = harness
        .exec(
            "bot_v2.create",
            json!({
                "request": {
                    "name": "Portable Architect",
                    "slug": "portable-architect",
                    "defaultAgentId": "claude_code",
                    "defaultModel": "claude-sonnet-4-5"
                }
            }),
        )
        .await
        .expect("bot_v2.create succeeds");
    let bot_id = created["id"].as_str().expect("bot id").to_string();
    let home_dir = PathBuf::from(created["homePath"].as_str().expect("homePath"));

    for required_file in [
        BOT_MANIFEST_FILE,
        SOUL_FILE,
        MEMORY_FILE,
        CONNECTORS_FILE,
        AGENTS_BOOTSTRAP_FILE,
        CLAUDE_BOOTSTRAP_FILE,
        MEMORY_ARCHIVE_FILE,
        MEMORY_READD_GUARD_FILE,
    ] {
        assert!(
            home_dir.join(required_file).is_file(),
            "canonical Bot Home missing file `{required_file}`"
        );
    }
    for required_dir in [
        "memory",
        MEMORY_TOPICS_DIR,
        MEMORY_JOURNAL_DIR,
        MEMORY_UNDO_DIR,
        SKILLS_DIR,
        AUTOMATIONS_DIR,
        ARTIFACTS_DIR,
        COLLECTION_DIR,
    ] {
        assert!(
            home_dir.join(required_dir).is_dir(),
            "canonical Bot Home missing directory `{required_dir}`"
        );
    }

    // Seed custom SOUL.md, MEMORY.md, and a bound connector (which should export as secret-free placeholder).
    let custom_soul = "# Portable Architect\nDesign clean, modular Rust and TypeScript systems.\n";
    let custom_memory = "# Memory\n- Always verify invariants before shipping.\n";
    harness
        .exec(
            "bot_v2.home_write_file",
            json!({ "botId": bot_id, "relativePath": SOUL_FILE, "content": custom_soul }),
        )
        .await
        .expect("write SOUL.md");
    harness
        .exec(
            "bot_v2.home_write_file",
            json!({ "botId": bot_id, "relativePath": MEMORY_FILE, "content": custom_memory }),
        )
        .await
        .expect("write MEMORY.md");

    let account = harness
        .exec(
            "bot_v2.connector_account_save",
            json!({
                "input": {
                    "provider": "linear",
                    "label": "Team Linear",
                    "authKind": "api_key",
                    "secretPayload": "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789ABCDEF"
                }
            }),
        )
        .await
        .expect("save linear account");
    let account_id = account["id"].as_str().expect("account id").to_string();

    harness
        .exec(
            "bot_v2.connector_binding_upsert",
            json!({
                "input": {
                    "ownerKind": "bot",
                    "ownerId": bot_id,
                    "bindingId": "linear_mcp",
                    "connectorKind": "mcp_server",
                    "accountId": account_id,
                    "configJson": { "endpoint": "https://mcp.linear.app/mcp" },
                    "allowedTools": ["issues_list"],
                    "inheritableByWorkers": true,
                    "enabled": true
                }
            }),
        )
        .await
        .expect("bind linear_mcp");

    // 2. Plant a fake OpenAI API key in a Bot Home file and verify `bot_v2.export_bundle` is blocked by SecretScanner.
    let leaked_rel = "collection/leaked-notes.md";
    fs::write(
        home_dir.join(leaked_rel),
        "Reference notes:\nOPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz0123456789ABCDEF\n",
    )
    .expect("plant secret in collection/leaked-notes.md");

    let dest_zip = harness._temp.path().join("portable-architect.dimo-bot.zip");
    let blocked_err = harness
        .exec(
            "bot_v2.export_bundle",
            json!({
                "botId": bot_id,
                "destZipPath": dest_zip.to_string_lossy()
            }),
        )
        .await
        .expect_err("export_bundle must be blocked when Home contains a secret");
    let err_msg = blocked_err.message.clone();
    assert!(
        err_msg.contains("collection/leaked-notes.md"),
        "SecretScanner rejection must name the offending file; got: {err_msg}"
    );
    assert!(
        err_msg.contains("line 2"),
        "SecretScanner rejection must name the offending line; got: {err_msg}"
    );
    assert!(
        !dest_zip.exists(),
        "blocked export must not leave a zip artifact behind"
    );

    // 3. Remove the secret and export `.dimo-bot.zip` cleanly.
    fs::write(
        home_dir.join(leaked_rel),
        "Reference notes:\nSanitized note with zero secrets.\n",
    )
    .expect("clean secret from collection/leaked-notes.md");

    let exported = harness
        .exec(
            "bot_v2.export_bundle",
            json!({
                "botId": bot_id,
                "destZipPath": dest_zip.to_string_lossy()
            }),
        )
        .await
        .expect("clean export_bundle succeeds");
    assert!(dest_zip.is_file(), "exported .dimo-bot.zip must exist");
    assert!(exported["fileCount"].as_u64().unwrap_or(0) >= 5);

    // 4. Import `.dimo-bot.zip` into a clean Bot Home on a fresh Host via `bot_v2.import_bundle`.
    let target_harness = E2eHarness::boot(Arc::new(InMemoryWorkerExecutionAdapter::new())).await;
    let imported = target_harness
        .exec(
            "bot_v2.import_bundle",
            json!({
                "archivePath": dest_zip.to_string_lossy(),
                "overrideSlug": "portable-architect-imported",
                "overrideName": "Portable Architect Imported"
            }),
        )
        .await
        .expect("bot_v2.import_bundle succeeds");

    let imported_id = imported["id"].as_str().expect("imported bot id");
    assert_ne!(imported_id, bot_id);
    assert_eq!(imported["slug"], "portable-architect-imported");
    assert_eq!(imported["name"], "Portable Architect Imported");

    let imported_home = PathBuf::from(imported["homePath"].as_str().expect("imported homePath"));
    assert_ne!(imported_home, home_dir);

    // Verify manifest, SOUL.md, MEMORY.md, placeholder connectors, and regenerated Host-managed AGENTS.md / CLAUDE.md.
    let imported_manifest: Value = serde_json::from_str(
        &fs::read_to_string(imported_home.join(BOT_MANIFEST_FILE)).expect("read imported bot.json"),
    )
    .expect("parse imported bot.json");
    assert_eq!(imported_manifest["id"], imported_id);
    assert_eq!(imported_manifest["slug"], "portable-architect-imported");

    assert_eq!(
        fs::read_to_string(imported_home.join(SOUL_FILE)).expect("read imported SOUL.md"),
        custom_soul
    );
    assert_eq!(
        fs::read_to_string(imported_home.join(MEMORY_FILE)).expect("read imported MEMORY.md"),
        custom_memory
    );

    let imported_connectors_raw = fs::read_to_string(imported_home.join(CONNECTORS_FILE))
        .expect("read imported connectors.json");
    assert!(
        !imported_connectors_raw.contains("sk-proj-"),
        "imported connectors.json must never contain Vault secrets"
    );
    let imported_connectors: Value =
        serde_json::from_str(&imported_connectors_raw).expect("parse imported connectors.json");
    let bindings = imported_connectors["bindings"]
        .as_array()
        .expect("connectors bindings array");
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0]["bindingId"], "linear_mcp");
    assert!(
        bindings[0]["accountId"].is_null(),
        "exported/imported connector must strip host accountId into placeholder"
    );
    assert_eq!(bindings[0]["requiresRebind"], true);

    for bootstrap in [AGENTS_BOOTSTRAP_FILE, CLAUDE_BOOTSTRAP_FILE] {
        let text = fs::read_to_string(imported_home.join(bootstrap))
            .expect("read regenerated bootstrap file");
        assert!(
            text.contains("<!-- Managed by Dimo Host -->"),
            "{bootstrap} must contain Host-managed header"
        );
        assert!(
            text.contains("portable-architect-imported"),
            "{bootstrap} must be regenerated for imported Bot slug"
        );
    }

    // Sanity check: imported home is clean under SecretScanner.
    assert!(
        SecretScanner::scan_directory(&imported_home)
            .expect("scan imported home")
            .is_empty()
    );
}

// =============================================================================
// Scenario 6 (H2): Live Chat Ensure, Migration Status/Resolve, Group Charter,
// Worker Completion & Rate-Limit Bridge, BotHomeWatcher, Double-Option Clear,
// group_id-before-limit Filtering, and Delete Connector/Pulse Cleanup
// =============================================================================

struct UuidWorkerExecutionAdapter {
    inner: InMemoryWorkerExecutionAdapter,
}

impl UuidWorkerExecutionAdapter {
    fn new() -> Self {
        Self {
            inner: InMemoryWorkerExecutionAdapter::new(),
        }
    }
}

#[async_trait]
impl WorkerExecutionAdapter for UuidWorkerExecutionAdapter {
    async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
        let mut handle = self.inner.launch_worker(spec).await?;
        handle.conversation_id = Uuid::new_v4().to_string();
        Ok(handle)
    }

    async fn inspect_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
    ) -> BotResult<(Vec<String>, Option<Value>)> {
        self.inner
            .inspect_conversation(conversation_id, target_env_id)
            .await
    }

    async fn steer_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        instruction: &str,
    ) -> BotResult<()> {
        self.inner
            .steer_conversation(conversation_id, target_env_id, instruction)
            .await
    }

    async fn respond_pending_request(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        response: Value,
    ) -> BotResult<WorkerRespondOutcome> {
        self.inner
            .respond_pending_request(conversation_id, target_env_id, response)
            .await
    }

    async fn cancel_execution(
        &self,
        conversation_id: Option<&str>,
        delegation_run_id: Option<&str>,
        target_env_id: Option<&str>,
        reason: Option<&str>,
    ) -> BotResult<()> {
        self.inner
            .cancel_execution(conversation_id, delegation_run_id, target_env_id, reason)
            .await
    }

    async fn promote_to_user_thread(
        &self,
        conversation_id: &str,
        worktree_path: Option<&str>,
    ) -> BotResult<String> {
        self.inner
            .promote_to_user_thread(conversation_id, worktree_path)
            .await
    }

    async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
        self.inner.query_topology().await
    }
}

#[tokio::test]
async fn scenario_6_h2_live_chat_charter_migration_worker_bridge_watcher_and_cleanup() {
    let adapter = Arc::new(UuidWorkerExecutionAdapter::new());
    let harness = E2eHarness::boot(adapter).await;

    // 1. Fresh DB: migration_status reports no selection needed and zero counts.
    let mig_status = harness
        .exec("bot_v2.migration_status", json!({}))
        .await
        .expect("bot_v2.migration_status");
    assert_eq!(mig_status["needsConnectorInheritanceSelection"], false);
    assert_eq!(mig_status["migratedBotCount"], 0);
    assert_eq!(mig_status["migratedAccountCount"], 0);

    let resolved = harness
        .exec("bot_v2.migration_resolve", json!({}))
        .await
        .expect("bot_v2.migration_resolve");
    assert_eq!(resolved, json!(true));

    // 2. Create Bot A + verify idempotent bot_v2.chat_ensure rooted at home_path.
    let bot = harness
        .exec(
            "bot_v2.create",
            json!({
                "request": {
                    "name": "H2 Coordinator",
                    "slug": "h2-coordinator",
                    "defaultAgentId": "claude_code",
                    "defaultModel": "claude-sonnet-4-5"
                }
            }),
        )
        .await
        .expect("create bot");
    let bot_id = bot["id"].as_str().expect("bot id").to_string();
    let bot_home = PathBuf::from(bot["homePath"].as_str().expect("homePath"));

    let chat1 = harness
        .exec("bot_v2.chat_ensure", json!({ "botId": bot_id }))
        .await
        .expect("first bot_v2.chat_ensure");
    let chat2 = harness
        .exec("bot_v2.chat_ensure", json!({ "botId": bot_id }))
        .await
        .expect("second bot_v2.chat_ensure");
    assert_eq!(chat1["botId"], bot_id);
    assert_eq!(chat1["conversationId"], chat2["conversationId"]);
    assert_eq!(chat1["sessionId"], chat1["conversationId"]);
    let ensured_conv_uuid =
        Uuid::parse_str(chat1["conversationId"].as_str().expect("conv id")).expect("valid uuid");
    assert_ne!(ensured_conv_uuid, Uuid::nil());

    // 3. BotHomeWatcher live event emission on disk edit.
    let mut watcher_rx = harness.server.runtime().events().subscribe();
    let soul_path = bot_home.join(SOUL_FILE);
    fs::write(&soul_path, "# Updated Soul via Watcher\nBe sharp.\n").expect("write SOUL.md");
    let watched = timeout(Duration::from_secs(4), async {
        loop {
            if let Ok(evt) = watcher_rx.recv().await
                && evt.channel == BOT_V2_HOST_EVENT
                && let Ok(BotHostEvent::BotHomeFileChanged {
                    bot_id: ref bid,
                    ref relative_path,
                }) = serde_json::from_value::<BotHostEvent>(evt.payload)
                && bid == &bot_id
                && relative_path == SOUL_FILE
            {
                return true;
            }
        }
    })
    .await
    .expect("BotHomeWatcher must emit BotHomeFileChanged for SOUL.md");
    assert!(watched);

    // 4. GroupSpace charter_read (empty when absent) -> charter_write -> charter_read roundtrip.
    let group_detail = harness
        .exec(
            "group_v2.create",
            json!({
                "input": {
                    "name": "H2 Council",
                    "slug": "h2-council",
                    "governanceMode": "lead_coordinated",
                    "members": [{ "botId": bot_id, "role": "lead" }]
                }
            }),
        )
        .await
        .expect("create group");
    let group_id = group_detail["group"]["id"]
        .as_str()
        .expect("group id")
        .to_string();

    let empty_charter = harness
        .exec("group_v2.charter_read", json!({ "groupId": group_id }))
        .await
        .expect("charter_read before write");
    assert!(
        empty_charter["path"]
            .as_str()
            .expect("charter path")
            .ends_with("GROUP.md")
    );

    let charter_text = "# H2 Council Charter\nShip zero regressions.\n";
    let written_charter = harness
        .exec(
            "group_v2.charter_write",
            json!({ "groupId": group_id, "content": charter_text }),
        )
        .await
        .expect("charter_write");
    assert_eq!(written_charter["content"], charter_text);

    let reread_charter = harness
        .exec("group_v2.charter_read", json!({ "groupId": group_id }))
        .await
        .expect("charter_read after write");
    assert_eq!(reread_charter["content"], charter_text);

    // 5. Double-option null clearing on bot_v2.item_update and bot_v2.automation_update.
    let item = harness
        .exec(
            "bot_v2.item_create",
            json!({
                "request": {
                    "botId": bot_id,
                    "groupId": group_id,
                    "title": "H2 Null Clearing Item",
                    "summary": "Initial summary",
                    "sourceKind": "user"
                }
            }),
        )
        .await
        .expect("create item");
    let item_id = item["id"].as_str().expect("item id").to_string();
    let v1 = item["version"].as_i64().expect("version");

    let set_reason = harness
        .exec(
            "bot_v2.item_update",
            json!({
                "request": {
                    "itemId": item_id,
                    "expectedVersion": v1,
                    "status": "needs_you",
                    "needsYouReason": "Approve prod rollout"
                }
            }),
        )
        .await
        .expect("set needsYouReason");
    assert_eq!(set_reason["needsYouReason"], "Approve prod rollout");
    let v2 = set_reason["version"].as_i64().expect("version 2");

    let cleared_reason = harness
        .exec(
            "bot_v2.item_update",
            json!({
                "request": {
                    "itemId": item_id,
                    "expectedVersion": v2,
                    "status": "open",
                    "needsYouReason": null
                }
            }),
        )
        .await
        .expect("clear needsYouReason with explicit JSON null");
    assert!(
        cleared_reason["needsYouReason"].is_null(),
        "explicit JSON null must clear needsYouReason; got {:?}",
        cleared_reason["needsYouReason"]
    );

    let updated_auto = harness
        .exec(
            "bot_v2.automation_update",
            json!({
                "botId": bot_id,
                "automationId": "memory-tidy-up",
                "schedule": "0 4 * * *",
                "modelId": "claude-haiku-4-5"
            }),
        )
        .await
        .expect("set automation schedule/model");
    assert_eq!(updated_auto["schedule"], "0 4 * * *");
    assert_eq!(updated_auto["modelId"], "claude-haiku-4-5");

    let cleared_auto = harness
        .exec(
            "bot_v2.automation_update",
            json!({
                "botId": bot_id,
                "automationId": "memory-tidy-up",
                "schedule": null,
                "modelId": null
            }),
        )
        .await
        .expect("clear automation schedule/model with null");
    assert!(cleared_auto["schedule"].is_null());
    assert!(cleared_auto["modelId"].is_null());

    // 6. bot_v2.items_list applies groupId filter BEFORE limit.
    for idx in 0..3 {
        harness
            .exec(
                "bot_v2.item_create",
                json!({
                    "request": {
                        "botId": bot_id,
                        "title": format!("Non-group item {idx}"),
                        "sourceKind": "user"
                    }
                }),
            )
            .await
            .expect("create non-group item");
    }
    let filtered_items = harness
        .exec(
            "bot_v2.items_list",
            json!({
                "botId": bot_id,
                "groupId": group_id,
                "limit": 1
            }),
        )
        .await
        .expect("list items filtered by groupId with limit=1");
    let listed = filtered_items["items"].as_array().expect("items array");
    assert_eq!(
        listed.len(),
        1,
        "groupId filtering must happen before limit truncation"
    );
    assert_eq!(listed[0]["id"], item_id);

    // 7. Worker completion & rate-limit bridge via HostEventBus.
    let worker = harness
        .exec(
            "bot_v2.worker_dispatch",
            json!({
                "request": {
                    "botId": bot_id,
                    "itemId": item_id,
                    "prompt": "Run H2 bridge verification",
                    "agentId": "claude_code",
                    "worktreeStrategy": "new_worktree"
                }
            }),
        )
        .await
        .expect("dispatch worker");
    let worker_id = worker["id"].as_str().expect("worker id").to_string();
    let worker_conv_id = worker["conversationId"]
        .as_str()
        .expect("worker conversationId")
        .to_string();
    let worker_conv_uuid = Uuid::parse_str(&worker_conv_id).expect("worker conv uuid");

    // 7a. Emit rate-limit event -> worker transitions to usage_limit_paused.
    let reset_at =
        (Utc::now() + chrono::Duration::minutes(10)).to_rfc3339_opts(SecondsFormat::Secs, true);
    harness.server.runtime().events().emit(
        format!("conversation-rate-limit:{worker_conv_id}"),
        json!({
            "conversationId": worker_conv_uuid,
            "kind": "rate_limited",
            "rateLimit": {
                "sessionId": worker_conv_uuid,
                "engineId": "claude_code",
                "resetAt": reset_at,
                "autoResume": true
            }
        }),
    );

    let paused = timeout(Duration::from_secs(3), async {
        loop {
            let snap = harness
                .exec("bot_v2.worker_inspect", json!({ "workerRunId": worker_id }))
                .await
                .expect("inspect worker");
            if snap["worker"]["status"] == "usage_limit_paused" {
                return snap;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("worker bridge must transition worker to usage_limit_paused");
    assert_eq!(paused["worker"]["status"], "usage_limit_paused");

    // 7b. Emit conversation-after-turn completed -> worker transitions to completed AND parent item to done!
    harness.server.runtime().events().emit(
        "conversation-after-turn",
        json!({
            "conversationId": worker_conv_uuid,
            "turnId": Uuid::new_v4(),
            "status": "completed",
            "stopReason": "all checks green"
        }),
    );

    let settled_item = timeout(Duration::from_secs(3), async {
        loop {
            let snap = harness
                .exec("bot_v2.worker_inspect", json!({ "workerRunId": worker_id }))
                .await
                .expect("inspect settled worker");
            if snap["worker"]["status"] == "completed" {
                let item_now = harness
                    .server
                    .bots()
                    .items
                    .get_item(&item_id)
                    .await
                    .expect("get parent item");
                if item_now.status == api_types::bot_v2::BotItemStatus::Done {
                    return item_now;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("worker completion bridge must transition worker to completed and parent item to done");
    assert_eq!(settled_item.status, api_types::bot_v2::BotItemStatus::Done);

    // 8. Delete Bot & Delete Group clean up polymorphic bot_connector_bindings.
    let acct = harness
        .exec(
            "bot_v2.connector_account_save",
            json!({
                "input": {
                    "provider": "github",
                    "label": "H2 Cleanup Acct",
                    "authKind": "api_key",
                    "secretValue": "ghp_cleanup_secret_1234567890"
                }
            }),
        )
        .await
        .expect("save connector account");
    let acct_id = acct["id"].as_str().expect("account id").to_string();

    harness
        .exec(
            "bot_v2.connector_binding_upsert",
            json!({
                "input": {
                    "ownerKind": "bot",
                    "ownerId": bot_id,
                    "bindingId": "gh_bot",
                    "connectorKind": "mcp_server",
                    "accountId": acct_id,
                    "configJson": { "endpoint": "https://example.invalid/mcp" },
                    "enabled": true
                }
            }),
        )
        .await
        .expect("bind connector to bot");
    harness
        .exec(
            "bot_v2.connector_binding_upsert",
            json!({
                "input": {
                    "ownerKind": "group",
                    "ownerId": group_id,
                    "bindingId": "gh_group",
                    "connectorKind": "mcp_server",
                    "accountId": acct_id,
                    "configJson": { "endpoint": "https://example.invalid/mcp" },
                    "enabled": true
                }
            }),
        )
        .await
        .expect("bind connector to group");

    let group_deleted = harness
        .exec(
            "group_v2.delete",
            json!({ "groupId": group_id, "deleteHomeDir": true }),
        )
        .await
        .expect("delete group");
    assert_eq!(group_deleted, json!(true));
    let remaining_group_bindings = harness
        .exec(
            "bot_v2.connector_bindings_list",
            json!({ "ownerKind": "group", "ownerId": group_id }),
        )
        .await
        .expect("list group bindings after delete");
    assert_eq!(
        remaining_group_bindings.as_array().expect("bindings").len(),
        0,
        "group_v2.delete must clean up polymorphic connector bindings"
    );

    let bot_deleted = harness
        .exec(
            "bot_v2.delete",
            json!({ "botId": bot_id, "deleteHomeDir": true }),
        )
        .await
        .expect("delete bot");
    assert_eq!(bot_deleted, json!(true));
    let remaining_bot_bindings = harness
        .exec(
            "bot_v2.connector_bindings_list",
            json!({ "ownerKind": "bot", "ownerId": bot_id }),
        )
        .await
        .expect("list bot bindings after delete");
    assert_eq!(
        remaining_bot_bindings.as_array().expect("bindings").len(),
        0,
        "bot_v2.delete must clean up polymorphic connector bindings"
    );
}
