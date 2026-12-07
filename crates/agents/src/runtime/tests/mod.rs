mod event_sink_and_snapshot;
mod prompt_and_failure;
mod session_lifecycle;

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Mutex,
    time::Duration,
};

use chrono::Utc;
use uuid::Uuid;

use super::*;
use crate::{
    AgentAutoApproveMode, AgentConnectionId, AgentConnectionManagerEvent, AgentConnectionSnapshot,
    AgentContentBlock, AgentErrorEvent, AgentEvent, AgentEventEnvelope, AgentId, AgentPromptId,
    AgentPromptSnapshot, AgentPromptStatus, AgentSessionId, AgentSessionSnapshot,
    SessionLaunchLock,
    runtime::{connections::connection_agent_matches, state_ops::preview_text},
};

fn test_envelope(event: AgentEvent) -> AgentEventEnvelope {
    AgentEventEnvelope {
        sequence: 1,
        workspace_id: Uuid::nil(),
        connection_id: AgentConnectionId::new(),
        session_id: None,
        event,
        created_at: Utc::now(),
    }
}

struct RecordingSink {
    events: Mutex<Vec<AgentEventEnvelope>>,
}

impl RuntimeEventSink for RecordingSink {
    fn emit(&self, envelope: AgentEventEnvelope) {
        self.events.lock().unwrap().push(envelope);
    }
}

fn test_launch_lock() -> SessionLaunchLock {
    SessionLaunchLock {
        agent_id: AgentId::parse("codex").unwrap(),
        absolute_acp_program: PathBuf::from("/tmp/dimo-test-acp"),
        args: Vec::new(),
        env: BTreeMap::new(),
        runtime_version: "test-runtime".to_string(),
        acp_version: "test-acp".to_string(),
    }
}

async fn prepare_bound_session(
    runtime: &AgentRuntime,
) -> (AgentConnectionId, AgentSessionSnapshot) {
    let prepared = runtime
        .prepare_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id: Uuid::new_v4(),
            working_dir: PathBuf::from("C:/work"),
            additional_directories: Vec::new(),
            session_id: AgentSessionId::new(),
            acp_session_id: String::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    (prepared.session.connection_id, prepared.session)
}

async fn test_session(
    runtime: &AgentRuntime,
    workspace_id: Uuid,
    working_dir: &str,
    acp_session_id: &str,
) -> AgentSessionSnapshot {
    let session = runtime
        .ensure_session(EnsureAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from(working_dir),
            additional_directories: Vec::new(),
            session_id: AgentSessionId::new(),
            acp_session_id: acp_session_id.to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    runtime
        .bind_live_acp_session(session.id, acp_session_id.to_string())
        .await;
    session
}

async fn prompt_text(
    runtime: &AgentRuntime,
    session: &AgentSessionSnapshot,
    text: &str,
) -> AgentPromptSnapshot {
    runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: session.connection_id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: text.to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap()
}

async fn create_running_prompt(
    runtime: &AgentRuntime,
    text: &str,
) -> (
    AgentConnectionSnapshot,
    AgentSessionSnapshot,
    AgentPromptSnapshot,
) {
    let (connection_id, session) = prepare_bound_session(runtime).await;
    let connection = runtime
        .snapshot()
        .await
        .connections
        .into_iter()
        .find(|candidate| candidate.id == connection_id)
        .expect("prepared connection");
    let prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: text.to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();

    (connection, session, prompt)
}

async fn create_running_prompt_pair(
    runtime: &AgentRuntime,
) -> (
    AgentConnectionSnapshot,
    AgentSessionSnapshot,
    AgentPromptSnapshot,
    AgentPromptSnapshot,
) {
    let (connection, session, active_prompt) =
        create_running_prompt(runtime, "active prompt").await;
    let queued_prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "queued prompt".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();

    assert!(matches!(active_prompt.status, AgentPromptStatus::Running));
    assert!(matches!(queued_prompt.status, AgentPromptStatus::Queued));

    (connection, session, active_prompt, queued_prompt)
}

async fn emit_manager_error(
    runtime: &AgentRuntime,
    connection_id: AgentConnectionId,
    session_id: Option<AgentSessionId>,
    prompt_id: Option<AgentPromptId>,
    message: &str,
) {
    let mut state = runtime.state.write().await;
    AgentRuntime::apply_manager_event_locked(
        &mut state,
        &AgentConnectionManagerEvent {
            connection_id,
            session_id,
            prompt_id,
            event: AgentEvent::Error {
                error: AgentErrorEvent {
                    message: message.to_string(),
                    code: None,
                    raw: None,
                },
            },
        },
    );
}

fn assert_prompt_failed(
    snapshot: &RuntimeSnapshot,
    prompt_id: AgentPromptId,
    expected_message: &str,
) {
    let prompt = snapshot
        .prompts
        .iter()
        .find(|candidate| candidate.id == prompt_id)
        .unwrap();
    assert!(matches!(
        prompt.status,
        AgentPromptStatus::Failed { ref message } if message == expected_message
    ));
}

async fn wait_for_recorded_event(
    sink: &RecordingSink,
    predicate: impl Fn(&AgentEventEnvelope) -> bool,
) -> AgentEventEnvelope {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    loop {
        if let Some(event) = sink
            .events
            .lock()
            .unwrap()
            .iter()
            .find(|event| predicate(event))
            .cloned()
        {
            return event;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for recorded runtime event"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
