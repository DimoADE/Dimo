use super::*;

#[test]
fn tool_silence_timeout_parses_default_custom_and_disabled() {
    assert_eq!(
        tool_silence_timeout_from_env(None),
        Some(Duration::from_secs(DEFAULT_TOOL_SILENCE_TIMEOUT_SECS))
    );
    assert_eq!(
        tool_silence_timeout_from_env(Some("  ")),
        Some(Duration::from_secs(DEFAULT_TOOL_SILENCE_TIMEOUT_SECS))
    );
    assert_eq!(
        tool_silence_timeout_from_env(Some("120")),
        Some(Duration::from_secs(120))
    );
    assert_eq!(tool_silence_timeout_from_env(Some("0")), None);
}

#[test]
fn watchdog_fires_on_silent_hung_tool_and_renews_on_active_output() {
    let idle = Some(Duration::from_secs(600));
    let tool_ceiling = Some(Duration::from_secs(900));

    // Active tool producing output (elapsed refreshed to 30s) continues even while running.
    assert_eq!(
        evaluate_prompt_watchdog(Duration::from_secs(30), true, false, idle, tool_ceiling),
        WatchdogVerdict::Continue
    );
    // Active tool beyond normal idle timeout (700s) but below tool silence ceiling (900s) continues.
    assert_eq!(
        evaluate_prompt_watchdog(Duration::from_secs(700), true, false, idle, tool_ceiling),
        WatchdogVerdict::Continue
    );
    // Silent hung tool reaching the tool silence ceiling (900s) MUST time out.
    assert_eq!(
        evaluate_prompt_watchdog(Duration::from_secs(900), true, false, idle, tool_ceiling),
        WatchdogVerdict::TimedOut {
            timeout: Duration::from_secs(900),
            is_tool_silence: true,
        }
    );
    // No running tools fires at normal idle timeout (600s).
    assert_eq!(
        evaluate_prompt_watchdog(Duration::from_secs(600), false, false, idle, tool_ceiling),
        WatchdogVerdict::TimedOut {
            timeout: Duration::from_secs(600),
            is_tool_silence: false,
        }
    );
    // Interactive waits (permission/elicitation/hosted terminal) remain exempt.
    assert_eq!(
        evaluate_prompt_watchdog(Duration::from_secs(3600), true, true, idle, tool_ceiling),
        WatchdogVerdict::ExemptInteractive
    );
}

#[tokio::test]
async fn await_steer_with_timeout_errors_cleanly_on_hung_agent() {
    let err = await_steer_with_timeout(
        Duration::from_millis(25),
        std::future::pending::<Result<AcpSteerResponse, acp::Error>>(),
    )
    .await
    .expect_err("hung steer request must time out");
    assert!(
        err.to_string().contains("timed out"),
        "unexpected steer error: {err}"
    );
}

#[tokio::test]
async fn hung_steer_does_not_block_cancel_in_run_prompt() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

    let session_id = AgentSessionId::new();
    let prompt_id = AgentPromptId::new();
    let (event_tx, _event_rx) = manager_event_channel();
    let agent_id = AgentId::parse("codex").expect("agent id");
    let runner = AgentConnectionRunner::new(
        ManagedAgentConnectionSnapshot {
            connection_id: AgentConnectionId::new(),
            agent_id: agent_id.clone(),
            launch_lock: SessionLaunchLock {
                agent_id,
                absolute_acp_program: PathBuf::from("/managed/acp"),
                args: Vec::new(),
                env: BTreeMap::new(),
                runtime_version: String::new(),
                acp_version: String::new(),
            },
            workspace_id: uuid::Uuid::new_v4(),
            working_dir: std::env::temp_dir(),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::default(),
            env: HashMap::new(),
        },
        event_tx.clone(),
        None,
    );
    runner
        .session_map
        .write()
        .await
        .insert(session_id, "acp-steer-cancel".to_string());
    runner.capabilities.write().await.steering = true;

    let (client_to_agent, agent_from_client) = tokio::io::duplex(64 * 1024);
    let (mut agent_to_client, client_from_agent) = tokio::io::duplex(64 * 1024);
    let (steer_seen_tx, steer_seen_rx) = oneshot::channel::<()>();

    // Mock agent: holds both `session/prompt` and `_session/steering` forever,
    // and answers `session/prompt` with Cancelled when `session/cancel` arrives.
    let agent_task = tokio::spawn(async move {
        let mut reader = BufReader::new(agent_from_client);
        let mut prompt_req_id: Option<serde_json::Value> = None;
        let mut steer_tx = Some(steer_seen_tx);
        loop {
            let mut line = String::new();
            let Ok(n) = reader.read_line(&mut line).await else {
                break;
            };
            if n == 0 {
                break;
            }
            let Ok(msg) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            match msg.get("method").and_then(serde_json::Value::as_str) {
                Some("session/prompt") => {
                    prompt_req_id = msg.get("id").cloned();
                }
                Some("_session/steering") => {
                    // Deliberately never answer `_session/steering`.
                    if let Some(tx) = steer_tx.take() {
                        let _ = tx.send(());
                    }
                }
                Some("session/cancel") => {
                    if let Some(id) = prompt_req_id.take() {
                        let reply = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "stopReason": "cancelled" }
                        });
                        let _ = agent_to_client
                            .write_all(format!("{reply}\n").as_bytes())
                            .await;
                        let _ = agent_to_client.flush().await;
                    }
                }
                _ => {}
            }
        }
    });

    let transport =
        acp::ByteStreams::new(client_to_agent.compat_write(), client_from_agent.compat());
    let (cmd_tx, mut cmd_rx) = mpsc::channel(16);
    let runner_for_conn = runner.clone();
    let outcome = acp::Client
        .builder()
        .name("Dimo")
        .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
            let _keep_cmd_tx_open = cmd_tx.clone();
            let driver = tokio::spawn(async move {
                let (steer_tx, _steer_rx) = oneshot::channel();
                cmd_tx
                    .send(AgentConnectionCommand::Steer {
                        session_id,
                        expected_prompt_id: prompt_id,
                        blocks: vec![AgentContentBlock::Text {
                            text: "steer while hung".into(),
                        }],
                        display_blocks: None,
                        result_tx: steer_tx,
                    })
                    .await
                    .expect("send Steer");
                tokio::time::timeout(Duration::from_secs(2), steer_seen_rx)
                    .await
                    .expect("agent should receive steer request")
                    .expect("steer_seen channel");

                // Now send Cancel while steer is still hung — Cancel MUST succeed promptly!
                let (cancel_tx, cancel_rx) = oneshot::channel();
                cmd_tx
                    .send(AgentConnectionCommand::Cancel {
                        session_id,
                        prompt_id,
                        result_tx: cancel_tx,
                    })
                    .await
                    .expect("send Cancel");
                let acked = tokio::time::timeout(Duration::from_secs(2), cancel_rx)
                    .await
                    .expect("Cancel must not be blocked by hung steer")
                    .expect("cancel ack channel");
                assert!(acked, "agent acknowledged cancel while steer remained hung");
            });
            let res = runner_for_conn
                .run_prompt(
                    &conn,
                    RunPromptRequest {
                        acp_session_id: "acp-steer-cancel".to_string(),
                        session_id,
                        prompt_id,
                        blocks: vec![AgentContentBlock::Text {
                            text: "hello".into(),
                        }],
                        display_blocks: None,
                        mode_override: None,
                        config_overrides: Vec::new(),
                    },
                    &mut cmd_rx,
                )
                .await;
            driver.await.expect("driver task");
            res
        })
        .await
        .expect("ACP client loop");
    agent_task.abort();
    assert_eq!(outcome, RunPromptOutcome::Settled);
}

#[tokio::test]
async fn antigravity_concurrent_prompt_steer_uses_session_prompt_without_cancel() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

    let session_id = AgentSessionId::new();
    let prompt_id = AgentPromptId::new();
    let (event_tx, _event_rx) = manager_event_channel();
    let agent_id = AgentId::parse("antigravity").expect("agent id");
    let runner = AgentConnectionRunner::new(
        ManagedAgentConnectionSnapshot {
            connection_id: AgentConnectionId::new(),
            agent_id: agent_id.clone(),
            launch_lock: SessionLaunchLock {
                agent_id,
                absolute_acp_program: PathBuf::from("/managed/agy"),
                args: vec!["acp".into()],
                env: BTreeMap::new(),
                runtime_version: String::new(),
                acp_version: String::new(),
            },
            workspace_id: uuid::Uuid::new_v4(),
            working_dir: std::env::temp_dir(),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::default(),
            env: HashMap::new(),
        },
        event_tx.clone(),
        None,
    );
    runner
        .session_map
        .write()
        .await
        .insert(session_id, "agy-session-1".to_string());
    runner.capabilities.write().await.steering = true;

    let (client_to_agent, agent_from_client) = tokio::io::duplex(64 * 1024);
    let (mut agent_to_client, client_from_agent) = tokio::io::duplex(64 * 1024);

    let agent_task = tokio::spawn(async move {
        let mut reader = BufReader::new(agent_from_client);
        let mut prompt_ids: Vec<serde_json::Value> = Vec::new();
        loop {
            let mut line = String::new();
            let Ok(n) = reader.read_line(&mut line).await else {
                break;
            };
            if n == 0 {
                break;
            }
            let Ok(msg) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            match msg.get("method").and_then(serde_json::Value::as_str) {
                Some("session/prompt") => {
                    let id = msg.get("id").cloned().expect("prompt id");
                    prompt_ids.push(id);
                    if prompt_ids.len() == 2 {
                        // Second concurrent session/prompt arrived (the steer)!
                        // Settle both prompts cleanly.
                        for req_id in prompt_ids.drain(..) {
                            let reply = serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": req_id,
                                "result": { "stopReason": "end_turn" }
                            });
                            let _ = agent_to_client
                                .write_all(format!("{reply}\n").as_bytes())
                                .await;
                        }
                        let _ = agent_to_client.flush().await;
                    }
                }
                Some("_session/steering") => {
                    panic!(
                        "Antigravity must steer via concurrent session/prompt, not _session/steering"
                    );
                }
                _ => {}
            }
        }
    });

    let transport =
        acp::ByteStreams::new(client_to_agent.compat_write(), client_from_agent.compat());
    let (cmd_tx, mut cmd_rx) = mpsc::channel(16);
    let runner_for_conn = runner.clone();
    let outcome = acp::Client
        .builder()
        .name("Dimo")
        .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
            let _keep_cmd_tx_open = cmd_tx.clone();
            let driver = tokio::spawn(async move {
                let (steer_tx, steer_rx) = oneshot::channel();
                cmd_tx
                    .send(AgentConnectionCommand::Steer {
                        session_id,
                        expected_prompt_id: prompt_id,
                        blocks: vec![AgentContentBlock::Text {
                            text: "also include tests".into(),
                        }],
                        display_blocks: None,
                        result_tx: steer_tx,
                    })
                    .await
                    .expect("send Steer");
                let steer_res = tokio::time::timeout(Duration::from_secs(2), steer_rx)
                    .await
                    .expect("steer must return promptly")
                    .expect("steer channel")
                    .expect("concurrent prompt steer should succeed");
                assert_eq!(steer_res.outcome, AgentSteerOutcome::Injected);
                assert_eq!(steer_res.reason, None);
            });
            let res = runner_for_conn
                .run_prompt(
                    &conn,
                    RunPromptRequest {
                        acp_session_id: "agy-session-1".to_string(),
                        session_id,
                        prompt_id,
                        blocks: vec![AgentContentBlock::Text {
                            text: "initial task".into(),
                        }],
                        display_blocks: None,
                        mode_override: None,
                        config_overrides: Vec::new(),
                    },
                    &mut cmd_rx,
                )
                .await;
            driver.await.expect("driver task");
            res
        })
        .await
        .expect("ACP client loop");
    agent_task.abort();
    assert_eq!(outcome, RunPromptOutcome::Settled);
}
