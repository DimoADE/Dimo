use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use chrono::Utc;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::*;
use crate::{
    AgentAutoApproveMode, AgentConnectionManagerEvent, AgentConnectionSnapshot, AgentContentBlock,
    AgentErrorEvent, AgentEvent, AgentId, AgentPromptFinished, AgentPromptId, AgentPromptSnapshot,
    AgentPromptStatus, AgentSessionStatus, QueueTransition, state::AgentConnectionStatus,
};

#[tokio::test]
async fn runtime_cancels_active_prompt_and_advances_queue() {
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
    let first = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "first".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();
    let second = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "second".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();

    assert!(matches!(second.status, AgentPromptStatus::Queued));
    runtime
        .cancel_prompt(CancelAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            prompt_id: first.id,
        })
        .await
        .unwrap();

    let session_id = session.id;
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let snapshot = runtime.snapshot().await;
            let session = snapshot
                .sessions
                .iter()
                .find(|candidate| candidate.id == session_id)
                .unwrap();
            if session.active_prompt_id == Some(second.id) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("queued prompt should become active after the cancelled prompt finishes");

    let snapshot = runtime.snapshot().await;
    let session = snapshot
        .sessions
        .iter()
        .find(|candidate| candidate.id == session_id)
        .unwrap();
    assert_eq!(session.active_prompt_id, Some(second.id));
    assert!(session.queued_prompt_ids.is_empty());
    assert!(
        sink.events.lock().unwrap().iter().all(|envelope| {
            !matches!(
                &envelope.event,
                AgentEvent::RawAcpDiagnostic { raw }
                    if raw.get("kind").and_then(serde_json::Value::as_str)
                        == Some("prompt_cancel_requested")
            )
        }),
        "cancel handshake must not emit a user-visible diagnostic"
    );
}

#[tokio::test]
async fn runtime_cancel_of_the_only_prompt_emits_prompt_finished() {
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
                text: "only".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();

    runtime
        .cancel_prompt(CancelAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            prompt_id: prompt.id,
        })
        .await
        .unwrap();

    let snapshot = runtime.snapshot().await;
    let session = snapshot
        .sessions
        .iter()
        .find(|candidate| candidate.id == session.id)
        .unwrap();
    assert_eq!(session.active_prompt_id, None);
    assert!(sink.events.lock().unwrap().iter().any(|envelope| {
        matches!(
            &envelope.event,
            AgentEvent::PromptFinished { finished }
                if finished.prompt_id == prompt.id
                    && finished.stop_reason.as_deref() == Some("cancelled")
        )
    }));
}

#[tokio::test]
async fn runtime_disconnects_connection_and_emits_snapshot() {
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

    let disconnected = runtime.disconnect(connection.id).await.unwrap();

    assert_eq!(disconnected.status, AgentConnectionStatus::Disconnected);
    let snapshot = runtime.snapshot().await;
    assert_eq!(
        snapshot
            .connections
            .iter()
            .find(|candidate| candidate.id == connection.id)
            .unwrap()
            .status,
        AgentConnectionStatus::Disconnected
    );
    assert!(sink.events.lock().unwrap().iter().any(|event| {
        matches!(
            event.event,
            AgentEvent::ConnectionStatusChanged { ref snapshot }
                if snapshot.status == AgentConnectionStatus::Disconnected
        )
    }));
}

#[tokio::test]
async fn no_response_regressions_message_output_remains_visible() {
    let sink = Arc::new(RecordingSink {
        events: Mutex::new(Vec::new()),
    });
    let runtime = AgentRuntime::new_with_driver(sink.clone(), false);
    let (_connection, _session, prompt) =
        create_running_prompt(&runtime, "visible fake ACP output").await;

    let event = wait_for_recorded_event(&sink, |envelope| {
        matches!(
            &envelope.event,
            AgentEvent::MessageChunk {
                content: AgentContentBlock::Text { text }
            } if text == "visible fake ACP output"
        )
    })
    .await;

    assert_eq!(event.session_id, Some(prompt.session_id));
    tokio::time::sleep(Duration::from_millis(20)).await;
    let visible_chunks = sink
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|envelope| {
            matches!(
                &envelope.event,
                AgentEvent::MessageChunk {
                    content: AgentContentBlock::Text { text }
                } if text == "visible fake ACP output"
            )
        })
        .count();
    assert_eq!(visible_chunks, 1);
}

#[tokio::test]
async fn connection_closed_error_fails_the_in_flight_prompt() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let (connection, session, active_prompt, queued_prompt) =
        create_running_prompt_pair(&runtime).await;
    let message = "Agent connection closed before the turn completed.";

    let mut state = runtime.state.write().await;
    AgentRuntime::apply_manager_event_locked(
        &mut state,
        &AgentConnectionManagerEvent {
            connection_id: connection.id,
            session_id: Some(session.id),
            prompt_id: Some(active_prompt.id),
            event: AgentEvent::Error {
                error: AgentErrorEvent {
                    message: message.to_string(),
                    code: Some("connection_closed".to_string()),
                    raw: None,
                },
            },
        },
    );
    drop(state);

    let snapshot = runtime.snapshot().await;
    assert_prompt_failed(&snapshot, active_prompt.id, message);
    assert_prompt_failed(&snapshot, queued_prompt.id, message);
    let session = snapshot
        .sessions
        .iter()
        .find(|candidate| candidate.id == session.id)
        .unwrap();
    assert_eq!(session.status, AgentSessionStatus::Failed);
    assert_eq!(session.active_prompt_id, None);
    assert!(session.queued_prompt_ids.is_empty());
}

#[tokio::test]
async fn reserved_prompt_keeps_its_id_and_never_recovers_an_uncertain_request() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let (connection, session, prior) = create_running_prompt(&runtime, "prior").await;
    runtime
        .cancel_prompt(CancelAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            prompt_id: prior.id,
        })
        .await
        .unwrap();
    let id = AgentPromptId::new();
    let input = SendAgentPromptInput {
        connection_id: connection.id,
        session_id: session.id,
        blocks: vec![AgentContentBlock::Text {
            text: "durable request".into(),
        }],
        mode_override: None,
        config_overrides: Vec::new(),
    };
    let prompt = runtime
        .send_reserved_prompt(id, input.clone(), None)
        .await
        .unwrap();
    assert_eq!(prompt.id, id);
    assert!(runtime.send_reserved_prompt(id, input, None).await.is_err());
}

#[tokio::test]
async fn agent_connection_lost_after_partial_output_is_not_auto_recovered_and_evicts_dead_connection()
 {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let (connection, session, active_prompt, queued_prompt) =
        create_running_prompt_pair(&runtime).await;
    {
        let mut state = runtime.state.write().await;
        AgentRuntime::queue_envelope_locked(
            &mut state,
            connection.id,
            Some(session.id),
            AgentEvent::MessageChunk {
                content: AgentContentBlock::Text {
                    text: "partial output".to_string(),
                },
            },
        );
    }
    let message = "Session not found: 5b6593fa-0136-4a76-bfaa-92cb4412aa06";
    let error_event = AgentConnectionManagerEvent {
        connection_id: connection.id,
        session_id: Some(session.id),
        prompt_id: Some(active_prompt.id),
        event: AgentEvent::Error {
            error: AgentErrorEvent {
                message: message.to_string(),
                code: Some("agent_connection_lost".to_string()),
                raw: None,
            },
        },
    };

    let failed_conn = AgentConnectionSnapshot {
        status: AgentConnectionStatus::Failed,
        status_message: Some(message.to_string()),
        updated_at: Utc::now(),
        ..connection.clone()
    };
    {
        let mut state = runtime.state.write().await;
        AgentRuntime::apply_manager_event_locked(
            &mut state,
            &AgentConnectionManagerEvent {
                connection_id: connection.id,
                session_id: None,
                prompt_id: None,
                event: AgentEvent::ConnectionStatusChanged {
                    snapshot: failed_conn,
                },
            },
        );
        AgentRuntime::apply_manager_event_locked(&mut state, &error_event);
    }

    let snapshot = runtime.snapshot().await;
    assert_prompt_failed(&snapshot, active_prompt.id, message);
    assert_prompt_failed(&snapshot, queued_prompt.id, message);
    let session_after = snapshot
        .sessions
        .iter()
        .find(|candidate| candidate.id == session.id)
        .unwrap();
    assert_eq!(session_after.status, AgentSessionStatus::Failed);
    assert_eq!(session_after.active_prompt_id, None);
    assert!(
        !runtime.session_has_ready_connection(session.id).await,
        "connection must not look ready after agent_connection_lost so the next turn reconnects via session/load"
    );
}

#[tokio::test]
async fn no_response_regressions_no_output_prompt_failure_is_terminal() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let (connection, session, active_prompt, queued_prompt) =
        create_running_prompt_pair(&runtime).await;
    let message = "session/prompt failed before producing output";

    emit_manager_error(
        &runtime,
        connection.id,
        Some(session.id),
        Some(active_prompt.id),
        message,
    )
    .await;

    let snapshot = runtime.snapshot().await;
    assert_prompt_failed(&snapshot, active_prompt.id, message);
    let queued = snapshot
        .prompts
        .iter()
        .find(|candidate| candidate.id == queued_prompt.id)
        .unwrap();
    assert!(matches!(queued.status, AgentPromptStatus::Running));
    let session = snapshot
        .sessions
        .iter()
        .find(|candidate| candidate.id == session.id)
        .unwrap();
    assert_eq!(session.status, AgentSessionStatus::Running);
    assert_eq!(session.active_prompt_id, Some(queued_prompt.id));
    assert!(session.queued_prompt_ids.is_empty());
}

#[tokio::test]
async fn no_response_regressions_connection_failures_are_terminal() {
    for message in [
        "agent connection command channel closed",
        "ACP handshake timed out after 5s. No stderr captured.",
        "ACP child exited before producing output",
    ] {
        let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
        let (connection, session, active_prompt, queued_prompt) =
            create_running_prompt_pair(&runtime).await;
        let failed = AgentConnectionSnapshot {
            status: AgentConnectionStatus::Failed,
            status_message: Some(message.to_string()),
            updated_at: Utc::now(),
            ..connection.clone()
        };

        let mut state = runtime.state.write().await;
        AgentRuntime::apply_manager_event_locked(
            &mut state,
            &AgentConnectionManagerEvent {
                connection_id: connection.id,
                session_id: None,
                prompt_id: None,
                event: AgentEvent::ConnectionStatusChanged {
                    snapshot: failed.clone(),
                },
            },
        );
        AgentRuntime::apply_manager_event_locked(
            &mut state,
            &AgentConnectionManagerEvent {
                connection_id: connection.id,
                session_id: None,
                prompt_id: None,
                event: AgentEvent::Error {
                    error: AgentErrorEvent {
                        message: message.to_string(),
                        code: None,
                        raw: None,
                    },
                },
            },
        );
        drop(state);

        let snapshot = runtime.snapshot().await;
        let connection = snapshot
            .connections
            .iter()
            .find(|candidate| candidate.id == connection.id)
            .unwrap();
        assert_eq!(connection.status, AgentConnectionStatus::Failed);
        assert_eq!(connection.status_message.as_deref(), Some(message));
        let session = snapshot
            .sessions
            .iter()
            .find(|candidate| candidate.id == session.id)
            .unwrap();
        assert_eq!(session.status, AgentSessionStatus::Failed);
        assert_eq!(session.active_prompt_id, None);
        assert!(session.queued_prompt_ids.is_empty());
        assert_prompt_failed(&snapshot, active_prompt.id, message);
        assert_prompt_failed(&snapshot, queued_prompt.id, message);
    }
}

#[tokio::test]
async fn manager_connection_failure_marks_sessions_and_prompts_failed() {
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
        .new_session(connection.id, "acp-session")
        .await
        .unwrap();
    runtime
        .bind_live_acp_session(session.id, session.acp_session_id.clone())
        .await;
    let active_prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "active".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();
    let queued_prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "queued".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();
    let message = "ACP child exited before handshake".to_string();
    let failed_snapshot = AgentConnectionSnapshot {
        status: AgentConnectionStatus::Failed,
        status_message: Some(message.clone()),
        updated_at: Utc::now(),
        ..connection
    };

    let mut state = runtime.state.write().await;
    AgentRuntime::apply_manager_event_locked(
        &mut state,
        &AgentConnectionManagerEvent {
            connection_id: failed_snapshot.id,
            session_id: None,
            prompt_id: None,
            event: AgentEvent::ConnectionStatusChanged {
                snapshot: failed_snapshot.clone(),
            },
        },
    );
    AgentRuntime::apply_manager_event_locked(
        &mut state,
        &AgentConnectionManagerEvent {
            connection_id: failed_snapshot.id,
            session_id: None,
            prompt_id: None,
            event: AgentEvent::Error {
                error: AgentErrorEvent {
                    message: message.clone(),
                    code: None,
                    raw: None,
                },
            },
        },
    );
    drop(state);

    let snapshot = runtime.snapshot().await;
    let connection_snapshot = snapshot
        .connections
        .iter()
        .find(|candidate| candidate.id == failed_snapshot.id)
        .unwrap();
    assert_eq!(connection_snapshot.status, AgentConnectionStatus::Failed);
    assert_eq!(
        connection_snapshot.status_message.as_deref(),
        Some(message.as_str())
    );

    let session_snapshot = snapshot
        .sessions
        .iter()
        .find(|candidate| candidate.id == session.id)
        .unwrap();
    assert_eq!(session_snapshot.status, AgentSessionStatus::Failed);
    assert_eq!(session_snapshot.active_prompt_id, None);
    assert!(session_snapshot.queued_prompt_ids.is_empty());

    for prompt_id in [active_prompt.id, queued_prompt.id] {
        let prompt = snapshot
            .prompts
            .iter()
            .find(|candidate| candidate.id == prompt_id)
            .unwrap();
        assert!(matches!(
            prompt.status,
            AgentPromptStatus::Failed { ref message } if message == "ACP child exited before handshake"
        ));
    }
}

#[tokio::test]
async fn manager_prompt_error_fails_prompt_and_advances_queue() {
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
        .new_session(connection.id, "acp-session")
        .await
        .unwrap();
    runtime
        .bind_live_acp_session(session.id, session.acp_session_id.clone())
        .await;
    let active_prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "active".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();
    let queued_prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: connection.id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "queued".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();

    let mut state = runtime.state.write().await;
    AgentRuntime::apply_manager_event_locked(
        &mut state,
        &AgentConnectionManagerEvent {
            connection_id: connection.id,
            session_id: Some(session.id),
            prompt_id: Some(active_prompt.id),
            event: AgentEvent::Error {
                error: AgentErrorEvent {
                    message: "internal error".to_string(),
                    code: None,
                    raw: None,
                },
            },
        },
    );
    drop(state);

    let snapshot = runtime.snapshot().await;
    let failed_prompt = snapshot
        .prompts
        .iter()
        .find(|candidate| candidate.id == active_prompt.id)
        .unwrap();
    assert!(matches!(
        failed_prompt.status,
        AgentPromptStatus::Failed { ref message } if message == "internal error"
    ));

    let session_snapshot = snapshot
        .sessions
        .iter()
        .find(|candidate| candidate.id == session.id)
        .unwrap();
    assert_eq!(session_snapshot.active_prompt_id, Some(queued_prompt.id));
    assert_eq!(session_snapshot.status, AgentSessionStatus::Running);
    assert!(session_snapshot.queued_prompt_ids.is_empty());
}

#[tokio::test]
async fn manager_pump_dispatches_next_prompt_only_after_active_terminal_event() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let (connection, session, active_prompt, queued_prompt) =
        create_running_prompt_pair(&runtime).await;

    let mut state = runtime.state.write().await;
    let chunk_event = AgentConnectionManagerEvent {
        connection_id: connection.id,
        session_id: Some(session.id),
        prompt_id: None,
        event: AgentEvent::MessageChunk {
            content: AgentContentBlock::Text {
                text: "streaming".to_string(),
            },
        },
    };
    let active_before = AgentRuntime::active_prompt_for_manager_event_locked(&state, &chunk_event);
    AgentRuntime::apply_manager_event_locked(&mut state, &chunk_event);
    assert!(
        AgentRuntime::prompt_to_dispatch_after_manager_event_locked(
            &state,
            &chunk_event,
            active_before
        )
        .is_none()
    );

    let finished_event = AgentConnectionManagerEvent {
        connection_id: connection.id,
        session_id: Some(session.id),
        prompt_id: Some(active_prompt.id),
        event: AgentEvent::PromptFinished {
            finished: AgentPromptFinished {
                prompt_id: active_prompt.id,
                stop_reason: Some("end_turn".to_string()),
                usage: None,
            },
        },
    };
    let active_before =
        AgentRuntime::active_prompt_for_manager_event_locked(&state, &finished_event);
    AgentRuntime::apply_manager_event_locked(&mut state, &finished_event);
    let next_prompt = AgentRuntime::prompt_to_dispatch_after_manager_event_locked(
        &state,
        &finished_event,
        active_before,
    )
    .expect("active terminal event should dispatch the queued prompt");

    assert_eq!(next_prompt.0, session.id);
    assert_eq!(next_prompt.1, queued_prompt.id);
    assert_eq!(
        next_prompt.2,
        vec![AgentContentBlock::Text {
            text: "queued prompt".to_string(),
        }]
    );
}

#[tokio::test]
async fn concurrent_hanging_prompts_stay_isolated_and_cancel_settles_them() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let working_dir = "C:/shared-concurrent";
    let session_a = test_session(&runtime, workspace_id, working_dir, "acp-a").await;
    let session_b = test_session(&runtime, workspace_id, working_dir, "acp-b").await;
    assert_ne!(session_a.connection_id, session_b.connection_id);

    let prompt_a = prompt_text(&runtime, &session_a, "task A").await;
    let prompt_b = prompt_text(&runtime, &session_b, "task B").await;
    let snapshot = runtime.snapshot().await;
    assert!(snapshot.prompts.iter().any(|prompt| {
        prompt.id == prompt_a.id && matches!(prompt.status, AgentPromptStatus::Running)
    }));
    assert!(snapshot.prompts.iter().any(|prompt| {
        prompt.id == prompt_b.id && matches!(prompt.status, AgentPromptStatus::Running)
    }));

    runtime
        .cancel_prompt(CancelAgentPromptInput {
            connection_id: session_a.connection_id,
            session_id: session_a.id,
            prompt_id: prompt_a.id,
        })
        .await
        .unwrap();
    runtime
        .cancel_prompt(CancelAgentPromptInput {
            connection_id: session_b.connection_id,
            session_id: session_b.id,
            prompt_id: prompt_b.id,
        })
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    loop {
        let snapshot = runtime.snapshot().await;
        let settled = |prompt_id| {
            snapshot.prompts.iter().any(|prompt| {
                prompt.id == prompt_id
                    && matches!(
                        &prompt.status,
                        AgentPromptStatus::Completed { stop_reason }
                            if stop_reason.as_deref() == Some("cancelled")
                    )
            })
        };
        if settled(prompt_a.id) && settled(prompt_b.id) {
            break;
        }
        if tokio::time::Instant::now() > deadline {
            panic!("concurrent hanging prompts must leave 生成中 after stop");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn stop_then_resume_does_not_swap_sibling_session_context() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let working_dir = "C:/shared-resume-isolation";
    let session_a = test_session(&runtime, workspace_id, working_dir, "acp-a").await;
    let session_b = test_session(&runtime, workspace_id, working_dir, "acp-b").await;

    let prompt_a = prompt_text(&runtime, &session_a, "task A").await;
    let prompt_b = prompt_text(&runtime, &session_b, "task B").await;
    runtime
        .cancel_prompt(CancelAgentPromptInput {
            connection_id: session_a.connection_id,
            session_id: session_a.id,
            prompt_id: prompt_a.id,
        })
        .await
        .unwrap();
    runtime
        .cancel_prompt(CancelAgentPromptInput {
            connection_id: session_b.connection_id,
            session_id: session_b.id,
            prompt_id: prompt_b.id,
        })
        .await
        .unwrap();

    // Cancel-without-ack retires the dirty ACP process (ADR-0071). A leftover
    // Failed/Disconnected connection must not be treated as live, or 继续
    // cold-starts `session/new` in the shared workspace and can load B.
    runtime.disconnect(session_a.connection_id).await.unwrap();
    runtime.disconnect(session_b.connection_id).await.unwrap();
    assert!(!runtime.session_has_ready_connection(session_a.id).await);
    assert!(!runtime.session_has_ready_connection(session_b.id).await);

    let resumed_a = runtime
        .resume_session(ResumeAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from(working_dir),
            additional_directories: Vec::new(),
            session_id: session_a.id,
            external_session_id: "acp-a".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap()
        .0;
    let resumed_b = runtime
        .resume_session(ResumeAgentSessionInput {
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id,
            working_dir: PathBuf::from(working_dir),
            additional_directories: Vec::new(),
            session_id: session_b.id,
            external_session_id: "acp-b".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap()
        .0;
    assert_eq!(resumed_a.acp_session_id, "acp-a");
    assert_eq!(resumed_b.acp_session_id, "acp-b");
    assert_ne!(resumed_a.connection_id, resumed_b.connection_id);

    let mut events = runtime.subscribe_events();
    prompt_text(&runtime, &resumed_a, "继续 A").await;
    prompt_text(&runtime, &resumed_b, "继续 B").await;

    let mut chunk_a = None;
    let mut chunk_b = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while chunk_a.is_none() || chunk_b.is_none() {
        let envelope = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("continue prompts must produce isolated chunks")
            .expect("runtime event channel must stay open");
        let AgentEvent::MessageChunk {
            content: AgentContentBlock::Text { text },
        } = envelope.event
        else {
            continue;
        };
        if envelope.session_id == Some(session_a.id) {
            chunk_a = Some(text);
        } else if envelope.session_id == Some(session_b.id) {
            chunk_b = Some(text);
        }
    }
    assert_eq!(chunk_a.as_deref(), Some("继续 A"));
    assert_eq!(chunk_b.as_deref(), Some("继续 B"));
}

#[tokio::test]
async fn disconnect_aborts_a_wedged_connection_task() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session = test_session(&runtime, workspace_id, "C:/wedge", "acp-wedge").await;
    let (holding_tx, _holding_rx) = mpsc::channel(4);
    let _keep_alive = runtime
        .connection_manager
        .replace_command_sender(session.connection_id, holding_tx)
        .await;

    tokio::time::timeout(
        Duration::from_secs(10),
        runtime.disconnect(session.connection_id),
    )
    .await
    .expect("disconnect must not wait forever for a wedged ACP task")
    .unwrap();
    assert!(!runtime.session_has_ready_connection(session.id).await);
}

#[tokio::test]
async fn failed_prompt_emits_terminal_event_contract() {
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

    let mut state = runtime.state.write().await;
    AgentRuntime::apply_manager_event_locked(
        &mut state,
        &AgentConnectionManagerEvent {
            connection_id: connection.id,
            session_id: Some(session.id),
            prompt_id: Some(prompt.id),
            event: AgentEvent::Error {
                error: AgentErrorEvent {
                    message: "prompt failed".to_string(),
                    code: None,
                    raw: None,
                },
            },
        },
    );
    drop(state);

    let snapshot = runtime.snapshot().await;
    let prompt = snapshot
        .prompts
        .iter()
        .find(|candidate| candidate.id == prompt.id)
        .unwrap();
    assert!(matches!(
        prompt.status,
        AgentPromptStatus::Failed { ref message } if message == "prompt failed"
    ));
}

#[tokio::test]
async fn user_prompt_queues_during_background_compact_and_promotes_on_completion() {
    let sink = Arc::new(RecordingSink {
        events: Mutex::new(Vec::new()),
    });
    let runtime = AgentRuntime::new_with_driver(sink.clone(), false);
    let (connection_id, session) = prepare_bound_session(&runtime).await;

    // Simulate an active background `/compact` dispatched on the session.
    let compact_prompt_id = AgentPromptId::new();
    {
        let mut state = runtime.state.write().await;
        let now = Utc::now();
        let runtime_session = state.sessions.get_mut(&session.id).unwrap();
        assert!(matches!(
            runtime_session.queue.submit(compact_prompt_id),
            QueueTransition::Started { .. }
        ));
        runtime_session.snapshot.active_prompt_id = Some(compact_prompt_id);
        runtime_session.snapshot.queued_prompt_ids.clear();
        runtime_session.snapshot.status = AgentSessionStatus::Running;
        runtime_session.snapshot.updated_at = now;
        state.prompts.insert(
            compact_prompt_id,
            AgentPromptSnapshot {
                id: compact_prompt_id,
                session_id: session.id,
                status: AgentPromptStatus::Running,
                text_preview: "/compact".to_string(),
                created_at: now,
                updated_at: now,
            },
        );
        state.background_compactions.insert(compact_prompt_id);
    }

    // Sending a user prompt during active background `/compact` must queue rather than reject/drop.
    let user_prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "follow-up during compact".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .unwrap();
    assert!(matches!(user_prompt.status, AgentPromptStatus::Queued));

    let mid_snapshot = runtime.snapshot().await;
    let mid_session = mid_snapshot
        .sessions
        .iter()
        .find(|s| s.id == session.id)
        .unwrap();
    assert_eq!(mid_session.active_prompt_id, Some(compact_prompt_id));
    assert_eq!(mid_session.queued_prompt_ids, vec![user_prompt.id]);

    // Completing the background `/compact` must promote and schedule the queued user prompt.
    let next_prompt = {
        let mut state = runtime.state.write().await;
        let event = AgentConnectionManagerEvent {
            connection_id,
            session_id: Some(session.id),
            prompt_id: Some(compact_prompt_id),
            event: AgentEvent::PromptFinished {
                finished: crate::AgentPromptFinished {
                    prompt_id: compact_prompt_id,
                    stop_reason: Some("end_turn".to_string()),
                    usage: None,
                },
            },
        };
        let active_before = AgentRuntime::active_prompt_for_manager_event_locked(&state, &event);
        assert_eq!(active_before, Some(compact_prompt_id));
        AgentRuntime::apply_manager_event_locked(&mut state, &event);
        let next = AgentRuntime::prompt_to_dispatch_after_manager_event_locked(
            &state,
            &event,
            active_before,
        );
        state.background_compactions.remove(&compact_prompt_id);
        next
    };

    let (next_session, next_id, next_blocks, _, _) =
        next_prompt.expect("queued user prompt must be dispatched once /compact settles");
    assert_eq!(next_session, session.id);
    assert_eq!(next_id, user_prompt.id);
    assert!(matches!(
        next_blocks.as_slice(),
        [AgentContentBlock::Text { text }] if text == "follow-up during compact"
    ));

    let post_snapshot = runtime.snapshot().await;
    let post_session = post_snapshot
        .sessions
        .iter()
        .find(|s| s.id == session.id)
        .unwrap();
    assert_eq!(post_session.active_prompt_id, Some(user_prompt.id));
    assert!(post_session.queued_prompt_ids.is_empty());
    let promoted_prompt = post_snapshot
        .prompts
        .iter()
        .find(|p| p.id == user_prompt.id)
        .unwrap();
    assert!(matches!(promoted_prompt.status, AgentPromptStatus::Running));
    assert!(
        !runtime
            .state
            .read()
            .await
            .background_compactions
            .contains(&compact_prompt_id)
    );
}

#[tokio::test]
async fn disconnect_fails_active_and_queued_prompts_clears_keepalive_and_fans_out_session_status() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session = test_session(&runtime, workspace_id, "C:/w-disc", "acp-disc").await;
    runtime
        .set_session_keepalive(session.id, true)
        .await
        .expect("register keepalive");
    assert!(
        runtime
            .keepalive_sessions
            .lock()
            .await
            .contains(&session.id)
    );

    let first = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: session.connection_id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "first".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect("send first prompt");
    let queued = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: session.connection_id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "second".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect("queue second prompt");

    let mut rx = runtime.event_tx.subscribe();
    runtime
        .disconnect(session.connection_id)
        .await
        .expect("disconnect");

    assert!(
        !runtime
            .keepalive_sessions
            .lock()
            .await
            .contains(&session.id),
        "disconnect must clear keepalive registrations for sessions on the connection"
    );
    let snapshot = runtime.snapshot().await;
    let updated_session = snapshot
        .sessions
        .iter()
        .find(|s| s.id == session.id)
        .expect("session present");
    assert_eq!(updated_session.active_prompt_id, None);
    assert!(updated_session.queued_prompt_ids.is_empty());
    let first_snap = snapshot
        .prompts
        .iter()
        .find(|p| p.id == first.id)
        .expect("first prompt");
    let queued_snap = snapshot
        .prompts
        .iter()
        .find(|p| p.id == queued.id)
        .expect("queued prompt");
    assert!(matches!(
        first_snap.status,
        AgentPromptStatus::Failed { .. }
    ));
    assert!(matches!(
        queued_snap.status,
        AgentPromptStatus::Failed { .. }
    ));

    let mut saw_session_disconnected = false;
    while let Ok(env) = rx.try_recv() {
        if env.session_id == Some(session.id)
            && matches!(
                env.event,
                AgentEvent::ConnectionStatusChanged {
                    snapshot: AgentConnectionSnapshot {
                        status: AgentConnectionStatus::Disconnected,
                        ..
                    }
                }
            )
        {
            saw_session_disconnected = true;
        }
    }
    assert!(
        saw_session_disconnected,
        "disconnect must fan out ConnectionStatusChanged with session_id"
    );
}

#[tokio::test]
async fn cancel_prompt_settles_locally_when_connection_already_gone() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session = test_session(&runtime, workspace_id, "C:/w-cancel", "acp-cancel").await;
    let first = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: session.connection_id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "running".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect("send active prompt");
    let queued = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: session.connection_id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "queued".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect("queue follow-up");

    // Drop the underlying transport connection while runtime state still has the active prompt.
    let _ = runtime
        .connection_manager
        .disconnect(session.connection_id)
        .await;

    runtime
        .cancel_prompt(CancelAgentPromptInput {
            connection_id: session.connection_id,
            session_id: session.id,
            prompt_id: first.id,
        })
        .await
        .expect("cancel_prompt must succeed when connection is already gone");

    let snapshot = runtime.snapshot().await;
    let updated_session = snapshot
        .sessions
        .iter()
        .find(|s| s.id == session.id)
        .expect("session present");
    assert_eq!(updated_session.active_prompt_id, None);
    assert!(updated_session.queued_prompt_ids.is_empty());
    let first_snap = snapshot
        .prompts
        .iter()
        .find(|p| p.id == first.id)
        .expect("first prompt");
    assert!(matches!(
        first_snap.status,
        AgentPromptStatus::Completed {
            stop_reason: Some(ref reason)
        } if reason == "cancelled"
    ));
    let queued_snap = snapshot
        .prompts
        .iter()
        .find(|p| p.id == queued.id)
        .expect("queued prompt");
    assert!(matches!(
        queued_snap.status,
        AgentPromptStatus::Failed { .. }
    ));
}

#[tokio::test]
async fn manager_disconnected_event_settles_stranded_active_prompts() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let workspace_id = Uuid::new_v4();
    let session = test_session(&runtime, workspace_id, "C:/w-drop", "acp-drop").await;
    let prompt = runtime
        .send_prompt(SendAgentPromptInput {
            connection_id: session.connection_id,
            session_id: session.id,
            blocks: vec![AgentContentBlock::Text {
                text: "in flight".to_string(),
            }],
            mode_override: None,
            config_overrides: Vec::new(),
        })
        .await
        .expect("send prompt");

    let mut state = runtime.state.write().await;
    let event = AgentConnectionManagerEvent {
        connection_id: session.connection_id,
        session_id: None,
        prompt_id: None,
        event: AgentEvent::ConnectionStatusChanged {
            snapshot: AgentConnectionSnapshot {
                id: session.connection_id,
                agent_id: AgentId::parse("codex").unwrap(),
                workspace_id,
                status: AgentConnectionStatus::Disconnected,
                working_dir: "C:/w-drop".to_string(),
                status_message: Some("transport EOF".to_string()),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            },
        },
    };
    AgentRuntime::apply_manager_event_locked(&mut state, &event);
    let updated_session = state.sessions.get(&session.id).expect("session exists");
    assert_eq!(updated_session.snapshot.active_prompt_id, None);
    assert!(updated_session.snapshot.queued_prompt_ids.is_empty());
    assert!(matches!(
        state.prompts.get(&prompt.id).unwrap().status,
        AgentPromptStatus::Failed { .. }
    ));
}
