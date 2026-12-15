use std::{collections::BTreeMap, sync::Arc};

use agents::{AgentId, LocalHistoryImportJobSnapshot};
use api_types::{AgentOperationEvent, AgentOperationReceipt, AgentOperationStatus};
use db::models::{
    agent_management::NewInstallationOperation, surface_host_store::SurfaceHostStore,
};
use serde_json::json;
use uuid::Uuid;

use super::{
    WeixinCheckArgs,
    agent_management::AgentInstallVersionArgs,
    agent_runtime::AgentSessionDefaultsView,
    host_instance_id,
    local_history::{HistoryImportJobGuard, local_history_job},
    operations::cancel_host_agent_operation,
    plugin_commands::{
        PluginContributionsArgs, PluginInstallArgs, PluginPathArgs, PluginRollbackArgs,
        catalog_listing_to_marketplace_listing,
    },
    recover_interrupted_agent_operations,
};
use crate::domains::parse;

async fn migrated_agent_store() -> SurfaceHostStore {
    SurfaceHostStore::in_memory_migrated_for_tests()
        .await
        .expect("in-memory sqlite")
}

async fn seed_installed_codex(store: &SurfaceHostStore, lock_id: &str) {
    store
        .seed_installed_codex_for_tests(lock_id)
        .await
        .expect("seed installed codex");
}

#[test]
fn session_defaults_view_uses_values_not_a_raw_map() {
    let view = AgentSessionDefaultsView {
        values: BTreeMap::from([("model".into(), json!("opus"))]),
        stale_ids: vec!["gone".into()],
    };
    let value = serde_json::to_value(view).expect("session defaults view");
    assert_eq!(value["values"]["model"], json!("opus"));
    assert_eq!(value["staleIds"], json!(["gone"]));
    assert!(value.get("model").is_none());
}

#[test]
fn install_version_args_read_component_versions() {
    let args: AgentInstallVersionArgs = serde_json::from_value(json!({
        "agentId": "codex",
        "acpVersion": "1.2.3",
        "runtimeVersion": "0.4.0"
    }))
    .expect("install args");
    assert_eq!(args.agent_id.as_str(), "codex");
    assert_eq!(args.acp_version.as_deref(), Some("1.2.3"));
    assert_eq!(args.runtime_version.as_deref(), Some("0.4.0"));
}

#[test]
fn plugin_path_args_still_require_a_filesystem_path() {
    let parsed = serde_json::from_value::<PluginPathArgs>(json!({
        "pluginId": "dimo.plugin-development",
        "allAgents": true,
        "agents": []
    }));
    let error = match parsed {
        Err(error) => error,
        Ok(_) => panic!("legacy path args must not accept the enable payload"),
    };
    assert!(error.to_string().contains("path"));
}

#[tokio::test]
async fn recover_interrupted_agent_operations_clears_legacy_host_update_row() {
    let store = migrated_agent_store().await;
    let lock_id = Uuid::new_v4().to_string();
    seed_installed_codex(&store, &lock_id).await;
    let op = store
        .enqueue_installation_operation(NewInstallationOperation {
            agent_id: AgentId::parse("codex").unwrap(),
            kind: "update".to_string(),
            frozen_plan_json: "{}".to_string(),
            host_instance_id: "host".to_string(),
            resource_claims: Vec::new(),
            staging_path: None,
        })
        .await
        .expect("enqueue");
    store
        .mark_installation_operation_running(op.id, "host")
        .await
        .expect("running");

    assert_ne!(host_instance_id(), "host");
    recover_interrupted_agent_operations(store.pool()).await;

    let persisted_op = store
        .find_installation_operation(op.id)
        .await
        .expect("find")
        .expect("exists");
    assert_eq!(persisted_op.status, "interrupted");
    let status = store
        .find_installation_status_snapshot("codex")
        .await
        .expect("installation row")
        .expect("codex installation exists");
    assert_eq!(status.lifecycle, "ready");
    assert_eq!(status.active_operation, None);
    assert_eq!(status.active_operation_id, None);
}

#[tokio::test]
async fn cancel_host_agent_operation_restores_ready_lifecycle_and_emits_typed_event() {
    let store = migrated_agent_store().await;
    let lock_id = Uuid::new_v4().to_string();
    seed_installed_codex(&store, &lock_id).await;
    let op = store
        .enqueue_installation_operation(NewInstallationOperation {
            agent_id: AgentId::parse("codex").unwrap(),
            kind: "update".to_string(),
            frozen_plan_json: "{}".to_string(),
            host_instance_id: host_instance_id().to_string(),
            resource_claims: Vec::new(),
            staging_path: None,
        })
        .await
        .expect("enqueue");
    store
        .mark_installation_operation_running(op.id, host_instance_id())
        .await
        .expect("running");

    let events = crate::host::events::HostEventBus::new();
    let mut rx = events.subscribe();

    let receipt_value = cancel_host_agent_operation(
        &store,
        &events,
        json!({
            "agentId": "codex",
            "operationId": ""
        }),
    )
    .await
    .expect("cancel succeeds without explicit operationId");

    let receipt: AgentOperationReceipt =
        serde_json::from_value(receipt_value).expect("valid receipt");
    assert_eq!(receipt.operation_id, op.id.to_string());
    assert_eq!(receipt.status, AgentOperationStatus::Canceled);

    let status = store
        .find_installation_status_snapshot("codex")
        .await
        .expect("installation row")
        .expect("codex installation exists");
    assert_eq!(status.lifecycle, "ready");
    assert_eq!(status.active_operation, None);
    assert_eq!(status.active_operation_id, None);

    let first = rx.try_recv().expect("agent-management-event");
    assert_eq!(first.channel, "agent-management-event");
    let parsed: AgentOperationEvent =
        serde_json::from_value(first.payload).expect("snake_case AgentOperationEvent");
    assert_eq!(parsed.agent_id.as_str(), "codex");
    assert_eq!(parsed.operation_id, op.id.to_string());
    assert_eq!(parsed.status, AgentOperationStatus::Canceled);
    assert!(parsed.sequence > 0);
}

#[test]
fn dedicated_plugin_and_weixin_arg_structs_deserialize_frontend_payloads() {
    let contrib: PluginContributionsArgs =
        parse(json!({ "pluginId": "acme.notes" })).expect("camelCase PluginContributionsArgs");
    assert_eq!(contrib.plugin_id, "acme.notes");
    let contrib_snake: PluginContributionsArgs =
        parse(json!({ "plugin_id": "acme.notes" })).expect("snake_case PluginContributionsArgs");
    assert_eq!(contrib_snake.plugin_id, "acme.notes");

    let rollback: PluginRollbackArgs = parse(json!({
        "pluginId": "acme.notes",
        "permissionIds": ["fs.read"]
    }))
    .expect("PluginRollbackArgs without path");
    assert_eq!(rollback.plugin_id, "acme.notes");
    assert_eq!(rollback.permission_ids, vec!["fs.read"]);

    let rollback_minimal: PluginRollbackArgs =
        parse(json!({ "pluginId": "acme.notes" })).expect("PluginRollbackArgs default perms");
    assert!(rollback_minimal.permission_ids.is_empty());

    let install_marketplace: PluginInstallArgs = parse(json!({
        "source": {
            "marketplace": {
                "publisher": "dimo",
                "id": "dimo.browser",
                "version": "1.2.0",
                "digest": "sha256:abc"
            }
        },
        "conflict": "replace"
    }))
    .expect("PluginInstallArgs marketplace source");
    let marketplace = install_marketplace
        .source
        .and_then(|s| s.marketplace)
        .expect("marketplace source");
    assert_eq!(marketplace.publisher, "dimo");
    assert_eq!(marketplace.id, "dimo.browser");
    assert_eq!(marketplace.version.as_deref(), Some("1.2.0"));
    assert_eq!(marketplace.digest.as_deref(), Some("sha256:abc"));
    assert_eq!(install_marketplace.conflict.as_deref(), Some("replace"));

    let install_artifact: PluginInstallArgs = parse(json!({
        "source": { "artifactId": "/tmp/plugin.zip" }
    }))
    .expect("PluginInstallArgs artifactId source");
    assert_eq!(
        install_artifact
            .source
            .and_then(|s| s.artifact_id)
            .as_deref(),
        Some("/tmp/plugin.zip")
    );

    let weixin_snake: WeixinCheckArgs = parse(json!({
        "channel_id": "wx-1",
        "qrcode": "qr-abc"
    }))
    .expect("snake_case WeixinCheckArgs");
    assert_eq!(weixin_snake.channel_id, "wx-1");
    assert_eq!(weixin_snake.qrcode, "qr-abc");

    let weixin_camel: WeixinCheckArgs = parse(json!({
        "channelId": "wx-2",
        "qrcode": "qr-def"
    }))
    .expect("camelCase WeixinCheckArgs");
    assert_eq!(weixin_camel.channel_id, "wx-2");
}

#[test]
fn catalog_listing_maps_to_marketplace_listing_schema() {
    let listing = plugins::CatalogListing {
        owner: "dimo".into(),
        plugin_name: "browser".into(),
        tag: "v1.2.3".into(),
        version: "1.2.3".into(),
        display_name: "Browser".into(),
        summary: "Headless browser plugin".into(),
        category: "tools".into(),
        source_kind: "github".into(),
        homepage: None,
        repo: None,
        package_digest: Some("sha256:deadbeef".into()),
        download_url: Some("https://example.invalid/browser.zip".into()),
        sha256: None,
        offline_plugin_id: Some("dimo.browser".into()),
        has_worker: true,
        has_app: false,
        has_mcp: false,
        opens: Vec::new(),
        readme: None,
        show_tree: None,
        icon: Some("https://example.invalid/icon.png".into()),
        stars: None,
    };
    let mapped = catalog_listing_to_marketplace_listing(listing);
    let value = serde_json::to_value(&mapped).expect("serialize MarketplaceListing");
    assert_eq!(value["publisher"], json!("dimo"));
    assert_eq!(value["pluginId"], json!("dimo.browser"));
    assert_eq!(value["version"], json!("1.2.3"));
    assert_eq!(value["summary"], json!("Headless browser plugin"));
    assert_eq!(value["packageDigest"], json!("sha256:deadbeef"));
    assert_eq!(
        value["archive"],
        json!("https://example.invalid/browser.zip")
    );
    assert_eq!(value["icon"], json!("https://example.invalid/icon.png"));
}

#[tokio::test]
async fn history_import_guard_resets_running_flag_and_emits_on_task_panic() {
    let events = Arc::new(crate::host::events::HostEventBus::new());
    let mut rx = events.subscribe();

    {
        let mut job = local_history_job()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        job.running = true;
        job.snapshot = LocalHistoryImportJobSnapshot::begin_running();
    }

    let guard = HistoryImportJobGuard::new(events.clone());
    let handle = tokio::spawn(crate::host::events::bind_host_events(
        events.clone(),
        async move {
            let _guard = guard;
            // Confirm current_host_events() is bound inside the spawned task.
            crate::host::events::current_host_events()
                .emit("test-bound-event", json!({ "ok": true }));
            panic!("simulated import panic");
        },
    ));
    assert!(handle.await.is_err());

    {
        let job = local_history_job()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(!job.running, "guard must clear running flag on panic");
        assert_eq!(
            job.snapshot.status,
            agents::LocalHistoryImportJobStatus::Failed
        );
    }

    let first = rx.try_recv().expect("bound event emitted before panic");
    assert_eq!(first.channel, "test-bound-event");
    let second = rx.try_recv().expect("guard failure progress event");
    assert_eq!(second.channel, "local-history-import-progress");
}

#[tokio::test]
async fn imported_local_history_events_settle_all_turns_timeline_rows_and_session_status() {
    let store = migrated_agent_store().await;
    let project_id = Uuid::new_v4();
    let project = db::models::project::Project::create(
        store.pool(),
        &db::models::project::CreateProject {
            name: "Imported Project".to_string(),
            root_path: "/tmp/imported-project".to_string(),
            parent_project_id: None,
            repositories: Vec::new(),
        },
        project_id,
    )
    .await
    .expect("create project");
    let task_id = Uuid::new_v4();
    db::models::task::Task::create(
        store.pool(),
        &db::models::task::CreateTask::from_title_description(
            project.id,
            "Imported Task".to_string(),
            None,
        ),
        task_id,
    )
    .await
    .expect("create task");
    let workspace_id = Uuid::new_v4();
    db::models::workspace::Workspace::create(
        store.pool(),
        &db::models::workspace::CreateWorkspace {
            project_id: project.id,
            parent_workspace_id: None,
            branch: "main".to_string(),
            container_ref: None,
            use_worktree: false,
            agent_working_dir: None,
        },
        workspace_id,
        task_id,
    )
    .await
    .expect("create workspace");
    let session = store
        .create_session(
            &db::models::session::CreateSession {
                executor: Some("codex".to_string()),
                agent_id: Some(AgentId::parse("codex").unwrap()),
                provider_instance_id: None,
                task_id: Some(task_id),
                name: Some("Historical session".to_string()),
                initial_prompt: None,
                status: Some(db::models::session::SessionStatus::Done),
            },
            Uuid::new_v4(),
            workspace_id,
        )
        .await
        .expect("create session");

    let imported = agents::ImportedAgentSession {
        source_agent: agents::AgentKind::Codex,
        external_session_id: "ext-hist-1".to_string(),
        title: Some("Historical session".to_string()),
        workspace_path: None,
        raw_source_path: None,
        messages: vec![
            agents::ImportedAgentMessage {
                role: agents::ImportedAgentMessageRole::User,
                content: "first question".to_string(),
                created_at: None,
                metadata: Default::default(),
            },
            agents::ImportedAgentMessage {
                role: agents::ImportedAgentMessageRole::Assistant,
                content: "first answer".to_string(),
                created_at: None,
                metadata: Default::default(),
            },
            // Consecutive user turn without an assistant reply followed by a final exchange.
            agents::ImportedAgentMessage {
                role: agents::ImportedAgentMessageRole::User,
                content: "second question without reply".to_string(),
                created_at: None,
                metadata: Default::default(),
            },
            agents::ImportedAgentMessage {
                role: agents::ImportedAgentMessageRole::User,
                content: "third question".to_string(),
                created_at: None,
                metadata: Default::default(),
            },
            agents::ImportedAgentMessage {
                role: agents::ImportedAgentMessageRole::Assistant,
                content: "third answer".to_string(),
                created_at: None,
                metadata: Default::default(),
            },
        ],
    };

    super::local_history::append_imported_history_events(&store, session.id, &imported)
        .await
        .expect("append imported history events");

    let turns = db::models::conversation_turn::ConversationTurnRecord::list_for_conversation(
        store.pool(),
        session.id,
    )
    .await
    .expect("list turns");
    assert_eq!(turns.len(), 3);
    for turn in &turns {
        assert_eq!(
            turn.status, "completed",
            "every imported turn must be settled to completed"
        );
        assert!(turn.completed_at.is_some());
    }

    let in_flight =
        db::models::conversation_turn::ConversationTurnRecord::in_flight_conversation_ids_for_workspace(
            store.pool(),
            workspace_id,
        )
        .await
        .expect("in-flight workspace sessions");
    assert!(
        !in_flight.contains(&session.id),
        "imported historical session must never report as in-flight"
    );

    let projection = conversations::ConversationProjector::project(store.pool(), session.id)
        .await
        .expect("project timeline");
    assert!(!projection.rows.is_empty());
    for row in &projection.rows {
        let value = serde_json::to_value(row).expect("serialize timeline row");
        assert_ne!(
            value.get("phase").and_then(|v| v.as_str()),
            Some("streaming"),
            "imported timeline rows must not remain in streaming phase: {value}"
        );
    }

    // Reconciling directly (without opening) and after opening must both keep it Done.
    conversations::workbench_status::reconcile(store.pool(), session.id)
        .await
        .expect("reconcile imported session status");
    let before_open = db::models::session::Session::find_by_id(store.pool(), session.id)
        .await
        .expect("find session")
        .expect("session exists");
    assert_eq!(before_open.status, db::models::session::SessionStatus::Done);

    conversations::workbench_status::mark_latest_turn_viewed(store.pool(), session.id)
        .await
        .expect("mark latest turn viewed");
    let reloaded = db::models::session::Session::find_by_id(store.pool(), session.id)
        .await
        .expect("find session")
        .expect("session exists");
    assert_eq!(reloaded.status, db::models::session::SessionStatus::Done);
}
