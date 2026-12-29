use std::str::FromStr;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::*;
use crate::models::session::{CreateSession, Session};

/// Shared in-memory pool with foreign keys disabled — this exercises the
/// `bind_external_id` UPDATE in isolation without standing up the full
/// workspace/project/task FK graph.
async fn migrated_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory db");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    // A migration may re-enable the pragma; force it off on the pooled
    // connection so the focused UPDATE test needs no FK parents.
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .expect("disable foreign keys");
    pool
}

/// Binding an external agent session id remains observable for legacy
/// runtime compatibility and explicit import/repair flows.
#[tokio::test]
async fn bind_external_id_round_trips_and_resolves() {
    let pool = migrated_pool().await;
    let id = Uuid::new_v4();
    let workspace_id = Uuid::new_v4();
    Session::create(
        &pool,
        &CreateSession {
            executor: None,
            agent_id: None,
            provider_instance_id: None,
            task_id: None,
            name: None,
            initial_prompt: None,
            status: None,
        },
        id,
        workspace_id,
    )
    .await
    .expect("create session");

    let claude = AgentId::parse("claude_code").unwrap();
    DbConversationSummary::bind_external_id(&pool, id, "rollout-abc", &claude)
        .await
        .expect("bind external id");

    let by_id = DbConversationSummary::find_by_id(&pool, id)
        .await
        .expect("query by id")
        .expect("conversation present");
    assert_eq!(by_id.external_session_id.as_deref(), Some("rollout-abc"));
    assert_eq!(
        by_id.agent_id.as_ref().map(AgentId::as_str),
        Some("claude_code")
    );

    let by_external = DbConversationSummary::find_by_external_id(&pool, "rollout-abc", &claude)
        .await
        .expect("query by external id")
        .expect("conversation present");
    assert_eq!(by_external.id, id);
}

#[tokio::test]
async fn conversation_identity_create_status_and_binding_round_trip() {
    let pool = migrated_pool().await;
    let id = Uuid::new_v4();
    let workspace_id = Uuid::new_v4();

    let conversation = ConversationRecord::create(
        &pool,
        id,
        CreateConversationRecord {
            workspace_id,
            task_id: None,
            title: Some("Canonical conversation"),
            initial_prompt: Some("hello"),
            status: None,
            executor: Some("agent"),
        },
    )
    .await
    .expect("create conversation");

    assert_eq!(conversation.id, id);
    assert_eq!(conversation.workspace_id, workspace_id);
    assert_eq!(
        conversation.title.as_deref(),
        Some("Canonical conversation")
    );

    ConversationRecord::update_status(&pool, id, SessionStatus::InProgress)
        .await
        .expect("update status");
    let found = ConversationRecord::find_by_id(&pool, id)
        .await
        .expect("find")
        .expect("conversation exists");
    assert_eq!(found.status, SessionStatus::InProgress);

    let binding_id = Uuid::new_v4();
    let codex = AgentId::parse("codex").unwrap();
    let binding = ConversationAgentBindingRecord::create(
        &pool,
        binding_id,
        CreateConversationAgentBinding {
            conversation_id: id,
            agent_id: &codex,
            working_dir: "C:/work",
            acp_session_id: None,
            continuation_key: None,
            acp_protocol_version: None,
            runtime_version: Some("0.130.0"),
            acp_version: Some("1.1.4"),
            load_supported: true,
            resume_supported: false,
            close_supported: true,
            terminal_supported: true,
            additional_directories_supported: false,
            prompt_capabilities_json: r#"{"text":true}"#,
            session_capabilities_json: "{}",
            client_capabilities_json: "{}",
            mcp_servers_json: "[]",
            modes_json: "[]",
            config_options_json: "[]",
            current_mode: None,
            config_selection_json: "{}",
            status: BindingStatus::Connecting,
        },
    )
    .await
    .expect("create binding");
    assert_eq!(binding.conversation_id, id);
    assert!(binding.load_supported);

    ConversationAgentBindingRecord::bind_acp_session(
        &pool,
        binding_id,
        "acp-session-1",
        Some("1"),
        BindingStatus::Ready,
    )
    .await
    .expect("bind acp session");

    let latest = ConversationAgentBindingRecord::latest_for_conversation(&pool, id)
        .await
        .expect("latest binding")
        .expect("binding exists");
    assert_eq!(latest.acp_session_id.as_deref(), Some("acp-session-1"));
    assert_eq!(latest.status, "ready");
}

/// Regression: `invalidate_agent_session` used to write the string
/// "rebind_required", which the column's CHECK constraint rejects — every
/// message re-send failed with SQLite error 275.
#[tokio::test]
async fn binding_status_variants_satisfy_the_database_check_constraint() {
    let pool = migrated_pool().await;
    let conversation_id = Uuid::new_v4();
    let binding_id = Uuid::new_v4();
    let codex = AgentId::parse("codex").unwrap();

    ConversationRecord::create(
        &pool,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: None,
            initial_prompt: None,
            status: None,
            executor: Some("codex"),
        },
    )
    .await
    .expect("create conversation");

    for status in BindingStatus::ALL {
        ConversationAgentBindingRecord::create(
            &pool,
            if status == BindingStatus::Pending {
                binding_id
            } else {
                Uuid::new_v4()
            },
            CreateConversationAgentBinding {
                conversation_id,
                agent_id: &codex,
                working_dir: "/work",
                acp_session_id: None,
                continuation_key: None,
                acp_protocol_version: None,
                runtime_version: None,
                acp_version: None,
                load_supported: false,
                resume_supported: false,
                close_supported: false,
                terminal_supported: false,
                additional_directories_supported: false,
                prompt_capabilities_json: "{}",
                session_capabilities_json: "{}",
                client_capabilities_json: "{}",
                mcp_servers_json: "[]",
                modes_json: "[]",
                config_options_json: "[]",
                current_mode: None,
                config_selection_json: "{}",
                status,
            },
        )
        .await
        .unwrap_or_else(|error| panic!("create binding with {status}: {error}"));

        ConversationAgentBindingRecord::bind_acp_session(
            &pool,
            binding_id,
            "dimo-new-session-x",
            None,
            status,
        )
        .await
        .unwrap_or_else(|error| panic!("bind acp session with {status}: {error}"));
    }
}

#[tokio::test]
async fn session_controls_selection_survives_and_only_overwrites_when_given() {
    let pool = migrated_pool().await;
    let conversation_id = Uuid::new_v4();
    let codex = AgentId::parse("codex").unwrap();

    ConversationRecord::create(
        &pool,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: None,
            initial_prompt: None,
            status: None,
            executor: Some("codex"),
        },
    )
    .await
    .expect("create conversation");
    ConversationAgentBindingRecord::create(
        &pool,
        Uuid::new_v4(),
        CreateConversationAgentBinding {
            conversation_id,
            agent_id: &codex,
            working_dir: "/work",
            acp_session_id: None,
            continuation_key: None,
            acp_protocol_version: None,
            runtime_version: None,
            acp_version: None,
            load_supported: false,
            resume_supported: false,
            close_supported: false,
            terminal_supported: false,
            additional_directories_supported: false,
            prompt_capabilities_json: "{}",
            session_capabilities_json: "{}",
            client_capabilities_json: "{}",
            mcp_servers_json: "[]",
            modes_json: "[]",
            config_options_json: "[]",
            current_mode: None,
            config_selection_json: "{}",
            status: BindingStatus::Connecting,
        },
    )
    .await
    .expect("create binding");

    ConversationAgentBindingRecord::update_session_controls_selection(
        &pool,
        conversation_id,
        Some("bypassPermissions"),
        Some(r#"{"model":"opus"}"#),
    )
    .await
    .expect("record selection");
    ConversationAgentBindingRecord::update_session_controls_selection(
        &pool,
        conversation_id,
        None,
        None,
    )
    .await
    .expect("no-op selection");

    let latest = ConversationAgentBindingRecord::latest_for_conversation(&pool, conversation_id)
        .await
        .expect("latest binding")
        .expect("binding exists");
    assert_eq!(latest.current_mode.as_deref(), Some("bypassPermissions"));
    assert_eq!(latest.config_selection_json, r#"{"model":"opus"}"#);

    ConversationAgentBindingRecord::update_session_controls_selection(
        &pool,
        conversation_id,
        None,
        Some(r#"{"thought_level":"high"}"#),
    )
    .await
    .expect("merge a second config key");
    let latest = ConversationAgentBindingRecord::latest_for_conversation(&pool, conversation_id)
        .await
        .expect("latest binding")
        .expect("binding exists");
    let selection: serde_json::Value =
        serde_json::from_str(&latest.config_selection_json).expect("json");
    assert_eq!(selection["model"], "opus");
    assert_eq!(selection["thought_level"], "high");
    assert_eq!(latest.current_mode.as_deref(), Some("bypassPermissions"));
}

#[tokio::test]
async fn binding_activation_and_rebind_keep_native_generations_distinct() {
    let pool = migrated_pool().await;
    let conversation_id = Uuid::new_v4();
    ConversationRecord::create(
        &pool,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: None,
            initial_prompt: None,
            status: None,
            executor: Some("codex"),
        },
    )
    .await
    .unwrap();
    let agent = AgentId::parse("codex").unwrap();
    let first = ConversationAgentBindingRecord::link_native_session(
        &pool,
        conversation_id,
        &agent,
        "/work",
        "native-one",
        "connection-one",
    )
    .await
    .unwrap();
    let second = ConversationAgentBindingRecord::link_native_session(
        &pool,
        conversation_id,
        &agent,
        "/work",
        "native-two",
        "connection-two",
    )
    .await
    .unwrap();
    assert_ne!(first.id, second.id);
    ConversationAgentBindingRecord::activate(&pool, conversation_id, first.id)
        .await
        .unwrap();
    ConversationAgentBindingRecord::update_session_controls_selection(
        &pool,
        conversation_id,
        Some("plan"),
        Some(r#"{"model":"first-model"}"#),
    )
    .await
    .unwrap();
    let active = ConversationAgentBindingRecord::active_for_conversation(&pool, conversation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.id, first.id);
    assert_eq!(active.acp_session_id.as_deref(), Some("native-one"));
    let bindings = ConversationAgentBindingRecord::list_for_conversation(&pool, conversation_id)
        .await
        .unwrap();
    assert_eq!(
        bindings
            .iter()
            .find(|b| b.id == second.id)
            .unwrap()
            .current_mode,
        None
    );
    ConversationAgentBindingRecord::invalidate_active(&pool, conversation_id, "rebind")
        .await
        .unwrap();
    let invalidated =
        ConversationAgentBindingRecord::active_for_conversation(&pool, conversation_id)
            .await
            .unwrap()
            .unwrap();
    assert!(!invalidated.resume_allowed);
    assert_eq!(invalidated.acp_session_id.as_deref(), Some("native-one"));
    assert!(
        ConversationAgentBindingRecord::activate(&pool, conversation_id, first.id)
            .await
            .is_err()
    );
    let rebound = ConversationAgentBindingRecord::link_native_session(
        &pool,
        conversation_id,
        &agent,
        "/work",
        "native-one",
        "connection-three",
    )
    .await
    .unwrap();
    assert_ne!(
        rebound.id, first.id,
        "rebind must never resurrect an invalidated generation"
    );
    assert_eq!(rebound.current_mode.as_deref(), Some("plan"));
}

#[tokio::test]
async fn existing_blank_conversation_captures_only_its_first_prompt() {
    let pool = migrated_pool().await;
    let id = Uuid::new_v4();
    let workspace_id = Uuid::new_v4();

    ConversationRecord::create(
        &pool,
        id,
        CreateConversationRecord {
            workspace_id,
            task_id: None,
            title: Some("手动标题"),
            initial_prompt: None,
            status: None,
            executor: Some("codex"),
        },
    )
    .await
    .expect("create blank conversation");

    ConversationRecord::capture_initial_prompt(&pool, id, "  这是第一条用户消息  ")
        .await
        .expect("capture first prompt");
    ConversationRecord::capture_initial_prompt(&pool, id, "第二条消息不应覆盖")
        .await
        .expect("ignore later prompt");

    let session = Session::find_by_id(&pool, id)
        .await
        .expect("find session")
        .expect("session exists");
    assert_eq!(
        session.initial_prompt.as_deref(),
        Some("这是第一条用户消息")
    );
    assert_eq!(session.name.as_deref(), Some("手动标题"));
}

#[tokio::test]
async fn backfill_initial_mode_locks_null_mode_without_overwriting_existing_selection() {
    let pool = migrated_pool().await;
    let conversation_id = Uuid::new_v4();
    let claude = AgentId::parse("claude_code").unwrap();

    ConversationRecord::create(
        &pool,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: None,
            initial_prompt: None,
            status: None,
            executor: Some("claude_code"),
        },
    )
    .await
    .expect("create conversation");
    ConversationAgentBindingRecord::create(
        &pool,
        Uuid::new_v4(),
        CreateConversationAgentBinding {
            conversation_id,
            agent_id: &claude,
            working_dir: "/work",
            acp_session_id: None,
            continuation_key: None,
            acp_protocol_version: None,
            runtime_version: None,
            acp_version: None,
            load_supported: false,
            resume_supported: false,
            close_supported: false,
            terminal_supported: false,
            additional_directories_supported: false,
            prompt_capabilities_json: "{}",
            session_capabilities_json: "{}",
            client_capabilities_json: "{}",
            mcp_servers_json: "[]",
            modes_json: "[]",
            config_options_json: "[]",
            current_mode: None,
            config_selection_json: "{}",
            status: BindingStatus::Ready,
        },
    )
    .await
    .expect("create binding");

    ConversationAgentBindingRecord::backfill_initial_mode(&pool, conversation_id, "acceptEdits")
        .await
        .expect("backfill null initial mode");
    let after_first =
        ConversationAgentBindingRecord::active_for_conversation(&pool, conversation_id)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(after_first.current_mode.as_deref(), Some("acceptEdits"));

    ConversationAgentBindingRecord::backfill_initial_mode(&pool, conversation_id, "default")
        .await
        .expect("backfill must not overwrite existing mode");
    let after_second =
        ConversationAgentBindingRecord::active_for_conversation(&pool, conversation_id)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(after_second.current_mode.as_deref(), Some("acceptEdits"));
}
