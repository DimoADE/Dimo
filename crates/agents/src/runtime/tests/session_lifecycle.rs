use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use tokio::sync::mpsc;
use uuid::Uuid;

use super::*;
use crate::{
    AgentAutoApproveMode, AgentConnectionCommand, AgentConnectionId, AgentContentBlock, AgentError,
    AgentEvent, AgentId, AgentPromptQueue, AgentSessionControlsSnapshot, AgentSessionId,
    AgentSessionSnapshot, AgentSessionStatus,
    runtime::{
        state_ops::{
            is_connection_loss_during_session_preparation, is_transient_session_prep_error,
        },
        types::{RuntimeSession, RuntimeSessionOwnership},
    },
    state::AgentConnectionStatus,
};

#[test]
fn resume_and_timeout_errors_count_as_session_prep_connection_loss() {
    assert!(is_connection_loss_during_session_preparation(
        &AgentError::Runtime("agent connection closed before session resume completed".into())
    ));
    assert!(is_connection_loss_during_session_preparation(
        &AgentError::Runtime("ACP session preparation timed out after 30s".into())
    ));
    assert!(!is_connection_loss_during_session_preparation(
        &AgentError::Runtime("prompt must include at least one content block".into())
    ));
}

#[test]
fn transient_session_prep_classifier_handles_handshake_contention_and_non_transient_errors() {
    assert!(is_transient_session_prep_error(&AgentError::Runtime(
        "ACP handshake timed out after 180s".into()
    )));
    assert!(is_transient_session_prep_error(&AgentError::Runtime(
        "agent connection failed before it became ready".into()
    )));
    assert!(is_transient_session_prep_error(
        &AgentError::SessionLoadFailed(crate::SessionLoadFailureReason::SessionBusy)
    ));
    assert!(is_transient_session_prep_error(
        &AgentError::ConnectionClosed("ACP agent process exited (exit status: 1)".into())
    ));
    assert!(is_transient_session_prep_error(&AgentError::Runtime(
        "ACP session preparation failed: Internal error: \"Antigravity returned no models. Check the active account or gateway in Settings.\"".into()
    )));
    assert!(is_transient_session_prep_error(&AgentError::Runtime(
        "ACP session/resume failed: Internal error: \"Antigravity returned no models. Check the active account or gateway in Settings.\"".into()
    )));
    assert!(!is_transient_session_prep_error(&AgentError::NotInstalled(
        "antigravity not installed".into()
    )));
    assert!(!is_transient_session_prep_error(
        &AgentError::AuthenticationRequired("sign in required".into())
    ));
    assert!(!is_transient_session_prep_error(&AgentError::Runtime(
        "agent connection disconnected before it became ready".into()
    )));
}

#[test]
fn cold_spawn_concurrency_limit_serializes_antigravity_and_caps_other_agents() {
    assert_eq!(
        AgentRuntime::cold_spawn_concurrency_limit(&AgentId::parse("antigravity").unwrap()),
        1
    );
    assert_eq!(
        AgentRuntime::cold_spawn_concurrency_limit(&AgentId::parse("claude_code").unwrap()),
        2
    );
    assert_eq!(
        AgentRuntime::cold_spawn_concurrency_limit(&AgentId::parse("codex").unwrap()),
        2
    );
}

#[tokio::test]
async fn prepare_session_then_send_prompt_does_not_need_a_prior_binding() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let prepared = runtime
        .prepare_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id: Uuid::new_v4(),
            working_dir: PathBuf::from("C:/oneshot"),
            additional_directories: Vec::new(),
            session_id: AgentSessionId::new(),
            acp_session_id: String::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    let prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: prepared.session.connection_id,
            session_id: prepared.session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "enhance this".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect("oneshot prompt enhancement must bind during prepare_session");
    assert!(matches!(prompt.status, AgentPromptStatus::Running));
}

#[tokio::test]
async fn send_prompt_refuses_an_unbound_session() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let connection = runtime
        .connect(ConnectAgentInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id: Uuid::new_v4(),
            working_dir: PathBuf::from("C:/work"),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        })
        .await
        .unwrap();
    let session = runtime
        .new_session(connection.id, "pending-unbound")
        .await
        .unwrap();
    let error = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "hello".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect_err("unbound prompt");
    assert!(matches!(error, AgentError::AcpSessionNotBound));
}

#[tokio::test]
async fn registering_a_child_uuid_as_acp_id_does_not_bind_the_spawned_connection() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let connection = runtime
        .connect(ConnectAgentInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id: Uuid::new_v4(),
            working_dir: PathBuf::from("C:/work"),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        })
        .await
        .unwrap();
    let child_id = Uuid::new_v4();
    let session_id = AgentSessionId::from(child_id);
    runtime
        .new_session_with_id(connection.id, session_id, child_id.to_string())
        .await
        .unwrap();
    let error = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id,
            blocks: vec![AgentContentBlock::Text {
                text: "delegate this".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect_err("delegation must not treat a conversation UUID as a bound ACP session");
    assert!(matches!(error, AgentError::AcpSessionNotBound));
    assert!(!runtime.has_bound_acp_session(session_id).await);
}

#[tokio::test]
async fn prepare_on_spawned_connection_binds_without_a_second_process() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let connection = runtime
        .connect(ConnectAgentInput {
            agent_id: AgentId::parse("claude_code").unwrap(),
            launch_lock: SessionLaunchLock {
                agent_id: AgentId::parse("claude_code").unwrap(),
                absolute_acp_program: PathBuf::from("/tmp/dimo-test-acp"),
                args: Vec::new(),
                env: BTreeMap::new(),
                runtime_version: "test-runtime".to_string(),
                acp_version: "test-acp".to_string(),
            },
            workspace_id: Uuid::new_v4(),
            working_dir: PathBuf::from("C:/delegate"),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        })
        .await
        .unwrap();
    let session_id = AgentSessionId::from(Uuid::new_v4());
    let prepared = runtime
        .prepare_session_on_connection(connection.id, session_id, Default::default())
        .await
        .expect("spawned connection must accept session/new");
    assert_eq!(prepared.session.connection_id, connection.id);
    assert_eq!(prepared.session.id, session_id);
    assert!(runtime.has_bound_acp_session(session_id).await);
    let prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id,
            blocks: vec![AgentContentBlock::Text {
                text: "delegate this".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect("prompt after prepare_session_on_connection");
    assert!(matches!(prompt.status, AgentPromptStatus::Running));
    assert_eq!(
        runtime.snapshot().await.connections.len(),
        1,
        "prepare must reuse the spawned connection"
    );
}

#[tokio::test]
async fn persisted_acp_id_on_a_fresh_connection_is_not_bound_until_resume() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let connection = runtime
        .connect(ConnectAgentInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from("C:/work"),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        })
        .await
        .unwrap();
    let session = runtime
        .new_session(connection.id, "persisted-acp-sid")
        .await
        .unwrap();
    assert!(
        !runtime.has_bound_acp_session(session.id).await,
        "storing a restorable sid must not skip session/resume on a new process"
    );
    let error = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "hello".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect_err("prompt before resume");
    assert!(matches!(error, AgentError::AcpSessionNotBound));

    runtime
        .resume_session(ResumeAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from("C:/work"),
            additional_directories: Vec::new(),
            session_id: session.id,
            external_session_id: "persisted-acp-sid".into(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    assert!(runtime.has_bound_acp_session(session.id).await);
    runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "hello".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn runtime_creates_connection_session_prompt() {
    let sink = Arc::new(RecordingSink {
        events: Mutex::new(Vec::new()),
    });
    let runtime = AgentRuntime::new_with_driver(sink.clone(), false);

    let connection = runtime
        .connect(ConnectAgentInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id: Uuid::new_v4(),
            working_dir: PathBuf::from("C:/work"),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        })
        .await
        .unwrap();
    let session = runtime
        .new_session(connection.id, "acp-session")
        .await
        .unwrap();
    runtime
        .bind_live_acp_session(session.id, session.acp_session_id.clone())
        .await;
    let prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "hello".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();

    assert!(matches!(prompt.status, AgentPromptStatus::Running));
    let snapshot = runtime.snapshot().await;
    assert_eq!(snapshot.connections.len(), 1);
    assert_eq!(snapshot.sessions.len(), 1);
    assert_eq!(snapshot.prompts.len(), 1);
    assert!(sink.events.lock().unwrap().len() >= 4);
}

#[tokio::test]
async fn marks_only_matching_agent_sessions_as_config_stale() {
    let sink = Arc::new(RecordingSink {
        events: Mutex::new(Vec::new()),
    });
    let runtime = AgentRuntime::new_with_driver(sink.clone(), false);
    let connection = runtime
        .connect(ConnectAgentInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id: Uuid::new_v4(),
            working_dir: PathBuf::from("C:/work"),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        })
        .await
        .unwrap();
    runtime
        .new_session(connection.id, "acp-session")
        .await
        .unwrap();

    assert_eq!(
        runtime
            .mark_agent_sessions_config_stale(
                &AgentId::parse("codex").unwrap(),
                "Model Provider changed",
            )
            .await,
        1
    );
    assert_eq!(
        runtime
            .mark_agent_sessions_config_stale(
                &AgentId::parse("gemini").unwrap(),
                "Model Provider changed",
            )
            .await,
        0
    );
    assert!(sink.events.lock().unwrap().iter().any(|envelope| {
        matches!(
            &envelope.event,
            AgentEvent::SessionConfigStale { reason }
                if reason.as_deref() == Some("Model Provider changed")
        )
    }));
}

#[test]
fn placeholder_acp_session_ids_skip_resume_during_recovery() {
    assert!(is_placeholder_acp_session_id("dimo-new-session-abc"));
    assert!(is_placeholder_acp_session_id("vibex-new-session-abc"));
    assert!(is_placeholder_acp_session_id("muse-native-123"));
    assert!(is_placeholder_acp_session_id("prepared-xyz"));
    assert!(is_placeholder_acp_session_id("pending-abc"));
    assert!(is_placeholder_acp_session_id(""));
    assert!(!is_placeholder_acp_session_id("sess_claude_123"));
    assert!(!is_placeholder_acp_session_id("codex-thread-a"));
    assert!(!is_placeholder_acp_session_id("inmem-abc"));
    assert!(is_restorable_acp_session_id("codex-thread-a"));
    assert!(!is_restorable_acp_session_id("pending-abc"));
    assert!(!is_restorable_acp_session_id("muse-native-123"));
}

#[tokio::test]
async fn touch_session_tolerates_missing_connection() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let connection_id = AgentConnectionId::new();
    let session_id = AgentSessionId::new();
    let now = Utc::now();
    {
        let mut state = runtime.state.write().await;
        state.sessions.insert(
            session_id,
            RuntimeSession {
                snapshot: AgentSessionSnapshot {
                    id: session_id,
                    connection_id,
                    acp_session_id: "sess-retired".to_string(),
                    status: AgentSessionStatus::Ready,
                    active_prompt_id: None,
                    queued_prompt_ids: Vec::new(),
                    created_at: now,
                    updated_at: now,
                },
                queue: AgentPromptQueue::default(),
                ownership: RuntimeSessionOwnership::Owned,
                controls: Default::default(),
            },
        );
    }
    // Connection was already swept/retired from AgentConnectionManager;
    // keepalive touch must return Ok(()) instead of failing the client loop.
    runtime
        .touch_session(session_id)
        .await
        .expect("touch_session should tolerate ConnectionNotFound");
}

#[tokio::test]
async fn prepare_session_refuses_a_restorable_acp_id() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let error = runtime
        .prepare_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id: Uuid::new_v4(),
            working_dir: PathBuf::from("C:/guard"),
            additional_directories: Vec::new(),
            session_id: AgentSessionId::new(),
            acp_session_id: "codex-thread-existing".into(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: Default::default(),
            preferences: Default::default(),
        })
        .await
        .expect_err("Codeg#500");
    assert!(error.to_string().contains("resume instead of session/new"));
}

#[tokio::test]
async fn ensure_session_rebinds_existing_session_after_connection_disconnect() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let working_dir = PathBuf::from("C:/work");
    let connection = runtime
        .connect(ConnectAgentInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: working_dir.clone(),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        })
        .await
        .unwrap();
    let session = runtime
        .new_session(connection.id, "acp-session")
        .await
        .unwrap();
    runtime
        .bind_live_acp_session(session.id, session.acp_session_id.clone())
        .await;

    runtime.disconnect(connection.id).await.unwrap();
    let rebound = runtime
        .ensure_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: working_dir.clone(),
            additional_directories: Vec::new(),
            session_id: session.id,
            acp_session_id: session.acp_session_id.clone(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();

    assert_ne!(rebound.connection_id, connection.id);
    let snapshot = runtime.snapshot().await;
    assert!(
        snapshot
            .connections
            .iter()
            .all(|candidate| candidate.id != connection.id),
        "the previous connection must be reaped after rebind"
    );
    let (bound, _) = runtime
        .resume_session(ResumeAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir,
            additional_directories: Vec::new(),
            session_id: rebound.id,
            external_session_id: session.acp_session_id.clone(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    let prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: bound.connection_id,
            session_id: bound.id,
            blocks: vec![AgentContentBlock::Text {
                text: "after reconnect".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();
    assert!(matches!(prompt.status, AgentPromptStatus::Running));
}

#[tokio::test]
async fn prepared_session_is_reused_on_commit_and_discarded_before_commit() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let working_dir = PathBuf::from("C:/prepared-work");

    let prepare = |session_id| EnsureAgentSessionInput {
        agent_id: AgentId::parse("codex").unwrap(),
        launch_lock: test_launch_lock(),
        workspace_id,
        working_dir: working_dir.clone(),
        additional_directories: Vec::new(),
        session_id,
        acp_session_id: format!("pending-{session_id}"),
        auto_approve_mode: AgentAutoApproveMode::Off,
        env: HashMap::new(),
        preferences: Default::default(),
    };

    let discarded_id = AgentSessionId::new();
    let discarded = runtime
        .prepare_session(prepare(discarded_id))
        .await
        .unwrap();
    assert!(discarded.session.acp_session_id.starts_with("inmem-"));
    runtime
        .discard_prepared_session(discarded_id)
        .await
        .unwrap();
    assert!(
        runtime
            .snapshot()
            .await
            .sessions
            .iter()
            .all(|session| session.id != discarded_id)
    );
    assert!(
        runtime.snapshot().await.connections.is_empty(),
        "discarding the last prepared session must reap its ACP connection"
    );

    let committed_id = AgentSessionId::new();
    let committed = runtime
        .prepare_session(prepare(committed_id))
        .await
        .unwrap();
    runtime
        .claim_prepared_session(committed_id, workspace_id, AgentId::parse("codex").unwrap())
        .await
        .unwrap();
    runtime
        .discard_prepared_session(committed_id)
        .await
        .unwrap();
    runtime.commit_prepared_session(committed_id).await;
    runtime
        .discard_prepared_session(committed_id)
        .await
        .unwrap();
    let stored = runtime
        .snapshot()
        .await
        .sessions
        .into_iter()
        .find(|session| session.id == committed_id)
        .expect("committed prepared session must survive form cleanup");
    assert_eq!(stored.acp_session_id, committed.session.acp_session_id);

    // Reclaiming is idempotent so a failed database write can retry.
    let raced_id = AgentSessionId::new();
    runtime.prepare_session(prepare(raced_id)).await.unwrap();
    runtime
        .claim_prepared_session(raced_id, workspace_id, AgentId::parse("codex").unwrap())
        .await
        .unwrap();
    runtime
        .claim_prepared_session(raced_id, workspace_id, AgentId::parse("codex").unwrap())
        .await
        .unwrap();
    runtime.discard_prepared_session(raced_id).await.unwrap();
    assert!(
        runtime
            .snapshot()
            .await
            .sessions
            .iter()
            .any(|session| session.id == raced_id),
        "a validated prepared session must survive concurrent form cleanup"
    );
}

#[tokio::test]
async fn prepare_session_reconnects_when_connection_closes_before_reply() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session_id = AgentSessionId::new();
    let input = EnsureAgentSessionInput {
        agent_id: AgentId::parse("codex").unwrap(),
        launch_lock: test_launch_lock(),
        workspace_id,
        working_dir: PathBuf::from("C:/prepared-reconnect"),
        additional_directories: Vec::new(),
        session_id,
        acp_session_id: format!("pending-{session_id}"),
        auto_approve_mode: AgentAutoApproveMode::Off,
        env: HashMap::new(),
        preferences: Default::default(),
    };
    let initial = runtime.ensure_session(input.clone()).await.unwrap();
    let failed_connection_id = initial.connection_id;

    // Model an ACP process that accepts PrepareSession and then exits while
    // session/new is in flight. The command send succeeds, but its reply
    // channel closes exactly like the production failure reported by the UI.
    let (closing_tx, mut closing_rx) = mpsc::channel(1);
    let _ = runtime
        .connection_manager
        .replace_command_sender(failed_connection_id, closing_tx)
        .await;
    tokio::spawn(async move {
        if let Some(AgentConnectionCommand::PrepareSession { result_tx, .. }) =
            closing_rx.recv().await
        {
            drop(result_tx);
        }
    });

    let recovered = runtime
        .prepare_session(input)
        .await
        .expect("preparation should retry on a fresh ACP connection");

    assert_ne!(recovered.session.connection_id, failed_connection_id);
    assert!(recovered.session.acp_session_id.starts_with("inmem-"));
    // The dead connection is retired instead of lingering: a conversation owns
    // exactly one connection, so a leftover would be a candidate for adoption.
    assert_eq!(runtime.connection_manager.list_connections().await.len(), 1);
    assert_eq!(
        runtime
            .state
            .read()
            .await
            .sessions
            .get(&session_id)
            .expect("rebound session")
            .snapshot
            .connection_id,
        recovered.session.connection_id
    );
}

#[tokio::test]
async fn committing_prepared_session_republishes_controls_for_the_conversation() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session_id = AgentSessionId::new();
    runtime
        .prepare_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from("C:/prepared-controls"),
            additional_directories: Vec::new(),
            session_id,
            acp_session_id: format!("pending-{session_id}"),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    let expected_options = vec![crate::AgentSessionConfigOption {
        key: "mode".to_string(),
        label: "Mode".to_string(),
        description: Some("Approval and sandboxing preset".to_string()),
        category: Some("mode".to_string()),
        value: Some(serde_json::json!("agent-full-access")),
        choices: vec![
            crate::AgentSessionConfigChoice {
                value: serde_json::json!("agent"),
                label: "Agent".to_string(),
                description: None,
            },
            crate::AgentSessionConfigChoice {
                value: serde_json::json!("agent-full-access"),
                label: "Agent (full access)".to_string(),
                description: None,
            },
        ],
        dependency: None,
    }];
    runtime
        .state
        .write()
        .await
        .sessions
        .get_mut(&session_id)
        .expect("prepared session")
        .controls
        .config_options = expected_options.clone();
    runtime
        .claim_prepared_session(session_id, workspace_id, AgentId::parse("codex").unwrap())
        .await
        .unwrap();

    // Conversation persistence happens between claim and commit. Only
    // events emitted after this subscription can be projected into the
    // newly-created conversation.
    let mut events = runtime.subscribe_events();
    runtime.commit_prepared_session(session_id).await;

    let modes = tokio::time::timeout(Duration::from_millis(100), events.recv())
        .await
        .expect("commit must republish controls after conversation persistence")
        .expect("runtime event channel must stay open");
    assert_eq!(modes.session_id, Some(session_id));
    assert!(matches!(modes.event, AgentEvent::SessionModes { .. }));

    let options = tokio::time::timeout(Duration::from_millis(100), events.recv())
        .await
        .expect("commit must republish config options")
        .expect("runtime event channel must stay open");
    assert_eq!(options.session_id, Some(session_id));
    assert_eq!(
        options.event,
        AgentEvent::SessionConfigOptions {
            options: expected_options
        }
    );
}

#[tokio::test]
async fn concurrent_ensure_session_reuses_single_connection_and_session() {
    let runtime = Arc::new(AgentRuntime::new_with_driver(
        Arc::new(NoopEventSink),
        false,
    ));
    let workspace_id = Uuid::new_v4();
    let session_id = AgentSessionId::new();
    let barrier = Arc::new(tokio::sync::Barrier::new(8));
    let mut tasks = Vec::new();

    for _ in 0..8 {
        let runtime = Arc::clone(&runtime);
        let barrier = Arc::clone(&barrier);
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            runtime
                .ensure_session(EnsureAgentSessionInput {
                    agent_id: AgentId::parse("codex").unwrap(),
                    launch_lock: test_launch_lock(),
                    workspace_id,
                    working_dir: PathBuf::from("C:/work"),
                    additional_directories: Vec::new(),
                    session_id,
                    acp_session_id: "shared-acp-session".to_string(),
                    auto_approve_mode: AgentAutoApproveMode::Off,
                    env: HashMap::new(),
                    preferences: Default::default(),
                })
                .await
                .unwrap()
        }));
    }

    let mut connection_ids = Vec::new();
    for task in tasks {
        connection_ids.push(task.await.unwrap().connection_id);
    }
    connection_ids.sort_by_key(|id| id.to_string());
    connection_ids.dedup();

    let snapshot = runtime.snapshot().await;
    assert_eq!(connection_ids.len(), 1);
    assert_eq!(snapshot.connections.len(), 1);
    assert_eq!(snapshot.sessions.len(), 1);
    assert_eq!(snapshot.sessions[0].id, session_id);
}

#[tokio::test]
async fn preparing_another_session_does_not_reuse_a_connection_with_an_active_turn() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let working_dir = PathBuf::from("C:/shared-workspace");
    let active_session_id = AgentSessionId::new();
    let active_session = runtime
        .ensure_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: working_dir.clone(),
            additional_directories: Vec::new(),
            session_id: active_session_id,
            acp_session_id: "active-acp-session".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    runtime
        .bind_live_acp_session(active_session.id, active_session.acp_session_id.clone())
        .await;

    // Hold the connection command stream open without completing the prompt,
    // matching a real ACP turn that is still in progress. Keep the previous
    // sender alive so the connection task stays wedged on its receiver.
    let (holding_tx, _holding_rx) = mpsc::channel(4);
    let _keep_alive = runtime
        .connection_manager
        .replace_command_sender(active_session.connection_id, holding_tx)
        .await;
    let active_prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: active_session.connection_id,
            session_id: active_session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "keep working".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();

    let new_session_id = AgentSessionId::new();
    let prepared = tokio::time::timeout(
        Duration::from_millis(100),
        runtime.prepare_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir,
            additional_directories: Vec::new(),
            session_id: new_session_id,
            acp_session_id: format!("pending-{new_session_id}"),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        }),
    )
    .await
    .expect("new session preparation must not block behind the active turn")
    .expect("new session preparation should use another connection");

    assert_ne!(prepared.session.connection_id, active_session.connection_id);
    let snapshot = runtime.snapshot().await;
    assert!(snapshot.prompts.iter().any(|prompt| {
        prompt.id == active_prompt.id && matches!(prompt.status, AgentPromptStatus::Running)
    }));
}

#[tokio::test]
async fn session_has_ready_connection_is_false_after_disconnect() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session = test_session(&runtime, workspace_id, "C:/ready-check", "acp-ready").await;
    assert!(runtime.session_has_ready_connection(session.id).await);
    runtime.disconnect(session.connection_id).await.unwrap();
    assert!(
        !runtime.session_has_ready_connection(session.id).await,
        "a retired connection must not count as live, so 继续 can resume this ACP session"
    );
}

#[tokio::test]
async fn cancelling_connection_is_not_reused_so_resume_keeps_this_session_id() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let working_dir = "C:/cancel-reuse";
    let session = test_session(&runtime, workspace_id, working_dir, "acp-a").await;
    let prompt = prompt_text(&runtime, &session, "task A").await;
    let (holding_tx, holding_rx) = mpsc::channel(4);
    drop(holding_rx);
    let _keep_alive = runtime
        .connection_manager
        .replace_command_sender(session.connection_id, holding_tx)
        .await;
    runtime
        .cancel_prompt(CancelAgentPromptInput {
            connection_id: session.connection_id,
            session_id: session.id,
            prompt_id: prompt.id,
        })
        .await
        .unwrap();
    assert!(
        !runtime.session_has_ready_connection(session.id).await,
        "a cancel handshake that has not settled must not look live"
    );

    let resumed = tokio::time::timeout(
        Duration::from_secs(10),
        runtime.resume_session(ResumeAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from(working_dir),
            additional_directories: Vec::new(),
            session_id: session.id,
            external_session_id: "acp-a".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        }),
    )
    .await
    .expect("resume must not wait for a dirty cancel handshake")
    .unwrap()
    .0;
    assert_eq!(resumed.acp_session_id, "acp-a");
    assert_ne!(resumed.connection_id, session.connection_id);

    let continued = prompt_text(&runtime, &resumed, "继续 A").await;
    assert!(matches!(continued.status, AgentPromptStatus::Running));
}

#[tokio::test]
async fn resume_session_updates_snapshot_with_external_session_id() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session_id = AgentSessionId::new();

    let resumed = runtime
        .resume_session(ResumeAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from("C:/work"),
            additional_directories: Vec::new(),
            session_id,
            external_session_id: "codex-session-123".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();

    assert_eq!(resumed.0.id, session_id);
    assert_eq!(resumed.0.acp_session_id, "codex-session-123");
    assert_eq!(resumed.0.status, AgentSessionStatus::Ready);
    assert_eq!(
        runtime
            .session_controls_snapshot(session_id)
            .await
            .expect("resumed session retains its controls"),
        AgentSessionControlsSnapshot::default()
    );
}

#[tokio::test]
async fn session_controls_snapshot_rejects_a_failed_connection() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session_id = AgentSessionId::new();
    let prepared = runtime
        .prepare_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from("C:/failed-connection"),
            additional_directories: Vec::new(),
            session_id,
            acp_session_id: String::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();

    runtime
        .state
        .write()
        .await
        .connections
        .get_mut(&prepared.session.connection_id)
        .expect("connection")
        .snapshot
        .status = AgentConnectionStatus::Failed;

    assert!(runtime.session_controls_snapshot(session_id).await.is_err());
}

#[tokio::test]
async fn session_controls_snapshot_keeps_a_recovering_connection() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session_id = AgentSessionId::new();
    let prepared = runtime
        .prepare_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from("C:/recovering-connection"),
            additional_directories: Vec::new(),
            session_id,
            acp_session_id: String::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();

    runtime
        .state
        .write()
        .await
        .connections
        .get_mut(&prepared.session.connection_id)
        .expect("connection")
        .snapshot
        .status = AgentConnectionStatus::Recovering;

    assert_eq!(
        runtime
            .session_controls_snapshot(session_id)
            .await
            .expect("recovering bind still has controls"),
        prepared.controls
    );
}

#[tokio::test]
async fn acp_session_identity_keeps_local_and_external_ids_distinct() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let local_session_id = AgentSessionId::new();

    let (session, _strategy) = runtime
        .resume_session(ResumeAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from("C:/work"),
            additional_directories: Vec::new(),
            session_id: local_session_id,
            external_session_id: "external-acp-session".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();

    assert_eq!(session.id, local_session_id);
    assert_ne!(session.id.to_string(), session.acp_session_id);
    assert_eq!(session.acp_session_id, "external-acp-session");
    assert!(runtime.has_bound_acp_session(local_session_id).await);
}

#[tokio::test]
async fn concurrent_sessions_resume_their_own_acp_identities_after_disconnect() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let working_dir = PathBuf::from("C:/shared-workspace");
    let session_a = AgentSessionId::new();
    let session_b = AgentSessionId::new();

    let prepared_a = runtime
        .prepare_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: working_dir.clone(),
            additional_directories: Vec::new(),
            session_id: session_a,
            acp_session_id: "pending-a".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    let prepared_b = runtime
        .prepare_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: working_dir.clone(),
            additional_directories: Vec::new(),
            session_id: session_b,
            acp_session_id: "pending-b".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    assert_ne!(
        prepared_a.session.connection_id,
        prepared_b.session.connection_id
    );
    assert_ne!(
        prepared_a.session.acp_session_id,
        prepared_b.session.acp_session_id
    );

    runtime
        .discard_connection(prepared_a.session.connection_id)
        .await
        .unwrap();
    runtime
        .discard_connection(prepared_b.session.connection_id)
        .await
        .unwrap();
    assert!(!runtime.has_bound_acp_session(session_a).await);
    assert!(!runtime.has_bound_acp_session(session_b).await);
    assert!(!runtime.has_live_agent_process(session_a).await);
    assert!(!runtime.has_live_agent_process(session_b).await);

    let resumed_a = runtime
        .resume_session(ResumeAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: working_dir.clone(),
            additional_directories: Vec::new(),
            session_id: session_a,
            external_session_id: "acp-session-a".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    let resumed_b = runtime
        .resume_session(ResumeAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir,
            additional_directories: Vec::new(),
            session_id: session_b,
            external_session_id: "acp-session-b".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();

    assert_eq!(resumed_a.0.acp_session_id, "acp-session-a");
    assert_eq!(resumed_b.0.acp_session_id, "acp-session-b");
    assert_ne!(resumed_a.0.connection_id, resumed_b.0.connection_id);
    assert!(runtime.has_bound_acp_session(session_a).await);
    assert!(runtime.has_bound_acp_session(session_b).await);
}

#[tokio::test]
async fn set_agent_auto_approve_mode_propagates_to_all_live_connections_of_agent() {
    assert!(super::connection_agent_matches(
        &AgentId::parse("claude_code").unwrap(),
        &AgentId::parse("claude-code").unwrap(),
    ));
    assert!(super::connection_agent_matches(
        &AgentId::parse("antigravity").unwrap(),
        &AgentId::parse("gemini").unwrap(),
    ));
    assert!(!super::connection_agent_matches(
        &AgentId::parse("codex").unwrap(),
        &AgentId::parse("gemini").unwrap(),
    ));

    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let codex_a = test_session(&runtime, workspace_id, "C:/w-a", "acp-a").await;
    let codex_b = test_session(&runtime, workspace_id, "C:/w-b", "acp-b").await;
    let claude_yolo = runtime
        .ensure_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("claude_code").unwrap(),
            launch_lock: SessionLaunchLock {
                agent_id: AgentId::parse("claude_code").unwrap(),
                ..test_launch_lock()
            },
            workspace_id,
            working_dir: PathBuf::from("C:/w-c"),
            additional_directories: Vec::new(),
            session_id: AgentSessionId::new(),
            acp_session_id: "acp-c".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Yolo,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    let gemini_off = runtime
        .ensure_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("gemini").unwrap(),
            launch_lock: SessionLaunchLock {
                agent_id: AgentId::parse("gemini").unwrap(),
                ..test_launch_lock()
            },
            workspace_id,
            working_dir: PathBuf::from("C:/w-d"),
            additional_directories: Vec::new(),
            session_id: AgentSessionId::new(),
            acp_session_id: "acp-d".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();

    runtime
        .set_agent_auto_approve_mode(
            &AgentId::parse("codex").unwrap(),
            AgentAutoApproveMode::AllowAlways,
        )
        .await;
    runtime
        .set_agent_auto_approve_mode(
            &AgentId::parse("claude-code").unwrap(),
            AgentAutoApproveMode::AllowAlways,
        )
        .await;

    let state = runtime.state.read().await;
    assert_eq!(
        state
            .connections
            .get(&codex_a.connection_id)
            .unwrap()
            .launch
            .auto_approve_mode,
        AgentAutoApproveMode::AllowAlways
    );
    assert_eq!(
        state
            .connections
            .get(&codex_b.connection_id)
            .unwrap()
            .launch
            .auto_approve_mode,
        AgentAutoApproveMode::AllowAlways
    );
    assert_eq!(
        state
            .connections
            .get(&claude_yolo.connection_id)
            .unwrap()
            .launch
            .auto_approve_mode,
        AgentAutoApproveMode::Yolo,
        "AllowAlways must not downgrade an existing Yolo connection"
    );
    assert_eq!(
        state
            .connections
            .get(&gemini_off.connection_id)
            .unwrap()
            .launch
            .auto_approve_mode,
        AgentAutoApproveMode::Off
    );
}

#[tokio::test]
async fn prepare_session_retries_on_fresh_connection_when_antigravity_returns_no_models() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session_id = AgentSessionId::new();
    let agent_id = AgentId::parse("antigravity").unwrap();
    let mut launch_lock = test_launch_lock();
    launch_lock.agent_id = agent_id.clone();
    let input = EnsureAgentSessionInput {
        agent_id,
        launch_lock,
        workspace_id,
        working_dir: PathBuf::from("C:/antigravity-no-models-prepare"),
        additional_directories: Vec::new(),
        session_id,
        acp_session_id: format!("pending-{session_id}"),
        auto_approve_mode: AgentAutoApproveMode::Off,
        env: HashMap::new(),
        preferences: Default::default(),
    };
    let initial = runtime.ensure_session(input.clone()).await.unwrap();
    let failed_connection_id = initial.connection_id;

    let (mock_tx, mut mock_rx) = mpsc::channel(1);
    let _ = runtime
        .connection_manager
        .replace_command_sender(failed_connection_id, mock_tx)
        .await;
    tokio::spawn(async move {
        if let Some(AgentConnectionCommand::PrepareSession { result_tx, .. }) =
            mock_rx.recv().await
        {
            let _ = result_tx.send(Err(AgentError::Runtime(
                "ACP session preparation failed: Internal error: \"Antigravity returned no models. Check the active account or gateway in Settings.\"".into(),
            )));
        }
    });

    let recovered = runtime
        .prepare_session(input)
        .await
        .expect("prepare_session should retire the poisoned connection and retry on a fresh one");

    assert_ne!(recovered.session.connection_id, failed_connection_id);
    assert!(recovered.session.acp_session_id.starts_with("inmem-"));
    assert_eq!(runtime.connection_manager.list_connections().await.len(), 1);
}

#[tokio::test]
async fn resume_session_retries_on_fresh_connection_when_antigravity_returns_no_models() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session_id = AgentSessionId::new();
    let external_session_id = "ad1bf644-89d7-4531-9f6a-f80cdb567bb3".to_string();
    let agent_id = AgentId::parse("antigravity").unwrap();
    let mut launch_lock = test_launch_lock();
    launch_lock.agent_id = agent_id.clone();

    let initial = runtime
        .ensure_session(EnsureAgentSessionInput {
            agent_id: agent_id.clone(),
            launch_lock: launch_lock.clone(),
            workspace_id,
            working_dir: PathBuf::from("C:/antigravity-no-models-resume"),
            additional_directories: Vec::new(),
            session_id,
            acp_session_id: external_session_id.clone(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    let failed_connection_id = initial.connection_id;

    let (mock_tx, mut mock_rx) = mpsc::channel(1);
    let _ = runtime
        .connection_manager
        .replace_command_sender(failed_connection_id, mock_tx)
        .await;
    tokio::spawn(async move {
        if let Some(AgentConnectionCommand::ResumeSession { result_tx, .. }) = mock_rx.recv().await
        {
            let _ = result_tx.send(Err(AgentError::Runtime(
                "ACP session/resume failed: Internal error: \"Antigravity returned no models. Check the active account or gateway in Settings.\"".into(),
            )));
        }
    });

    let (recovered, _strategy) = runtime
        .resume_session(ResumeAgentSessionInput {
            agent_id,
            launch_lock,
            workspace_id,
            working_dir: PathBuf::from("C:/antigravity-no-models-resume"),
            additional_directories: Vec::new(),
            session_id,
            external_session_id: external_session_id.clone(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .expect("resume_session should retire the poisoned connection and retry on a fresh one");

    assert_ne!(recovered.connection_id, failed_connection_id);
    assert_eq!(recovered.acp_session_id, external_session_id);
    assert_eq!(runtime.connection_manager.list_connections().await.len(), 1);
}
