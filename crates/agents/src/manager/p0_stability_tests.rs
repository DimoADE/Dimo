use super::*;

#[tokio::test]
async fn manager_event_sender_never_drops_terminal_or_control_events_when_bounded_channel_full()
{
    let (event_tx, mut event_rx) = manager_event_channel();
    let connection_id = AgentConnectionId::new();
    let session_id = AgentSessionId::new();
    let prompt_id = AgentPromptId::new();

    // Completely saturate the bounded channel (MANAGER_EVENT_BUFFER = 8192) with
    // non-sheddable events.
    for idx in 0..MANAGER_EVENT_BUFFER {
        event_tx.emit(AgentConnectionManagerEvent {
            connection_id,
            session_id: Some(session_id),
            prompt_id: Some(prompt_id),
            event: AgentEvent::Error {
                error: AgentErrorEvent {
                    message: format!("fill-{idx}"),
                    code: None,
                    raw: None,
                },
            },
        });
    }

    // High-frequency deltas must still be shed while the channel is saturated.
    for idx in 0..16 {
        event_tx.emit(AgentConnectionManagerEvent {
            connection_id,
            session_id: Some(session_id),
            prompt_id: Some(prompt_id),
            event: AgentEvent::MessageChunk {
                content: AgentContentBlock::Text {
                    text: format!("shed-{idx}"),
                },
            },
        });
    }
    assert_eq!(event_tx.dropped.load(Ordering::Relaxed), 16);

    // Now emit terminal and control events on top of the completely full channel.
    event_tx.emit(AgentConnectionManagerEvent {
        connection_id,
        session_id: Some(session_id),
        prompt_id: Some(prompt_id),
        event: AgentEvent::Error {
            error: AgentErrorEvent {
                message: "critical-error-after-full".to_string(),
                code: Some("overflow_test".to_string()),
                raw: None,
            },
        },
    });
    event_tx.emit(AgentConnectionManagerEvent {
        connection_id,
        session_id: Some(session_id),
        prompt_id: Some(prompt_id),
        event: AgentEvent::PromptFinished {
            finished: AgentPromptFinished {
                prompt_id,
                stop_reason: Some("end_turn".to_string()),
                usage: None,
            },
        },
    });
    event_tx.emit(AgentConnectionManagerEvent {
        connection_id,
        session_id: None,
        prompt_id: None,
        event: AgentEvent::ConnectionStatusChanged {
            snapshot: crate::state::AgentConnectionSnapshot {
                id: connection_id,
                agent_id: AgentId::parse("codex").expect("agent id"),
                workspace_id: uuid::Uuid::new_v4(),
                status: AgentConnectionStatus::Disconnected,
                working_dir: ".".to_string(),
                status_message: None,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            },
        },
    });

    // Drain all 8192 fill events first, then verify all 3 overflowed control/terminal
    // events arrive intact and in exact FIFO order.
    for idx in 0..MANAGER_EVENT_BUFFER {
        let ev = event_rx.recv().await.expect("fill event");
        match ev.event {
            AgentEvent::Error { error } => assert_eq!(error.message, format!("fill-{idx}")),
            other => panic!("expected fill Error at {idx}, got {other:?}"),
        }
    }

    let overflow_err = event_rx
        .recv()
        .await
        .expect("overflow Error must never be dropped");
    assert!(matches!(
        overflow_err.event,
        AgentEvent::Error { error } if error.message == "critical-error-after-full"
    ));

    let finished = event_rx
        .recv()
        .await
        .expect("PromptFinished must never be dropped");
    assert!(matches!(
        finished.event,
        AgentEvent::PromptFinished { finished } if finished.prompt_id == prompt_id
    ));

    let disconnected = event_rx
        .recv()
        .await
        .expect("ConnectionStatusChanged must never be dropped");
    assert!(matches!(
        disconnected.event,
        AgentEvent::ConnectionStatusChanged { snapshot }
            if snapshot.status == AgentConnectionStatus::Disconnected
    ));

    assert_eq!(event_tx.overflow_len.load(Ordering::Acquire), 0);
    assert!(matches!(
        event_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

#[tokio::test]
async fn manager_event_sender_never_sheds_terminal_tool_call_updates_under_full_channel() {
    let (event_tx, mut event_rx) = manager_event_channel();
    let connection_id = AgentConnectionId::new();
    let session_id = AgentSessionId::new();
    let prompt_id = AgentPromptId::new();

    for idx in 0..MANAGER_EVENT_BUFFER {
        event_tx.emit(AgentConnectionManagerEvent {
            connection_id,
            session_id: Some(session_id),
            prompt_id: Some(prompt_id),
            event: AgentEvent::Error {
                error: AgentErrorEvent {
                    message: format!("fill-{idx}"),
                    code: None,
                    raw: None,
                },
            },
        });
    }

    // Non-terminal ToolCallUpdate frames are still shed under backpressure.
    for status in [None, Some("in_progress"), Some("running")] {
        event_tx.emit(AgentConnectionManagerEvent {
            connection_id,
            session_id: Some(session_id),
            prompt_id: Some(prompt_id),
            event: AgentEvent::ToolCallUpdate {
                update: AgentToolCallUpdate {
                    id: "tool-streaming".to_string(),
                    title: None,
                    status: status.map(str::to_string),
                    content: Some("chunk".to_string()),
                    input_preview: None,
                    meta: None,
                    images: Vec::new(),
                },
            },
        });
    }
    assert_eq!(event_tx.dropped.load(Ordering::Relaxed), 3);

    // Terminal ToolCallUpdate frames MUST spill to overflow and never be dropped.
    for (idx, status) in ["completed", "failed", "cancelled"].into_iter().enumerate() {
        event_tx.emit(AgentConnectionManagerEvent {
            connection_id,
            session_id: Some(session_id),
            prompt_id: Some(prompt_id),
            event: AgentEvent::ToolCallUpdate {
                update: AgentToolCallUpdate {
                    id: format!("tool-terminal-{idx}"),
                    title: None,
                    status: Some(status.to_string()),
                    content: None,
                    input_preview: None,
                    meta: None,
                    images: Vec::new(),
                },
            },
        });
    }
    assert_eq!(event_tx.dropped.load(Ordering::Relaxed), 3);

    for _ in 0..MANAGER_EVENT_BUFFER {
        let _ = event_rx.recv().await.expect("fill event");
    }
    for (idx, expected_status) in ["completed", "failed", "cancelled"].into_iter().enumerate() {
        let ev = event_rx
            .recv()
            .await
            .expect("terminal ToolCallUpdate must arrive from overflow");
        match ev.event {
            AgentEvent::ToolCallUpdate { update } => {
                assert_eq!(update.id, format!("tool-terminal-{idx}"));
                assert_eq!(update.status.as_deref(), Some(expected_status));
            }
            other => panic!("expected terminal ToolCallUpdate, got {other:?}"),
        }
    }
    assert_eq!(event_tx.overflow_len.load(Ordering::Acquire), 0);
}

fn p0_test_launch(connection_id: AgentConnectionId) -> AgentConnectionLaunch {
    let agent_id = AgentId::parse("codex").expect("agent id");
    AgentConnectionLaunch {
        connection_id,
        agent_id: agent_id.clone(),
        launch_lock: crate::SessionLaunchLock {
            agent_id,
            absolute_acp_program: PathBuf::from("/managed/acp"),
            args: vec!["serve".into()],
            env: BTreeMap::new(),
            runtime_version: "2.0.0".into(),
            acp_version: "1.1.0".into(),
        },
        workspace_id: uuid::Uuid::new_v4(),
        working_dir: std::env::temp_dir(),
        additional_directories: Vec::new(),
        auto_approve_mode: AgentAutoApproveMode::default(),
        env: HashMap::new(),
    }
}

#[tokio::test]
async fn sweep_idle_with_extended_does_not_hold_connections_lock_during_disconnect() {
    let (event_tx, _event_rx) = manager_event_channel();
    let manager = Arc::new(AgentConnectionManager::new_with_driver(event_tx, false));
    let connection_id = AgentConnectionId::new();
    let launch = p0_test_launch(connection_id);
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<AgentConnectionCommand>(4);
    let disconnect_entered = Arc::new(tokio::sync::Notify::new());
    let allow_disconnect_finish = Arc::new(tokio::sync::Notify::new());
    let entered_clone = Arc::clone(&disconnect_entered);
    let allow_clone = Arc::clone(&allow_disconnect_finish);

    let task = tokio::spawn(async move {
        while let Some(cmd) = cmd_rx.recv().await {
            if matches!(cmd, AgentConnectionCommand::Disconnect) {
                entered_clone.notify_one();
                allow_clone.notified().await;
                break;
            }
        }
    });

    let snapshot = ManagedAgentConnectionSnapshot {
        connection_id: launch.connection_id,
        agent_id: launch.agent_id,
        launch_lock: launch.launch_lock,
        workspace_id: launch.workspace_id,
        working_dir: launch.working_dir,
        additional_directories: launch.additional_directories,
        auto_approve_mode: launch.auto_approve_mode,
        env: launch.env,
    };
    manager.connections.lock().await.insert(
        connection_id,
        ManagedAgentConnection {
            snapshot,
            cmd_tx,
            capabilities: Arc::new(RwLock::new(AcpCapabilitySnapshot::default())),
            session_map: Arc::new(RwLock::new(HashMap::new())),
            session_controls: Arc::new(RwLock::new(HashMap::new())),
            last_activity: Arc::new(std::sync::Mutex::new(
                Instant::now() - Duration::from_secs(600),
            )),
            active_prompt: Arc::new(Mutex::new(None)),
            pending_session_id: Arc::new(Mutex::new(None)),
            pending_permissions: Arc::new(Mutex::new(HashMap::new())),
            pending_elicitations: Arc::new(Mutex::new(HashMap::new())),
            child_pid: Arc::new(std::sync::Mutex::new(None)),
            process_job: Arc::new(std::sync::Mutex::new(None)),
            status: Arc::new(std::sync::Mutex::new(AgentConnectionStatus::Ready)),
            additional_directories: Arc::new(RwLock::new(Vec::new())),
            bound_additional_directories: Arc::new(RwLock::new(HashMap::new())),
            task,
        },
    );

    let sweep_manager = Arc::clone(&manager);
    let sweep_handle = tokio::spawn(async move {
        sweep_manager
            .sweep_idle_with_extended(Duration::from_secs(60), None)
            .await
    });

    // Wait until `sweep_idle_with_extended` is actively parked inside disconnect.
    tokio::time::timeout(Duration::from_secs(2), disconnect_entered.notified())
        .await
        .expect("sweep should enter disconnect for stale connection");

    // While disconnect is awaiting the connection task, `self.connections` MUST
    // NOT be locked — concurrent callers must complete immediately.
    let list = tokio::time::timeout(Duration::from_millis(200), manager.list_connections())
        .await
        .expect("list_connections must not block while sweep disconnects");
    assert!(list.is_empty());
    let still_present = tokio::time::timeout(
        Duration::from_millis(200),
        manager.has_connection(connection_id),
    )
    .await
    .expect("has_connection must not block while sweep disconnects");
    assert!(!still_present);

    allow_disconnect_finish.notify_one();
    let swept = tokio::time::timeout(Duration::from_secs(2), sweep_handle)
        .await
        .expect("sweep should finish")
        .expect("sweep task join");
    assert_eq!(swept, 1);
}

#[tokio::test]
async fn send_command_updates_last_activity_atomically_preventing_sweep_toctou_eviction() {
    let (event_tx, _event_rx) = manager_event_channel();
    let manager = Arc::new(AgentConnectionManager::new_with_driver(event_tx, false));
    let connection_id = AgentConnectionId::new();
    let (_snapshot, ready_rx) = manager
        .register_connection(p0_test_launch(connection_id))
        .await;
    ready_rx.await.expect("ready channel").expect("ready ok");

    // Case A: sweep is paused in Phase 2 (unlocked) while `send_command` fires.
    // Because `send_command` refreshes `last_activity` synchronously inside
    // `self.connections.lock().await`, Phase 3 sees the fresh timestamp and does
    // not evict the connection.
    manager
        .set_last_activity_elapsed(connection_id, Duration::from_secs(600))
        .await;
    let session_map = {
        let guard = manager.connections.lock().await;
        Arc::clone(&guard.get(&connection_id).expect("registered").session_map)
    };
    let session_map_write = session_map.write().await;

    let sweep_manager = Arc::clone(&manager);
    let sweep_handle = tokio::spawn(async move {
        sweep_manager
            .sweep_idle_with_extended(Duration::from_secs(60), None)
            .await
    });
    tokio::time::sleep(Duration::from_millis(25)).await;

    manager
        .send_command(
            connection_id,
            AgentConnectionCommand::SetAutoApproveMode {
                mode: AgentAutoApproveMode::default(),
            },
        )
        .await
        .expect("send_command succeeds while sweep is in Phase 2");
    drop(session_map_write);

    let swept = sweep_handle.await.expect("sweep task join");
    assert_eq!(swept, 0, "freshly active connection must not be evicted");
    assert!(manager.has_connection(connection_id).await);

    // Case B: `cmd_tx` is completely full so `send_command` suspends at
    // `cmd_tx.send(command).await`. `last_activity` MUST already be refreshed
    // before `self.connections` was released so a racing sweep cannot evict it.
    let (full_tx, mut full_rx) = mpsc::channel::<AgentConnectionCommand>(1);
    full_tx
        .try_send(AgentConnectionCommand::SetAutoApproveMode {
            mode: AgentAutoApproveMode::default(),
        })
        .expect("fill capacity-1 channel");
    let _old_tx = manager.replace_command_sender(connection_id, full_tx).await;
    manager
        .set_last_activity_elapsed(connection_id, Duration::from_secs(600))
        .await;

    let send_manager = Arc::clone(&manager);
    let send_handle = tokio::spawn(async move {
        send_manager
            .send_command(
                connection_id,
                AgentConnectionCommand::SetAutoApproveMode {
                    mode: AgentAutoApproveMode::default(),
                },
            )
            .await
    });

    // Wait until `send_command` has acquired `self.connections` and updated
    // `last_activity`, while still blocked on `cmd_tx.send().await`.
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if manager
                .last_activity_elapsed(connection_id)
                .await
                .is_some_and(|elapsed| elapsed < Duration::from_secs(1))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("send_command must update last_activity atomically before cmd_tx.send().await");

    assert!(
        !send_handle.is_finished(),
        "send_command should still be waiting on full cmd_tx"
    );

    let swept_during_send = manager
        .sweep_idle_with_extended(Duration::from_secs(60), None)
        .await;
    assert_eq!(
        swept_during_send, 0,
        "racing sweep must not evict connection while send_command is awaiting cmd_tx"
    );
    assert!(manager.has_connection(connection_id).await);

    // Drain the channel so `send_command` finishes cleanly.
    let _ = full_rx.recv().await;
    send_handle
        .await
        .expect("send task join")
        .expect("send_command ok");
    let _ = full_rx.recv().await;
}
