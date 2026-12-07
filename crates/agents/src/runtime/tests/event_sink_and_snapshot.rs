use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::Utc;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::*;
use crate::{
    AgentAutoApproveMode, AgentConnectionId, AgentConnectionLaunch, AgentContentBlock, AgentEvent,
    AgentEventEnvelope, AgentId, AgentPermissionId, AgentPermissionOption,
    AgentPermissionOptionKind, AgentPermissionRequest, AgentPromptId, AgentPromptQueue,
    AgentSessionControlsSnapshot, AgentSessionId, AgentSessionSnapshot, AgentSessionStatus,
    AgentToolCall,
    conversation::ImageData,
    runtime::{
        event_sink::{BoundedRuntimeEventSink, SOFT_OVERFLOW_QUEUE_CAP},
        state_ops::workbench_snapshot_events,
        types::{RuntimeSession, RuntimeSessionOwnership},
    },
};

#[tokio::test]
async fn keepalive_watch_bumps_only_registered_sessions() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
    let (snapshot, ready_rx) = runtime
        .connection_manager
        .register_connection(AgentConnectionLaunch {
            connection_id: AgentConnectionId::new(),
            agent_id: AgentId::parse("codex").unwrap(),
            launch_lock: test_launch_lock(),
            workspace_id: Uuid::new_v4(),
            working_dir: std::env::temp_dir(),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        })
        .await;
    ready_rx.await.unwrap().unwrap();

    let session_id = AgentSessionId::new();
    let now = Utc::now();
    runtime.state.write().await.sessions.insert(
        session_id,
        RuntimeSession {
            snapshot: AgentSessionSnapshot {
                id: session_id,
                connection_id: snapshot.connection_id,
                acp_session_id: String::new(),
                status: AgentSessionStatus::Ready,
                active_prompt_id: None,
                queued_prompt_ids: Vec::new(),
                created_at: now,
                updated_at: now,
            },
            queue: AgentPromptQueue::default(),
            ownership: RuntimeSessionOwnership::Owned,
            controls: AgentSessionControlsSnapshot::default(),
        },
    );
    let idle = Duration::from_secs(60);
    runtime
        .connection_manager
        .set_last_activity_elapsed(snapshot.connection_id, idle)
        .await;

    runtime
        .set_session_keepalive(session_id, true)
        .await
        .unwrap();
    let bumped = runtime
        .connection_manager
        .last_activity_elapsed(snapshot.connection_id)
        .await
        .unwrap();
    assert!(bumped < Duration::from_secs(5));

    runtime
        .connection_manager
        .set_last_activity_elapsed(snapshot.connection_id, idle)
        .await;
    runtime.touch_watched_sessions().await;
    let bumped_again = runtime
        .connection_manager
        .last_activity_elapsed(snapshot.connection_id)
        .await
        .unwrap();
    assert!(bumped_again < Duration::from_secs(5));

    runtime
        .set_session_keepalive(session_id, false)
        .await
        .unwrap();
    runtime
        .connection_manager
        .set_last_activity_elapsed(snapshot.connection_id, idle)
        .await;
    runtime.touch_watched_sessions().await;
    let left_alone = runtime
        .connection_manager
        .last_activity_elapsed(snapshot.connection_id)
        .await
        .unwrap();
    assert!(left_alone >= idle);
}

#[test]
fn workbench_snapshot_omits_transcript_payloads() {
    let mut events = VecDeque::new();
    events.push_back(test_envelope(AgentEvent::ToolCall {
        tool_call: AgentToolCall {
            id: "tool-1".to_string(),
            title: "view".to_string(),
            status: None,
            content: Some("x".repeat(32_000)),
            kind: None,
            input_preview: None,
            meta: None,
            images: vec![ImageData {
                data: "a".repeat(8_000),
                mime_type: "image/png".to_string(),
                uri: None,
                width: None,
                height: None,
            }],
        },
    }));
    events.push_back(test_envelope(AgentEvent::ModeChanged {
        mode_id: "ask".to_string(),
    }));

    let shipped = workbench_snapshot_events(&events);

    assert_eq!(events.len(), 2);
    assert_eq!(shipped.len(), 1);
    assert!(matches!(
        shipped[0].event,
        AgentEvent::ModeChanged { ref mode_id } if mode_id == "ask"
    ));
}

#[tokio::test]
async fn durable_event_channel_preserves_a_burst_larger_than_live_broadcast_capacity() {
    let (sink, mut receiver) = runtime_event_channel();
    let workspace_id = Uuid::new_v4();
    let connection_id = AgentConnectionId::new();

    for sequence in 1..=600 {
        sink.emit(AgentEventEnvelope {
            sequence,
            workspace_id,
            connection_id,
            session_id: None,
            event: AgentEvent::RawAcpDiagnostic {
                raw: serde_json::json!({ "sequence": sequence }),
            },
            created_at: Utc::now(),
        });
    }

    for expected in 1..=600 {
        let event = receiver.recv().await.expect("durable event");
        assert_eq!(event.sequence, expected);
    }
}

#[tokio::test]
async fn snapshot_includes_active_permissions_from_recent_events() {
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
    let request = AgentPermissionRequest {
        id: AgentPermissionId::new(),
        session_id: session.id,
        title: "Run command".to_string(),
        details: None,
        options: vec![AgentPermissionOption {
            id: "allow".to_string(),
            label: "Allow".to_string(),
            kind: AgentPermissionOptionKind::AllowOnce,
            description: None,
        }],
        revision: 1,
    };

    let mut state = runtime.state.write().await;
    runtime.emit_locked(
        &mut state,
        connection.workspace_id,
        connection.id,
        Some(session.id),
        AgentEvent::PermissionRequested {
            request: request.clone(),
        },
    );
    drop(state);

    let snapshot = runtime.snapshot().await;
    assert_eq!(snapshot.permissions, vec![request]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn event_pump_does_not_hold_the_runtime_lock_while_persisting() {
    struct BlockingPersistSink {
        entered: std::sync::Mutex<bool>,
        entered_cvar: std::sync::Condvar,
        release: std::sync::Mutex<bool>,
        release_cvar: std::sync::Condvar,
    }

    impl RuntimeEventSink for BlockingPersistSink {
        fn emit(&self, envelope: AgentEventEnvelope) {
            if !matches!(envelope.event, AgentEvent::MessageChunk { .. }) {
                return;
            }
            {
                let mut entered = self.entered.lock().expect("entered lock");
                *entered = true;
                self.entered_cvar.notify_one();
            }
            let mut release = self.release.lock().expect("release lock");
            while !*release {
                release = self.release_cvar.wait(release).expect("release wait");
            }
        }
    }

    let sink = Arc::new(BlockingPersistSink {
        entered: std::sync::Mutex::new(false),
        entered_cvar: std::sync::Condvar::new(),
        release: std::sync::Mutex::new(false),
        release_cvar: std::sync::Condvar::new(),
    });
    let runtime = Arc::new(AgentRuntime::new_with_driver(
        Arc::clone(&sink) as Arc<dyn RuntimeEventSink>,
        false,
    ));
    let workspace_id = Uuid::new_v4();
    let session = test_session(&runtime, workspace_id, "C:/pump-lock", "acp-pump").await;
    let prompt_task = {
        let runtime = Arc::clone(&runtime);
        let session = session.clone();
        tokio::spawn(async move { prompt_text(&runtime, &session, "stream").await })
    };
    tokio::time::timeout(Duration::from_secs(2), {
        let sink = Arc::clone(&sink);
        tokio::task::spawn_blocking(move || {
            let mut entered = sink.entered.lock().expect("entered lock");
            while !*entered {
                entered = sink.entered_cvar.wait(entered).expect("entered wait");
            }
        })
    })
    .await
    .expect("persist emit must start")
    .expect("blocking wait for persist emit");

    let snapshot = tokio::time::timeout(Duration::from_millis(400), runtime.snapshot())
        .await
        .expect("event pump must not hold the runtime lock while persisting");
    assert!(!snapshot.sessions.is_empty());

    {
        let mut release = sink.release.lock().expect("release lock");
        *release = true;
        sink.release_cvar.notify_one();
    }
    prompt_task.await.expect("prompt task");
}

#[tokio::test]
async fn manager_event_pump_delivers_prompt_finished_under_concurrent_burst() {
    let sink = Arc::new(RecordingSink {
        events: Mutex::new(Vec::new()),
    });
    let runtime = AgentRuntime::new_with_driver(sink.clone(), false);
    let workspace_id = Uuid::new_v4();
    let working_dir = PathBuf::from("C:/concurrent-hang");
    let mut sessions = Vec::new();
    for index in 0..2 {
        sessions.push(
            runtime
                .prepare_session(EnsureAgentSessionInput {
                    agent_id: AgentId::parse("codex").unwrap(),
                    launch_lock: test_launch_lock(),
                    workspace_id,
                    working_dir: working_dir.clone(),
                    additional_directories: Vec::new(),
                    session_id: AgentSessionId::new(),
                    acp_session_id: format!("pending-hang-{index}"),
                    auto_approve_mode: AgentAutoApproveMode::Off,
                    env: HashMap::new(),
                    preferences: Default::default(),
                })
                .await
                .unwrap()
                .session,
        );
    }

    let mut prompts = Vec::new();
    for session in &sessions {
        prompts.push(
            runtime
                .send_prompt(SendAgentPromptInput {
                    connection_id: session.connection_id,
                    session_id: session.id,
                    blocks: vec![AgentContentBlock::Text {
                        text: "keep working".to_string(),
                    }],
                    mode_override: None,
                    config_overrides: Vec::new(),
                })
                .await
                .unwrap(),
        );
    }

    tokio::time::sleep(Duration::from_millis(50)).await;
    let events = sink.events.lock().unwrap().clone();
    for prompt in &prompts {
        assert!(
            events.iter().any(|envelope| matches!(
                &envelope.event,
                AgentEvent::PromptStarted { snapshot } if snapshot.id == prompt.id
            )),
            "concurrent turns must keep producing events instead of hanging"
        );
    }
}

#[test]
fn preview_text_is_bounded() {
    let long = "x".repeat(400);
    let preview = super::preview_text(&long);
    assert_eq!(preview.chars().count(), 243);
    assert!(preview.ends_with("..."));
}

#[tokio::test]
async fn bounded_runtime_event_sink_preserves_strict_fifo_order_under_backpressure() {
    let (sender, mut receiver) = mpsc::channel(4);
    let sink = Arc::new(BoundedRuntimeEventSink::new(sender));
    let connection_id = AgentConnectionId::new();
    let session_id = AgentSessionId::new();
    let workspace_id = Uuid::new_v4();

    for seq in 1..=500_i64 {
        let event = if seq == 500 {
            AgentEvent::PromptFinished {
                finished: crate::AgentPromptFinished {
                    prompt_id: AgentPromptId::new(),
                    stop_reason: Some("end_turn".to_string()),
                    usage: None,
                },
            }
        } else {
            AgentEvent::MessageChunk {
                content: AgentContentBlock::Text {
                    text: format!("chunk-{seq}"),
                },
            }
        };
        sink.emit(AgentEventEnvelope {
            sequence: seq,
            workspace_id,
            connection_id,
            session_id: Some(session_id),
            event,
            created_at: Utc::now(),
        });
    }

    assert_eq!(
        sink.drain_task_spawns
            .load(std::sync::atomic::Ordering::SeqCst),
        1,
        "500 overflowing synchronous emits must spawn at most 1 async drain task and 0 blocking threads"
    );

    let mut received_sequences = Vec::with_capacity(500);
    for _ in 1..=500 {
        let env = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
            .await
            .expect("drain timed out")
            .expect("channel remained open");
        received_sequences.push(env.sequence);
    }

    let expected: Vec<i64> = (1..=500).collect();
    assert_eq!(received_sequences, expected);
}

#[tokio::test]
async fn bounded_runtime_event_sink_sheds_ephemeral_overflow_while_preserving_terminal_events() {
    let (sender, mut receiver) = mpsc::channel(4);
    let sink = Arc::new(BoundedRuntimeEventSink::new(sender));
    let connection_id = AgentConnectionId::new();
    let session_id = AgentSessionId::new();
    let workspace_id = Uuid::new_v4();

    let total_ephemeral = SOFT_OVERFLOW_QUEUE_CAP as i64 + 64;
    for seq in 1..=total_ephemeral {
        sink.emit(AgentEventEnvelope {
            sequence: seq,
            workspace_id,
            connection_id,
            session_id: Some(session_id),
            event: AgentEvent::ThoughtChunk {
                content: AgentContentBlock::Text {
                    text: format!("thought-{seq}"),
                },
            },
            created_at: Utc::now(),
        });
    }

    let terminal_seq = total_ephemeral + 1;
    sink.emit(AgentEventEnvelope {
        sequence: terminal_seq,
        workspace_id,
        connection_id,
        session_id: Some(session_id),
        event: AgentEvent::PromptFinished {
            finished: crate::AgentPromptFinished {
                prompt_id: AgentPromptId::new(),
                stop_reason: Some("end_turn".to_string()),
                usage: None,
            },
        },
        created_at: Utc::now(),
    });

    let dropped = sink
        .overflow
        .lock()
        .expect("overflow lock")
        .dropped_ephemeral;
    assert!(
        dropped > 0,
        "ephemeral telemetry past soft cap must be shed"
    );

    let mut saw_terminal = false;
    while let Some(env) = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .expect("drain timed out")
    {
        if env.sequence == terminal_seq {
            saw_terminal = true;
            break;
        }
    }
    assert!(
        saw_terminal,
        "PromptFinished must never be shed under overflow"
    );
}
