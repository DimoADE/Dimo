use std::str::FromStr;

use api_types::bot_v2::{
    BotItemStatus, BotRecord, BotWorkerStatus, CreateBotRequest, WorkspaceTopologyAgent,
    WorkspaceTopologyHost, WorkspaceTopologyProject, WorkspaceTopologySnapshot,
};
use bots::{
    connectors::{
        DefaultBotConnectorService, SaveConnectorAccountInput, UpsertConnectorBindingInput,
    },
    home::FsBotHomeService,
    items::{
        DefaultBotWorkerOrchestrator, InMemoryWorkerExecutionAdapter, SqliteBotItemService,
        WorkerRespondOutcome,
    },
    memory::{DefaultBotMemoryService, UNTRUSTED_MEMORY_CLOSE_TAG, UNTRUSTED_MEMORY_OPEN_TAG},
};
use db::models::bot_v2::ensure_bot_v2_schema;
use services::vault::MemoryVault;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::TempDir;

use super::*;
use crate::product_mcp::{
    bot_coordinator_scopes, bot_coordinator_token_permissions, bot_worker_scopes,
    bot_worker_token_permissions,
};

pub(crate) struct TestFixture {
    pub(crate) _tmp: TempDir,
    pub(crate) ctx: BotMcpToolsContext,
    pub(crate) adapter: Arc<InMemoryWorkerExecutionAdapter>,
    pub(crate) bot_a: BotRecord,
    pub(crate) bot_b: BotRecord,
    pub(crate) offers: Arc<std::sync::Mutex<Vec<BotConnectorOffer>>>,
}

pub(crate) async fn setup_fixture() -> TestFixture {
    let tmp = TempDir::new().expect("tempdir");
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool: SqlitePool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory sqlite");
    ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");

    let homes = Arc::new(FsBotHomeService::new(pool.clone(), tmp.path().join("bots")));
    let bot_a = homes
        .create_bot(CreateBotRequest {
            name: "Alpha Bot".into(),
            slug: Some("alpha-bot".into()),
            default_agent_id: Some("claude_code".into()),
            default_model: Some("claude-sonnet-4-5".into()),
            soul_markdown: Some("# Alpha Soul\nCoordinate carefully.\n".into()),
            memory_markdown: Some(
                "# Memory\n- Always verify tests before merge\n- [2026-11-29] Auth lives in crates/server\n"
                    .into(),
            ),
            ..Default::default()
        })
        .await
        .expect("create bot_a");
    let bot_b = homes
        .create_bot(CreateBotRequest {
            name: "Beta Bot".into(),
            slug: Some("beta-bot".into()),
            default_agent_id: Some("codex".into()),
            default_model: None,
            soul_markdown: Some("# Beta Soul\nSecret beta notes.\n".into()),
            memory_markdown: Some("# Memory\n- Beta private rule\n".into()),
            ..Default::default()
        })
        .await
        .expect("create bot_b");

    let item_service = Arc::new(SqliteBotItemService::new(pool.clone()));
    let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
    adapter.set_topology(WorkspaceTopologySnapshot {
        generated_at: "2026-11-30T00:00:00Z".into(),
        hosts: vec![
            WorkspaceTopologyHost {
                environment_id: "local".into(),
                label: "Local MacBook".into(),
                is_local: true,
                online: true,
            },
            WorkspaceTopologyHost {
                environment_id: "env-offline".into(),
                label: "Offline Box".into(),
                is_local: false,
                online: false,
            },
        ],
        projects: vec![WorkspaceTopologyProject {
            project_id: "proj-dimo".into(),
            name: "Dimo".into(),
            environment_id: "local".into(),
            root_path: Some("/workspace/dimo".into()),
            default_branch: Some("main".into()),
        }],
        agents: vec![
            WorkspaceTopologyAgent {
                agent_id: "claude_code".into(),
                display_name: "Claude Code".into(),
                available: true,
                default_model: Some("claude-sonnet-4-5".into()),
            },
            WorkspaceTopologyAgent {
                agent_id: "codex".into(),
                display_name: "Codex".into(),
                available: false,
                default_model: None,
            },
        ],
    });

    let workers = Arc::new(DefaultBotWorkerOrchestrator::new(
        item_service.clone(),
        adapter.clone(),
    ));
    let memory = Arc::new(DefaultBotMemoryService::with_noop_model(pool.clone()));
    let pulse_engine = Arc::new(pulse::PulseEngine::new(pool.clone()));
    let vault = Arc::new(MemoryVault::new());
    let connectors = Arc::new(DefaultBotConnectorService::new(pool, vault));

    // Seed connector accounts & one inheritable + one non-inheritable binding for bot_a.
    let gh_account = connectors
        .save_account(SaveConnectorAccountInput {
            id: None,
            provider: "github".into(),
            label: "Work GitHub".into(),
            auth_kind: api_types::bot_v2::ConnectorAuthKind::Oauth,
            status: ConnectorAccountStatus::Active,
            secret_payload: Some(json!({ "token": "ghp_supersecret1234567890abcd" })),
        })
        .await
        .expect("save github account");
    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: bot_a.id.clone(),
            binding_id: "github".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(gh_account.id.clone()),
            config_json: json!({ "endpoint": "https://api.github.example/mcp" }),
            allowed_tools: vec!["list_prs".into()],
            inheritable_by_workers: true,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind github");
    connectors
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: bot_a.id.clone(),
            binding_id: "private-crm".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": "https://crm.example/mcp" }),
            allowed_tools: vec!["read_deals".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind private-crm");

    let offers = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_offers = offers.clone();
    let ctx = BotMcpToolsContext::new(homes, item_service, workers, memory, connectors)
        .with_pulse_engine(pulse_engine)
        .with_offer_sink(Arc::new(move |offer| {
            sink_offers.lock().unwrap().push(offer);
        }));

    TestFixture {
        _tmp: tmp,
        ctx,
        adapter,
        bot_a,
        bot_b,
        offers,
    }
}

#[test]
fn exposes_all_18_bot_v2_tool_schemas_with_strict_definitions() {
    let schemas = bot_v2_tool_schemas();
    assert_eq!(schemas, delegation_proto::bot_v2_tool_schemas());
    assert_eq!(schemas.len(), 18);
    let names: Vec<&str> = schemas
        .iter()
        .map(|schema| schema["name"].as_str().expect("tool name"))
        .collect();
    assert_eq!(names, BOT_V2_TOOL_NAMES);

    for schema in &schemas {
        assert!(
            schema["description"]
                .as_str()
                .is_some_and(|d| !d.trim().is_empty())
        );
        assert_eq!(schema["inputSchema"]["type"], "object");
        assert_eq!(schema["inputSchema"]["additionalProperties"], false);
    }
    let connector_offer = schemas
        .iter()
        .find(|s| s["name"] == "connector_offer")
        .expect("connector_offer schema");
    assert_eq!(
        connector_offer["inputSchema"]["properties"]["connector_kind"]["enum"],
        json!(["mcp_server", "im_channel", "pulse_source"])
    );
    for ro in BOT_V2_READ_ONLY_TOOLS {
        let schema = schemas.iter().find(|s| s["name"] == *ro).expect("ro tool");
        assert_eq!(schema["annotations"]["readOnlyHint"], true, "{ro}");
    }
}

#[tokio::test]
async fn item_lifecycle_and_worker_dispatch_batch_inspect_steer_respond_cancel() {
    let fx = setup_fixture().await;
    let claims = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
    let perms = bot_coordinator_token_permissions();
    let scopes = bot_coordinator_scopes();

    // 1. bot_item_create
    let created = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "bot_item_create",
        json!({
            "title": "Fix auth regression",
            "summary": "Check token refresh path and add tests",
            "priority": "high"
        }),
    )
    .await
    .expect("create item");
    let item_id = created["item"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["item"]["version"], 1);
    assert_eq!(created["item"]["status"], "open");

    // 2. bot_item_update with optimistic lock
    let updated = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "bot_item_update",
        json!({
            "item_id": item_id,
            "expected_version": 1,
            "status": "working",
            "summary": "Updated brief"
        }),
    )
    .await
    .expect("update item");
    assert_eq!(updated["item"]["version"], 2);
    assert_eq!(updated["item"]["status"], "working");

    // Stale expected_version fails with Conflict
    let conflict = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "bot_item_update",
        json!({
            "item_id": item_id,
            "expected_version": 1,
            "title": "Stale"
        }),
    )
    .await
    .expect_err("stale version must conflict");
    assert_eq!(conflict.code(), "conflict");

    // 3. bot_item_list
    let listed = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "bot_item_list",
        json!({ "status": "working" }),
    )
    .await
    .expect("list items");
    assert_eq!(listed["count"], 1);

    // 4. worker_dispatch with inheritable connector grant
    let dispatched = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "worker_dispatch",
        json!({
            "item_id": item_id,
            "prompt": "Fix refresh logic",
            "role_label": "Backend",
            "host": "local",
            "project": "proj-dimo",
            "worktree": "new_worktree",
            "agent_id": "claude_code",
            "connector_grants": ["github"]
        }),
    )
    .await
    .expect("dispatch worker");
    let worker_id = dispatched["worker"]["id"].as_str().unwrap().to_string();
    assert_eq!(dispatched["worker"]["status"], "running");

    // Non-inheritable connector grant is rejected
    let denied_grant = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "worker_dispatch",
        json!({
            "item_id": item_id,
            "prompt": "Read CRM",
            "connector_grants": ["private-crm"]
        }),
    )
    .await
    .expect_err("non-inheritable connector grant must fail");
    assert_eq!(denied_grant.code(), "forbidden");

    // 5. worker_batch_dispatch
    let batch = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "worker_batch_dispatch",
        json!({
            "workers": [
                { "item_id": item_id, "prompt": "Write unit tests", "role_label": "Tests" },
                { "item_id": item_id, "prompt": "Audit docs", "role_label": "Docs" }
            ]
        }),
    )
    .await
    .expect("batch dispatch");
    assert_eq!(batch["count"], 2);

    // 6. worker_inspect
    let inspected = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "worker_inspect",
        json!({ "worker_run_id": worker_id }),
    )
    .await
    .expect("inspect worker");
    assert_eq!(inspected["worker"]["id"], worker_id);

    // 7. worker_steer
    let steered = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "worker_steer",
        json!({
            "worker_run_id": worker_id,
            "instruction": "Also cover clock skew edge case"
        }),
    )
    .await
    .expect("steer worker");
    assert_eq!(steered["worker"]["status"], "running");

    // 8. worker_respond (escalation path)
    let worker_conv_id = dispatched["worker"]["conversationId"]
        .as_str()
        .expect("worker conversationId")
        .to_string();
    fx.adapter.enqueue_respond_outcome(
        worker_conv_id,
        WorkerRespondOutcome::EscalateToHuman {
            reason: "Needs human approval to push force".into(),
            payload: Some(json!({ "command": "git push --force" })),
        },
    );
    let responded = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "worker_respond",
        json!({
            "worker_run_id": worker_id,
            "response": { "decision": "approve" }
        }),
    )
    .await
    .expect("respond worker");
    assert_eq!(
        responded["worker"]["status"],
        BotWorkerStatus::WaitingForInput.as_str()
    );
    let escalated_item = fx.ctx.items.get_item(&item_id).await.unwrap();
    assert_eq!(escalated_item.status, BotItemStatus::NeedsYou);

    // 9. worker_cancel
    let cancelled = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "worker_cancel",
        json!({
            "worker_run_id": worker_id,
            "reason": "superseded"
        }),
    )
    .await
    .expect("cancel worker");
    assert_eq!(
        cancelled["worker"]["status"],
        BotWorkerStatus::Cancelled.as_str()
    );
}

#[tokio::test]
async fn workspace_topology_connector_offer_and_memory_tools() {
    let fx = setup_fixture().await;
    let claims = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
    let perms = bot_coordinator_token_permissions();
    let scopes = bot_coordinator_scopes();

    // 1. workspace_topology filtering
    let topo = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "workspace_topology",
        json!({ "include_offline_hosts": false, "include_unavailable_agents": false }),
    )
    .await
    .expect("workspace_topology");
    assert_eq!(topo["topology"]["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(topo["topology"]["agents"].as_array().unwrap().len(), 1);
    assert_eq!(topo["topology"]["projects"].as_array().unwrap().len(), 1);

    // 2. connector_offer emits inline UI offer card without exposing secrets
    let offer_res = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "connector_offer",
        json!({
            "provider": "linear",
            "connector_kind": "mcp_server",
            "reason": "Track issue state transitions",
            "suggested_allowed_tools": ["list_issues", "update_issue"],
            "inheritable_by_workers": true
        }),
    )
    .await
    .expect("connector_offer");
    assert_eq!(offer_res["emitted"], true);
    assert_eq!(offer_res["guidedWizard"], true);
    assert_eq!(offer_res["alreadyBound"], false);
    assert_eq!(offer_res["offer"]["suggestedBindingId"], "linear");
    assert_eq!(
        offer_res["offerRecord"]["suggestedConfig"]["guidedWizard"],
        true
    );
    assert_eq!(
        offer_res["offerRecord"]["suggestedConfig"]["provider"],
        "linear"
    );
    assert!(
        offer_res["message"]
            .as_str()
            .unwrap_or_default()
            .contains("service offer card")
    );
    assert_eq!(fx.offers.lock().unwrap().len(), 1);

    let google_offer = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "connector_offer",
        json!({
            "provider": "google",
            "connector_kind": "mcp_server",
            "reason": "Connect Gmail and Calendar"
        }),
    )
    .await
    .expect("google connector_offer");
    assert_eq!(google_offer["emitted"], true);
    assert_eq!(google_offer["guidedWizard"], true);
    assert_eq!(google_offer["offerRecord"]["name"], "Google");
    assert_eq!(
        google_offer["offerRecord"]["suggestedConfig"]["provider"],
        "google"
    );
    assert_eq!(fx.offers.lock().unwrap().len(), 2);

    // 3. memory_read respects prompt-injection data fence
    let read = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_read",
        json!({ "target": "memory" }),
    )
    .await
    .expect("memory_read");
    let content = read["content"].as_str().unwrap();
    assert!(content.starts_with(UNTRUSTED_MEMORY_OPEN_TAG));
    assert!(content.ends_with(UNTRUSTED_MEMORY_CLOSE_TAG));
    assert!(content.contains("Auth lives in crates/server"));

    // 4. memory_write rejects secrets
    let secret_err = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "memory",
            "op": "add",
            "content": "token: ghp_1234567890abcdefghij123456"
        }),
    )
    .await
    .expect_err("secret write must be rejected");
    assert_eq!(secret_err.code(), "guard_rejected");

    // 5. memory_write add -> remove -> Re-add Guard blocks re-insertion!
    call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "memory",
            "op": "add",
            "content": "Staging cluster is eu-west-2"
        }),
    )
    .await
    .expect("memory add");

    call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "memory",
            "op": "remove",
            "match_text": "Staging cluster is eu-west-2",
            "reason": "cluster retired"
        }),
    )
    .await
    .expect("memory remove");

    let readd_err = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "memory",
            "op": "add",
            "content": "staging cluster is eu-west-2"
        }),
    )
    .await
    .expect_err("14-day Re-add Guard must block re-adding deleted fact");
    assert_eq!(readd_err.code(), "guard_rejected");

    // 6. memory_write topic + memory_search across MEMORY.md & topics
    call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "topic",
            "topic": "release-checklist",
            "content": "# Release Checklist\n- Verify SQLx offline cache before tagging"
        }),
    )
    .await
    .expect("topic write");

    let search = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_search",
        json!({ "query": "SQLx offline" }),
    )
    .await
    .expect("memory_search");
    assert_eq!(search["count"], 1);
    let hit_line = search["hits"][0]["line"].as_str().unwrap();
    assert!(hit_line.contains(UNTRUSTED_MEMORY_OPEN_TAG));
    assert!(hit_line.contains("SQLx offline"));
}

#[tokio::test]
async fn enforces_cross_bot_isolation_and_worker_role_restrictions() {
    let fx = setup_fixture().await;
    let coord_a = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
    let coord_b = BotMcpCallerClaims::coordinator(&fx.bot_b.id);
    let coord_perms = bot_coordinator_token_permissions();
    let coord_scopes = bot_coordinator_scopes();

    // Bot A creates an item and dispatches a worker.
    let item_a = call_bot_v2_tool(
        &fx.ctx,
        &coord_a,
        &coord_perms,
        &coord_scopes,
        "bot_item_create",
        json!({ "title": "Bot A confidential task" }),
    )
    .await
    .expect("create item A");
    let item_a_id = item_a["item"]["id"].as_str().unwrap().to_string();

    let worker_a = call_bot_v2_tool(
        &fx.ctx,
        &coord_a,
        &coord_perms,
        &coord_scopes,
        "worker_dispatch",
        json!({ "item_id": item_a_id, "prompt": "Work on A" }),
    )
    .await
    .expect("dispatch worker A");
    let worker_a_id = worker_a["worker"]["id"].as_str().unwrap().to_string();

    // Cross-bot attacks by Bot B MUST ALL FAIL with Forbidden:
    let err = call_bot_v2_tool(
        &fx.ctx,
        &coord_b,
        &coord_perms,
        &coord_scopes,
        "bot_item_list",
        json!({ "bot_id": fx.bot_a.id }),
    )
    .await
    .expect_err("Bot B cannot list Bot A's items");
    assert_eq!(err.code(), "forbidden");

    let err = call_bot_v2_tool(
        &fx.ctx,
        &coord_b,
        &coord_perms,
        &coord_scopes,
        "bot_item_update",
        json!({ "item_id": item_a_id, "expected_version": 1, "title": "Hijacked" }),
    )
    .await
    .expect_err("Bot B cannot mutate Bot A's item");
    assert_eq!(err.code(), "forbidden");

    let err = call_bot_v2_tool(
        &fx.ctx,
        &coord_b,
        &coord_perms,
        &coord_scopes,
        "worker_dispatch",
        json!({ "item_id": item_a_id, "prompt": "Hijack worker" }),
    )
    .await
    .expect_err("Bot B cannot dispatch worker on Bot A's item");
    assert_eq!(err.code(), "forbidden");

    for tool in [
        "worker_inspect",
        "worker_steer",
        "worker_cancel",
        "worker_respond",
    ] {
        let args = match tool {
            "worker_steer" => json!({ "worker_run_id": worker_a_id, "instruction": "evil" }),
            "worker_respond" => json!({ "worker_run_id": worker_a_id, "response": "approve" }),
            _ => json!({ "worker_run_id": worker_a_id }),
        };
        let err = call_bot_v2_tool(&fx.ctx, &coord_b, &coord_perms, &coord_scopes, tool, args)
            .await
            .expect_err("Bot B cannot touch Bot A's worker");
        assert_eq!(err.code(), "forbidden", "tool={tool}");
    }

    let err = call_bot_v2_tool(
        &fx.ctx,
        &coord_b,
        &coord_perms,
        &coord_scopes,
        "memory_read",
        json!({ "bot_id": fx.bot_a.id }),
    )
    .await
    .expect_err("Bot B cannot read Bot A's memory");
    assert_eq!(err.code(), "forbidden");

    // Worker role restrictions:
    let worker_claims =
        BotMcpCallerClaims::worker(&fx.bot_a.id, &worker_a_id, vec!["github".into()]);
    let worker_perms = bot_worker_token_permissions();
    let worker_scopes = bot_worker_scopes();

    for denied_tool in [
        "bot_item_create",
        "bot_item_update",
        "worker_dispatch",
        "worker_batch_dispatch",
        "worker_steer",
        "worker_cancel",
        "worker_respond",
        "connector_offer",
        "memory_write",
    ] {
        let err = call_bot_v2_tool(
            &fx.ctx,
            &worker_claims,
            &worker_perms,
            &worker_scopes,
            denied_tool,
            json!({}),
        )
        .await
        .expect_err("BotWorker must be denied coordinator-only tools");
        assert_eq!(err.code(), "forbidden", "denied_tool={denied_tool}");
    }

    // Worker CAN inspect itself, read topology, and read/search own Bot's memory:
    let self_inspect = call_bot_v2_tool(
        &fx.ctx,
        &worker_claims,
        &worker_perms,
        &worker_scopes,
        "worker_inspect",
        json!({ "worker_run_id": worker_a_id }),
    )
    .await
    .expect("worker can self-inspect");
    assert_eq!(self_inspect["worker"]["id"], worker_a_id);

    let other_inspect = call_bot_v2_tool(
        &fx.ctx,
        &worker_claims,
        &worker_perms,
        &worker_scopes,
        "worker_inspect",
        json!({ "worker_run_id": "some-other-worker" }),
    )
    .await
    .expect_err("worker cannot inspect another worker");
    assert_eq!(other_inspect.code(), "forbidden");

    let worker_mem = call_bot_v2_tool(
        &fx.ctx,
        &worker_claims,
        &worker_perms,
        &worker_scopes,
        "memory_read",
        json!({ "target": "memory" }),
    )
    .await
    .expect("worker can read own bot memory");
    assert!(
        worker_mem["content"]
            .as_str()
            .unwrap()
            .contains(UNTRUSTED_MEMORY_OPEN_TAG)
    );
}

#[tokio::test]
async fn memory_write_topic_remove_deletes_lines_and_files_and_serializes_concurrent_writes() {
    let fx = setup_fixture().await;
    let claims = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
    let perms = bot_coordinator_token_permissions();
    let scopes = bot_coordinator_scopes();

    // 1. Create a topic file with two entries.
    call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "topic",
            "op": "add",
            "topic": "deploy-notes",
            "content": "# Deploy Notes\n- Keep canary at 10%\n- Obsolete staging flag"
        }),
    )
    .await
    .expect("create topic");

    // 2. Remove a single matching line from topic.
    let line_rm = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "topic",
            "op": "remove",
            "topic": "deploy-notes",
            "match_text": "Obsolete staging flag"
        }),
    )
    .await
    .expect("remove line from topic");
    assert_eq!(line_rm["removed"], true);
    assert_eq!(line_rm["deletedFile"], false);

    let after_line_rm = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_read",
        json!({ "target": "topic", "topic": "deploy-notes", "fenced": false }),
    )
    .await
    .expect("read topic after line removal");
    let text = after_line_rm["content"].as_str().unwrap();
    assert!(text.contains("Keep canary at 10%"));
    assert!(!text.contains("Obsolete staging flag"));

    // 3. Remove entire topic file when match_text is omitted.
    let file_rm = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_write",
        json!({
            "target": "topic",
            "op": "remove",
            "topic": "deploy-notes"
        }),
    )
    .await
    .expect("delete entire topic file");
    assert_eq!(file_rm["removed"], true);
    assert_eq!(file_rm["deletedFile"], true);

    let missing = call_bot_v2_tool(
        &fx.ctx,
        &claims,
        &perms,
        &scopes,
        "memory_read",
        json!({ "target": "topic", "topic": "deploy-notes" }),
    )
    .await
    .expect_err("deleted topic should not be readable");
    assert_eq!(missing.code(), "not_found");

    // 4. Concurrent memory_write calls on the same bot must not lose updates.
    let mut handles = Vec::new();
    for idx in 0..8 {
        let ctx = fx.ctx.clone();
        let claims = claims.clone();
        let scopes = scopes.clone();
        handles.push(tokio::spawn(async move {
            call_bot_v2_tool(
                &ctx,
                &claims,
                &perms,
                &scopes,
                "memory_write",
                json!({
                    "target": "memory",
                    "op": "add",
                    "dated": false,
                    "content": format!("Concurrent fact #{idx}")
                }),
            )
            .await
            .expect("concurrent write should succeed")
        }));
    }
    for handle in handles {
        handle.await.expect("join handle");
    }

    let snapshot = fx
        .ctx
        .memory
        .get_memory_snapshot(&fx.bot_a.id)
        .await
        .expect("read final memory snapshot");
    for idx in 0..8 {
        assert!(
            snapshot
                .memory_markdown
                .contains(&format!("Concurrent fact #{idx}")),
            "lost concurrent memory_write entry #{idx}"
        );
    }
}

#[tokio::test]
async fn bot_automation_lifecycle_enables_promotes_drafts_and_isolates_bots() {
    let fx = setup_fixture().await;
    let claims_a = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
    let claims_b = BotMcpCallerClaims::coordinator(&fx.bot_b.id);
    let worker_a = BotMcpCallerClaims::worker(&fx.bot_a.id, "worker-auto-1", Vec::new());
    let coord_perms = bot_coordinator_token_permissions();
    let coord_scopes = bot_coordinator_scopes();
    let worker_perms = bot_worker_token_permissions();
    let worker_scopes = bot_worker_scopes();

    // 1. Create and immediately enable a daily Asia/Shanghai cron automation.
    let created = call_bot_v2_tool(
        &fx.ctx,
        &claims_a,
        &coord_perms,
        &coord_scopes,
        "bot_automation_upsert",
        json!({
            "name": "Gmail 每日晨报",
            "description": "每天早上 8 点汇总过去 24 小时重要邮件",
            "trigger_kind": "cron",
            "cron": "0 8 * * *",
            "timezone": "Asia/Shanghai",
            "prompt": "读取过去 24 小时的 Gmail 邮件并输出重要邮件、待回复事项和截止时间。",
            "enabled": true
        }),
    )
    .await
    .expect("create daily cron automation");
    assert_eq!(created["builtin"], false);
    assert_eq!(created["automation"]["enabled"], true);
    assert_eq!(created["automation"]["draftOnly"], false);
    assert_eq!(created["automation"]["evalMode"], "auto");
    assert_eq!(created["automation"]["triggerKind"], "cron");
    assert!(
        created["automation"]["nextFireAt"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "enabled cron rule should schedule nextFireAt"
    );
    let rule_id = created["automation"]["id"]
        .as_str()
        .expect("rule id")
        .to_string();

    // 2. List automations for bot_a sees the new rule and built-ins; bot_b does not.
    let list_a = call_bot_v2_tool(
        &fx.ctx,
        &claims_a,
        &coord_perms,
        &coord_scopes,
        "bot_automation_list",
        json!({}),
    )
    .await
    .expect("list bot_a automations");
    let custom_a = list_a["automations"].as_array().expect("automations array");
    assert_eq!(custom_a.len(), 1);
    assert_eq!(custom_a[0]["id"], rule_id);
    assert_eq!(custom_a[0]["enabled"], true);

    let list_b = call_bot_v2_tool(
        &fx.ctx,
        &claims_b,
        &coord_perms,
        &coord_scopes,
        "bot_automation_list",
        json!({}),
    )
    .await
    .expect("list bot_b automations");
    assert!(list_b["automations"].as_array().unwrap().is_empty());

    // 3. Pause then re-enable the automation.
    let paused = call_bot_v2_tool(
        &fx.ctx,
        &claims_a,
        &coord_perms,
        &coord_scopes,
        "bot_automation_upsert",
        json!({ "automation_id": rule_id, "enabled": false }),
    )
    .await
    .expect("pause automation");
    assert_eq!(paused["automation"]["enabled"], false);
    assert_eq!(paused["automation"]["evalMode"], "off");

    let resumed = call_bot_v2_tool(
        &fx.ctx,
        &claims_a,
        &coord_perms,
        &coord_scopes,
        "bot_automation_upsert",
        json!({ "automation_id": rule_id, "enabled": true }),
    )
    .await
    .expect("resume automation");
    assert_eq!(resumed["automation"]["enabled"], true);
    assert_eq!(resumed["automation"]["draftOnly"], false);
    assert_eq!(resumed["automation"]["evalMode"], "auto");

    // 4. Promote an existing draft-only Pulse rule owned by bot_a to enabled + live.
    let engine = fx.ctx.pulse_engine.as_ref().expect("pulse engine");
    let draft_spec = PulseRuleSpec {
        name: "Draft Briefing".into(),
        description: None,
        project_id: None,
        workspace_id: None,
        eval_mode: PulseEvalMode::Off,
        orchestrator: PresetOrchestratorKind::DirectReflex,
        filter: GateFilterAst {
            source_kinds: vec![EventSourceKind::TimeCron],
            event_types: vec!["time.cron.tick".into()],
            ..Default::default()
        },
        temporal: Some(PulseTemporalSpec::Cron {
            expression: "0 9 * * *".into(),
            timezone: "Asia/Shanghai".into(),
            weekdays_only: true,
            catch_up_once: false,
        }),
        debounce_ms: 0,
        claim_exclusive: false,
        targets: vec![PulseTargetSpec::Bot {
            member_id: fx.bot_a.id.clone(),
            conversation_scope: BotConversationScope::FixedPrimary,
            mailbox_policy: BotMailboxPolicy::FifoSerial,
            subscribe_thread: false,
            prompt_template: "Send briefing".into(),
            thread_id: None,
        }],
        callback: None,
        task_meta: None,
    };
    let draft_rule = engine
        .save_rule_with_draft(
            None,
            false,
            true,
            MandateOrigin::TrustedInternal,
            draft_spec,
            None,
            Utc::now(),
        )
        .await
        .expect("save draft rule");
    assert!(draft_rule.draft_only);
    assert!(!draft_rule.enabled);

    let promoted = call_bot_v2_tool(
        &fx.ctx,
        &claims_a,
        &coord_perms,
        &coord_scopes,
        "bot_automation_upsert",
        json!({ "automation_id": draft_rule.id, "enabled": true }),
    )
    .await
    .expect("promote draft rule");
    assert_eq!(promoted["automation"]["enabled"], true);
    assert_eq!(promoted["automation"]["draftOnly"], false);
    assert_eq!(promoted["automation"]["evalMode"], "auto");

    // 5. Update built-in `builtin:look-around` automation and sync to Pulse.
    let builtin_updated = call_bot_v2_tool(
        &fx.ctx,
        &claims_a,
        &coord_perms,
        &coord_scopes,
        "bot_automation_upsert",
        json!({
            "automation_id": "builtin:look-around",
            "enabled": true,
            "cron": "0 */2 * * *"
        }),
    )
    .await
    .expect("update builtin look-around");
    assert_eq!(builtin_updated["builtin"], true);
    assert_eq!(builtin_updated["automation"]["enabled"], true);

    // Built-in automations cannot be deleted.
    let builtin_del = call_bot_v2_tool(
        &fx.ctx,
        &claims_a,
        &coord_perms,
        &coord_scopes,
        "bot_automation_delete",
        json!({ "automation_id": "builtin:look-around" }),
    )
    .await
    .expect_err("builtin automation delete must fail");
    assert_eq!(builtin_del.code(), "invalid_input");

    // 6. Cross-bot isolation: bot_b cannot update or delete bot_a's automation.
    let cross_update = call_bot_v2_tool(
        &fx.ctx,
        &claims_b,
        &coord_perms,
        &coord_scopes,
        "bot_automation_upsert",
        json!({ "automation_id": rule_id, "enabled": false }),
    )
    .await
    .expect_err("bot_b must not mutate bot_a automation");
    assert_eq!(cross_update.code(), "forbidden");

    let cross_delete = call_bot_v2_tool(
        &fx.ctx,
        &claims_b,
        &coord_perms,
        &coord_scopes,
        "bot_automation_delete",
        json!({ "automation_id": rule_id }),
    )
    .await
    .expect_err("bot_b must not delete bot_a automation");
    assert_eq!(cross_delete.code(), "forbidden");

    // 7. Worker role is denied automation list/upsert/delete.
    for tool in [
        "bot_automation_list",
        "bot_automation_upsert",
        "bot_automation_delete",
    ] {
        let denied = call_bot_v2_tool(
            &fx.ctx,
            &worker_a,
            &worker_perms,
            &worker_scopes,
            tool,
            json!({}),
        )
        .await
        .expect_err("worker must be denied automation tools");
        assert_eq!(denied.code(), "forbidden", "{tool}");
    }

    // 8. Owner bot_a deletes its custom automation cleanly.
    let deleted = call_bot_v2_tool(
        &fx.ctx,
        &claims_a,
        &coord_perms,
        &coord_scopes,
        "bot_automation_delete",
        json!({ "automation_id": rule_id }),
    )
    .await
    .expect("delete custom automation");
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["automationId"], rule_id);
}
