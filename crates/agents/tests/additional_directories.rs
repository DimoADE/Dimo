use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use agents::{
    AgentAutoApproveMode, AgentContentBlock, AgentEvent, AgentId, AgentPromptId, AgentRuntime,
    AgentSessionId, CROSS_DIRECTORY_SANDBOX_BLOCKED_KIND, ContentBlock, EnsureAgentSessionInput,
    SessionLaunchLock, cross_directory_sandbox_blocked_diagnostic,
    detect_codex_cross_directory_sandbox_blocked,
    engine::{
        ClaudeNativeDriver, CodexNativeDriver, EngineAuth, EngineEvent, EnginePromptRequest,
        EngineStartSpec, MuseNativeDriver, NativeEngineDriver, PromptMode,
    },
    ids::AgentConnectionId,
    manager::{
        AgentConnectionLaunch, AgentConnectionManager, ManagerEventReceiver, manager_event_channel,
    },
};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use uuid::Uuid;

async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, frame: &Value) {
    let encoded = format!("{frame}\n");
    writer.write_all(encoded.as_bytes()).await.unwrap();
    writer.flush().await.unwrap();
}

async fn write_rpc_ok<W: AsyncWrite + Unpin>(writer: &mut W, id: &Option<Value>, result: Value) {
    write_frame(
        writer,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
    .await;
}

fn read_rpc_log(path: &Path) -> Vec<Value> {
    let content = std::fs::read_to_string(path).unwrap_or_default();
    content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<Value>(line).expect("valid rpc log json"))
        .collect()
}

async fn wait_for_prompt_finished(
    event_rx: &mut ManagerEventReceiver,
    expected_prompt_id: AgentPromptId,
) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(ev) = event_rx.recv().await {
            if let AgentEvent::PromptFinished { finished } = ev.event
                && finished.prompt_id == expected_prompt_id
            {
                return;
            }
        }
        panic!("event channel closed before PromptFinished");
    })
    .await
    .expect("timed out waiting for PromptFinished");
}

#[tokio::test]
async fn codex_native_send_prompt_uses_live_additional_directories_and_clears_stale_spec() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, mut server_write) = tokio::io::split(server_io);

    let captured_turns = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured_for_peer = Arc::clone(&captured_turns);

    let mock_peer = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let req: Value = serde_json::from_str(&line).unwrap();
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            let id = req.get("id").cloned();
            match method {
                "initialize" => {
                    write_rpc_ok(&mut server_write, &id, json!({ "userAgent": "mock-codex" }))
                        .await;
                }
                "initialized" => {}
                "model/list" => {
                    write_rpc_ok(&mut server_write, &id, json!({ "data": [] })).await;
                }
                "thread/start" => {
                    write_rpc_ok(
                        &mut server_write,
                        &id,
                        json!({ "thread": { "id": "thr-dirs", "model": "gpt-5.4" } }),
                    )
                    .await;
                }
                "turn/start" => {
                    let params = req.get("params").cloned().unwrap_or(Value::Null);
                    captured_for_peer.lock().unwrap().push(params.clone());
                    let prompt_id = params
                        .get("promptId")
                        .and_then(Value::as_str)
                        .unwrap_or("p");
                    write_rpc_ok(
                        &mut server_write,
                        &id,
                        json!({ "turn": { "id": format!("turn-{prompt_id}") } }),
                    )
                    .await;
                    write_frame(
                        &mut server_write,
                        &json!({
                            "jsonrpc": "2.0",
                            "method": "turn/completed",
                            "params": {
                                "threadId": "thr-dirs",
                                "turn": { "id": format!("turn-{prompt_id}"), "status": "completed" }
                            }
                        }),
                    )
                    .await;
                }
                _ => {}
            }
        }
    });

    let working_dir = PathBuf::from("/workspace/main");
    let spec = EngineStartSpec {
        workspace_id: Uuid::new_v4(),
        working_dir: working_dir.clone(),
        auth: EngineAuth::Ambient,
        model: Some("gpt-5.4".to_string()),
        additional_directories: vec![PathBuf::from("/stale/initial")],
        ..Default::default()
    };

    let (driver, handle) = CodexNativeDriver::connect_duplex(spec, client_read, client_write, None)
        .await
        .unwrap();

    // Turn 1: live linked directory A (must NOT include stale /stale/initial)
    let mut s1 = driver
        .send_prompt(
            &handle,
            EnginePromptRequest {
                prompt_id: Uuid::new_v4(),
                blocks: vec![ContentBlock::Text { text: "t1".into() }],
                session_id: None,
                mode: PromptMode::default(),
                model: None,
                effort: None,
                service_tier: None,
                permission_mode: None,
                mcp_servers: None,
                additional_directories: vec![PathBuf::from("/linked/a")],
            },
        )
        .await
        .unwrap();
    while let Some(ev) = s1.next().await {
        if matches!(ev, EngineEvent::TurnCompleted { .. }) {
            break;
        }
    }

    // Turn 2: add directory B
    let mut s2 = driver
        .send_prompt(
            &handle,
            EnginePromptRequest {
                prompt_id: Uuid::new_v4(),
                blocks: vec![ContentBlock::Text { text: "t2".into() }],
                session_id: None,
                mode: PromptMode::default(),
                model: None,
                effort: None,
                service_tier: None,
                permission_mode: None,
                mcp_servers: None,
                additional_directories: vec![
                    PathBuf::from("/linked/a"),
                    PathBuf::from("/linked/b"),
                ],
            },
        )
        .await
        .unwrap();
    while let Some(ev) = s2.next().await {
        if matches!(ev, EngineEvent::TurnCompleted { .. }) {
            break;
        }
    }

    // Turn 3: clear all additional directories back to empty (even with permission_mode = None)
    let mut s3 = driver
        .send_prompt(
            &handle,
            EnginePromptRequest {
                prompt_id: Uuid::new_v4(),
                blocks: vec![ContentBlock::Text { text: "t3".into() }],
                session_id: None,
                mode: PromptMode::default(),
                model: None,
                effort: None,
                service_tier: None,
                permission_mode: None,
                mcp_servers: None,
                additional_directories: Vec::new(),
            },
        )
        .await
        .unwrap();
    while let Some(ev) = s3.next().await {
        if matches!(ev, EngineEvent::TurnCompleted { .. }) {
            break;
        }
    }

    let _ = driver.shutdown(handle).await;
    mock_peer.abort();

    let turns = captured_turns.lock().unwrap();
    assert_eq!(turns.len(), 3);
    assert_eq!(
        turns[0]["sandboxPolicy"],
        json!({
            "type": "workspaceWrite",
            "writableRoots": ["/workspace/main", "/linked/a"]
        })
    );
    assert_eq!(
        turns[1]["sandboxPolicy"],
        json!({
            "type": "workspaceWrite",
            "writableRoots": ["/workspace/main", "/linked/a", "/linked/b"]
        })
    );
    assert_eq!(
        turns[2]["sandboxPolicy"],
        json!({
            "type": "workspaceWrite",
            "writableRoots": ["/workspace/main"]
        })
    );
}

#[tokio::test]
async fn muse_native_send_prompt_uses_live_additional_directories_and_clears_stale_spec() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, mut server_write) = tokio::io::split(server_io);

    let captured_turns = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured_for_peer = Arc::clone(&captured_turns);

    let mock_peer = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let req: Value = serde_json::from_str(&line).unwrap();
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            let id = req.get("id").cloned();
            match method {
                "initialize" => {
                    write_rpc_ok(
                        &mut server_write,
                        &id,
                        json!({
                            "schema": { "version": 1 },
                            "grantedCapabilities": ["sessionMcp"],
                            "museHome": "/tmp/muse-home"
                        }),
                    )
                    .await;
                }
                "initialized" => {}
                "model/list" => {
                    write_rpc_ok(
                        &mut server_write,
                        &id,
                        json!({
                            "models": [{
                                "modelId": "muse-2",
                                "providerId": "meta",
                                "displayName": "Muse 2",
                                "isDefault": true
                            }]
                        }),
                    )
                    .await;
                }
                "session/start" => {
                    write_rpc_ok(
                        &mut server_write,
                        &id,
                        json!({
                            "session": {
                                "sessionId": "muse-sess-dirs",
                                "modelId": "muse-2"
                            }
                        }),
                    )
                    .await;
                }
                "session/setModel" | "session/setApprovalMode" => {
                    write_rpc_ok(&mut server_write, &id, json!({ "ok": true })).await;
                }
                "turn/start" => {
                    let params = req.get("params").cloned().unwrap_or(Value::Null);
                    captured_for_peer.lock().unwrap().push(params);
                    write_rpc_ok(&mut server_write, &id, json!({ "turnId": "muse-turn-1" })).await;
                    write_frame(
                        &mut server_write,
                        &json!({
                            "jsonrpc": "2.0",
                            "method": "turn/completed",
                            "params": {
                                "sessionId": "muse-sess-dirs",
                                "turnId": "muse-turn-1",
                                "status": "completed"
                            }
                        }),
                    )
                    .await;
                }
                _ => {}
            }
        }
    });

    let working_dir = PathBuf::from("/workspace/main");
    let spec = EngineStartSpec {
        workspace_id: Uuid::new_v4(),
        working_dir,
        model: Some("muse-2".to_string()),
        additional_directories: vec![PathBuf::from("/stale/initial")],
        ..Default::default()
    };

    let (driver, handle) = MuseNativeDriver::connect_duplex(spec, client_read, client_write, None)
        .await
        .unwrap();

    let mut s1 = driver
        .send_prompt(
            &handle,
            EnginePromptRequest {
                prompt_id: Uuid::new_v4(),
                blocks: vec![ContentBlock::Text { text: "t1".into() }],
                session_id: None,
                mode: PromptMode::default(),
                model: None,
                effort: None,
                service_tier: None,
                permission_mode: None,
                mcp_servers: None,
                additional_directories: vec![PathBuf::from("/linked/a")],
            },
        )
        .await
        .unwrap();
    while let Some(ev) = s1.next().await {
        if matches!(ev, EngineEvent::TurnCompleted { .. }) {
            break;
        }
    }

    let mut s2 = driver
        .send_prompt(
            &handle,
            EnginePromptRequest {
                prompt_id: Uuid::new_v4(),
                blocks: vec![ContentBlock::Text { text: "t2".into() }],
                session_id: None,
                mode: PromptMode::default(),
                model: None,
                effort: None,
                service_tier: None,
                permission_mode: None,
                mcp_servers: None,
                additional_directories: Vec::new(),
            },
        )
        .await
        .unwrap();
    while let Some(ev) = s2.next().await {
        if matches!(ev, EngineEvent::TurnCompleted { .. }) {
            break;
        }
    }

    let _ = driver.shutdown(handle).await;
    mock_peer.abort();

    let turns = captured_turns.lock().unwrap();
    assert_eq!(turns.len(), 2);
    let roots1 = turns[0]["workspaceRoots"].as_array().unwrap();
    assert_eq!(roots1.len(), 2);
    assert!(
        roots1
            .iter()
            .any(|r| r.as_str().unwrap().contains("linked"))
    );
    assert!(!roots1.iter().any(|r| r.as_str().unwrap().contains("stale")));

    let roots2 = turns[1]["workspaceRoots"].as_array().unwrap();
    assert_eq!(roots2.len(), 1);
    assert!(roots2[0].as_str().unwrap().contains("workspace"));
}

#[tokio::test]
async fn claude_native_send_prompt_always_sends_additional_directories_including_empty() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, mut server_write) = tokio::io::split(server_io);

    let captured_prompts = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured_for_peer = Arc::clone(&captured_prompts);

    let mock_peer = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let req: Value = serde_json::from_str(&line).unwrap();
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            let id = req.get("id").cloned();
            match method {
                "initialize" => {
                    write_rpc_ok(
                        &mut server_write,
                        &id,
                        json!({
                            "protocolVersion": "1.0",
                            "engineId": "claude-native",
                            "models": []
                        }),
                    )
                    .await;
                }
                "prompt/send" => {
                    let params = req.get("params").cloned().unwrap_or(Value::Null);
                    let prompt_id = params["promptId"].as_str().unwrap().to_string();
                    captured_for_peer.lock().unwrap().push(params);
                    write_rpc_ok(
                        &mut server_write,
                        &id,
                        json!({
                            "accepted": true,
                            "promptId": prompt_id,
                            "sessionId": "claude-sess-dirs"
                        }),
                    )
                    .await;
                    write_frame(
                        &mut server_write,
                        &json!({
                            "jsonrpc": "2.0",
                            "method": "engine/event",
                            "params": {
                                "kind": "turn_completed",
                                "promptId": prompt_id,
                                "sessionId": "claude-sess-dirs",
                                "stopReason": "end_turn"
                            }
                        }),
                    )
                    .await;
                }
                _ => {}
            }
        }
    });

    let spec = EngineStartSpec {
        workspace_id: Uuid::new_v4(),
        working_dir: PathBuf::from("/workspace/main"),
        additional_directories: vec![PathBuf::from("/stale/initial")],
        ..Default::default()
    };
    let (driver, handle) =
        ClaudeNativeDriver::connect_duplex(spec, client_read, client_write, None)
            .await
            .unwrap();

    let mut s1 = driver
        .send_prompt(
            &handle,
            EnginePromptRequest {
                prompt_id: Uuid::new_v4(),
                blocks: vec![ContentBlock::Text { text: "t1".into() }],
                session_id: None,
                mode: PromptMode::default(),
                model: None,
                effort: None,
                service_tier: None,
                permission_mode: None,
                mcp_servers: None,
                additional_directories: vec![PathBuf::from("/linked/a")],
            },
        )
        .await
        .unwrap();
    while let Some(ev) = s1.next().await {
        if matches!(ev, EngineEvent::TurnCompleted { .. }) {
            break;
        }
    }

    let mut s2 = driver
        .send_prompt(
            &handle,
            EnginePromptRequest {
                prompt_id: Uuid::new_v4(),
                blocks: vec![ContentBlock::Text { text: "t2".into() }],
                session_id: None,
                mode: PromptMode::default(),
                model: None,
                effort: None,
                service_tier: None,
                permission_mode: None,
                mcp_servers: None,
                additional_directories: Vec::new(),
            },
        )
        .await
        .unwrap();
    while let Some(ev) = s2.next().await {
        if matches!(ev, EngineEvent::TurnCompleted { .. }) {
            break;
        }
    }

    let _ = driver.shutdown(handle).await;
    mock_peer.abort();

    let prompts = captured_prompts.lock().unwrap();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0]["additionalDirectories"], json!(["/linked/a"]));
    assert_eq!(prompts[1]["additionalDirectories"], json!([]));
}

struct NoopSink;

impl agents::RuntimeEventSink for NoopSink {
    fn emit(&self, _envelope: agents::AgentEventEnvelope) {}
}

#[tokio::test]
async fn runtime_updates_live_session_additional_directories_and_syncs_on_reuse() {
    let runtime = AgentRuntime::new_with_driver(Arc::new(NoopSink), false);
    let agent_id = AgentId::parse("codex").unwrap();
    let workspace_id = Uuid::new_v4();
    let working_dir = std::env::temp_dir();
    let session_id = AgentSessionId::new();
    let lock = SessionLaunchLock {
        agent_id: agent_id.clone(),
        absolute_acp_program: PathBuf::from(env!("CARGO_BIN_EXE_management_fixture_acp")),
        args: Vec::new(),
        env: BTreeMap::new(),
        runtime_version: "1.0.0".to_string(),
        acp_version: "1.0.0".to_string(),
    };

    let session = runtime
        .ensure_session(EnsureAgentSessionInput {
            agent_id: agent_id.clone(),
            launch_lock: lock.clone(),
            workspace_id,
            working_dir: working_dir.clone(),
            additional_directories: vec![PathBuf::from("/linked/a")],
            session_id,
            acp_session_id: "in-memory-1".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();

    assert_eq!(
        runtime
            .session_additional_directories(session.id)
            .await
            .unwrap(),
        vec![PathBuf::from("/linked/a")]
    );

    runtime
        .update_session_additional_directories(
            session.id,
            vec![PathBuf::from("/linked/a"), PathBuf::from("/linked/b")],
        )
        .await
        .unwrap();
    assert_eq!(
        runtime
            .session_additional_directories(session.id)
            .await
            .unwrap(),
        vec![PathBuf::from("/linked/a"), PathBuf::from("/linked/b")]
    );

    // Reusing the live connection via ensure_session syncs updated directories (including clearing to empty)
    let reused = runtime
        .ensure_session(EnsureAgentSessionInput {
            agent_id,
            launch_lock: lock,
            workspace_id,
            working_dir,
            additional_directories: Vec::new(),
            session_id,
            acp_session_id: "in-memory-1".to_string(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
            preferences: Default::default(),
        })
        .await
        .unwrap();
    assert_eq!(reused.connection_id, session.connection_id);
    assert!(
        runtime
            .session_additional_directories(session.id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn acp_fork_session_forwards_additional_directories_iff_advertised() {
    for advertised in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let rpc_log = temp.path().join("rpc.jsonl");
        let (event_tx, _event_rx) = manager_event_channel();
        let manager = AgentConnectionManager::new(event_tx);
        let connection_id = AgentConnectionId::new();
        let agent_id = AgentId::parse("fixture.fork-dirs").unwrap();
        let mode = if advertised { "advertised" } else { "absent" };

        let (_snapshot, ready) = manager
            .register_connection(AgentConnectionLaunch {
                connection_id,
                agent_id: agent_id.clone(),
                launch_lock: SessionLaunchLock {
                    agent_id,
                    absolute_acp_program: PathBuf::from(env!(
                        "CARGO_BIN_EXE_management_fixture_acp"
                    )),
                    args: Vec::new(),
                    env: BTreeMap::from([
                        (
                            "DIMO_FIXTURE_ADDITIONAL_DIRECTORIES".to_string(),
                            mode.to_string(),
                        ),
                        ("DIMO_FIXTURE_FORK".to_string(), "1".to_string()),
                        (
                            "DIMO_FIXTURE_RPC_LOG".to_string(),
                            rpc_log.to_string_lossy().into_owned(),
                        ),
                    ]),
                    runtime_version: "fixture".to_string(),
                    acp_version: "fixture".to_string(),
                },
                workspace_id: Uuid::new_v4(),
                working_dir: temp.path().to_path_buf(),
                additional_directories: vec![PathBuf::from("/fixture/linked-repo")],
                auto_approve_mode: AgentAutoApproveMode::Off,
                env: Default::default(),
            })
            .await;
        ready.await.unwrap().unwrap();

        let session_id = AgentSessionId::new();
        manager
            .prepare_session(connection_id, session_id, Default::default())
            .await
            .unwrap();

        manager
            .set_additional_directories(
                connection_id,
                vec![
                    PathBuf::from("/fixture/linked-repo"),
                    PathBuf::from("/fixture/extra-repo"),
                ],
            )
            .await
            .unwrap();

        let forked_id = manager
            .fork_session(connection_id, session_id, None)
            .await
            .unwrap();
        assert_eq!(forked_id, "fixture-forked-session");
        manager.disconnect(connection_id).await.unwrap();

        let log = read_rpc_log(&rpc_log);
        let fork_call = log
            .iter()
            .find(|entry| entry["method"] == "session/fork")
            .expect("session/fork RPC should be recorded");
        if advertised {
            assert_eq!(
                fork_call["additionalDirectories"],
                json!(["/fixture/linked-repo", "/fixture/extra-repo"])
            );
        } else {
            assert!(fork_call["additionalDirectories"].is_null());
        }
    }
}

#[tokio::test]
async fn acp_directory_change_triggers_rebind_via_resume_or_load_iff_advertised() {
    for (advertised, rebind_mode, expected_rebind_method) in [
        (true, "resume", Some("session/resume")),
        (true, "load", Some("session/load")),
        (false, "resume", None),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let rpc_log = temp.path().join("rpc.jsonl");
        let (event_tx, mut event_rx) = manager_event_channel();
        let manager = AgentConnectionManager::new(event_tx);
        let connection_id = AgentConnectionId::new();
        let agent_id = AgentId::parse("fixture.rebind-dirs").unwrap();
        let cap_mode = if advertised { "advertised" } else { "absent" };

        let (_snapshot, ready) = manager
            .register_connection(AgentConnectionLaunch {
                connection_id,
                agent_id: agent_id.clone(),
                launch_lock: SessionLaunchLock {
                    agent_id,
                    absolute_acp_program: PathBuf::from(env!(
                        "CARGO_BIN_EXE_management_fixture_acp"
                    )),
                    args: Vec::new(),
                    env: BTreeMap::from([
                        (
                            "DIMO_FIXTURE_ADDITIONAL_DIRECTORIES".to_string(),
                            cap_mode.to_string(),
                        ),
                        ("DIMO_FIXTURE_REBIND".to_string(), rebind_mode.to_string()),
                        (
                            "DIMO_FIXTURE_RPC_LOG".to_string(),
                            rpc_log.to_string_lossy().into_owned(),
                        ),
                    ]),
                    runtime_version: "fixture".to_string(),
                    acp_version: "fixture".to_string(),
                },
                workspace_id: Uuid::new_v4(),
                working_dir: temp.path().to_path_buf(),
                additional_directories: vec![PathBuf::from("/fixture/linked-repo")],
                auto_approve_mode: AgentAutoApproveMode::Off,
                env: Default::default(),
            })
            .await;
        ready.await.unwrap().unwrap();

        let session_id = AgentSessionId::new();
        manager
            .prepare_session(connection_id, session_id, Default::default())
            .await
            .unwrap();

        // Turn 1: unchanged dirs -> should NOT rebind
        let p1 = AgentPromptId::new();
        manager
            .send_prompt(
                connection_id,
                session_id,
                p1,
                vec![AgentContentBlock::Text { text: "t1".into() }],
                None,
                Vec::new(),
            )
            .await
            .unwrap();
        wait_for_prompt_finished(&mut event_rx, p1).await;

        // Update directories -> Turn 2 should rebind iff advertised
        manager
            .set_additional_directories(
                connection_id,
                vec![
                    PathBuf::from("/fixture/linked-repo"),
                    PathBuf::from("/fixture/second-repo"),
                ],
            )
            .await
            .unwrap();
        let p2 = AgentPromptId::new();
        manager
            .send_prompt(
                connection_id,
                session_id,
                p2,
                vec![AgentContentBlock::Text { text: "t2".into() }],
                None,
                Vec::new(),
            )
            .await
            .unwrap();
        wait_for_prompt_finished(&mut event_rx, p2).await;

        // Clear directories back to empty -> Turn 3 should rebind again iff advertised
        manager
            .set_additional_directories(connection_id, Vec::new())
            .await
            .unwrap();
        let p3 = AgentPromptId::new();
        manager
            .send_prompt(
                connection_id,
                session_id,
                p3,
                vec![AgentContentBlock::Text { text: "t3".into() }],
                None,
                Vec::new(),
            )
            .await
            .unwrap();
        wait_for_prompt_finished(&mut event_rx, p3).await;

        // Turn 4: still empty (unchanged) -> should NOT rebind
        let p4 = AgentPromptId::new();
        manager
            .send_prompt(
                connection_id,
                session_id,
                p4,
                vec![AgentContentBlock::Text { text: "t4".into() }],
                None,
                Vec::new(),
            )
            .await
            .unwrap();
        wait_for_prompt_finished(&mut event_rx, p4).await;

        manager.disconnect(connection_id).await.unwrap();

        let log = read_rpc_log(&rpc_log);
        let methods: Vec<&str> = log.iter().filter_map(|e| e["method"].as_str()).collect();

        if let Some(expected_method) = expected_rebind_method {
            let rebind_calls: Vec<&Value> = log
                .iter()
                .filter(|e| e["method"] == expected_method)
                .collect();
            assert_eq!(
                rebind_calls.len(),
                2,
                "expected 2 `{expected_method}` rebinds for dir update + clear, saw methods={methods:?}"
            );
            assert_eq!(
                rebind_calls[0]["additionalDirectories"],
                json!(["/fixture/linked-repo", "/fixture/second-repo"])
            );
            assert!(
                rebind_calls[1]["additionalDirectories"].is_null()
                    || rebind_calls[1]["additionalDirectories"] == json!([]),
                "cleared rebind should send empty/omitted additionalDirectories, got {:?}",
                rebind_calls[1]
            );
        } else {
            assert!(
                !methods.contains(&"session/resume") && !methods.contains(&"session/load"),
                "unadvertised additionalDirectories must not trigger rebind, saw methods={methods:?}"
            );
        }
    }
}

#[tokio::test]
async fn acp_failed_rebind_suppresses_repeat_retries_until_directories_change() {
    let temp = tempfile::tempdir().unwrap();
    let rpc_log = temp.path().join("rpc.jsonl");
    let (event_tx, mut event_rx) = manager_event_channel();
    let manager = AgentConnectionManager::new(event_tx);
    let connection_id = AgentConnectionId::new();
    let agent_id = AgentId::parse("fixture.rebind-fail").unwrap();

    let (_snapshot, ready) = manager
        .register_connection(AgentConnectionLaunch {
            connection_id,
            agent_id: agent_id.clone(),
            launch_lock: SessionLaunchLock {
                agent_id,
                absolute_acp_program: PathBuf::from(env!("CARGO_BIN_EXE_management_fixture_acp")),
                args: Vec::new(),
                env: BTreeMap::from([
                    (
                        "DIMO_FIXTURE_ADDITIONAL_DIRECTORIES".to_string(),
                        "advertised".to_string(),
                    ),
                    // Any value other than "resume"/"load" enables session/prompt while
                    // failing both session/resume and session/load with -32601.
                    ("DIMO_FIXTURE_REBIND".to_string(), "fail".to_string()),
                    (
                        "DIMO_FIXTURE_RPC_LOG".to_string(),
                        rpc_log.to_string_lossy().into_owned(),
                    ),
                ]),
                runtime_version: "fixture".to_string(),
                acp_version: "fixture".to_string(),
            },
            workspace_id: Uuid::new_v4(),
            working_dir: temp.path().to_path_buf(),
            additional_directories: vec![PathBuf::from("/fixture/linked-repo")],
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: Default::default(),
        })
        .await;
    ready.await.unwrap().unwrap();

    let session_id = AgentSessionId::new();
    manager
        .prepare_session(connection_id, session_id, Default::default())
        .await
        .unwrap();

    // Change dirs to [linked-repo, second-repo]: Turn 1 attempts resume+load and fails.
    manager
        .set_additional_directories(
            connection_id,
            vec![
                PathBuf::from("/fixture/linked-repo"),
                PathBuf::from("/fixture/second-repo"),
            ],
        )
        .await
        .unwrap();
    let p1 = AgentPromptId::new();
    manager
        .send_prompt(
            connection_id,
            session_id,
            p1,
            vec![AgentContentBlock::Text { text: "t1".into() }],
            None,
            Vec::new(),
        )
        .await
        .unwrap();
    wait_for_prompt_finished(&mut event_rx, p1).await;

    // Turn 2 with identical dirs -> MUST NOT retry resume/load.
    let p2 = AgentPromptId::new();
    manager
        .send_prompt(
            connection_id,
            session_id,
            p2,
            vec![AgentContentBlock::Text { text: "t2".into() }],
            None,
            Vec::new(),
        )
        .await
        .unwrap();
    wait_for_prompt_finished(&mut event_rx, p2).await;

    // Turn 3 with equivalent reordered/duplicate dirs -> MUST NOT retry resume/load.
    manager
        .set_additional_directories(
            connection_id,
            vec![
                PathBuf::from("/fixture/second-repo"),
                PathBuf::from("/fixture/linked-repo"),
                PathBuf::from("/fixture/second-repo"),
            ],
        )
        .await
        .unwrap();
    let p3 = AgentPromptId::new();
    manager
        .send_prompt(
            connection_id,
            session_id,
            p3,
            vec![AgentContentBlock::Text { text: "t3".into() }],
            None,
            Vec::new(),
        )
        .await
        .unwrap();
    wait_for_prompt_finished(&mut event_rx, p3).await;

    // Change dirs to [linked-repo, third-repo] -> Turn 4 MUST retry once for the new set.
    manager
        .set_additional_directories(
            connection_id,
            vec![
                PathBuf::from("/fixture/linked-repo"),
                PathBuf::from("/fixture/third-repo"),
            ],
        )
        .await
        .unwrap();
    let p4 = AgentPromptId::new();
    manager
        .send_prompt(
            connection_id,
            session_id,
            p4,
            vec![AgentContentBlock::Text { text: "t4".into() }],
            None,
            Vec::new(),
        )
        .await
        .unwrap();
    wait_for_prompt_finished(&mut event_rx, p4).await;

    // Turn 5 with unchanged [linked-repo, third-repo] -> MUST NOT retry again.
    let p5 = AgentPromptId::new();
    manager
        .send_prompt(
            connection_id,
            session_id,
            p5,
            vec![AgentContentBlock::Text { text: "t5".into() }],
            None,
            Vec::new(),
        )
        .await
        .unwrap();
    wait_for_prompt_finished(&mut event_rx, p5).await;

    manager.disconnect(connection_id).await.unwrap();

    let log = read_rpc_log(&rpc_log);
    let resume_calls: Vec<&Value> = log
        .iter()
        .filter(|e| e["method"] == "session/resume")
        .collect();
    let load_calls: Vec<&Value> = log
        .iter()
        .filter(|e| e["method"] == "session/load")
        .collect();
    let prompt_calls: Vec<&Value> = log
        .iter()
        .filter(|e| e["method"] == "session/prompt")
        .collect();

    assert_eq!(prompt_calls.len(), 5, "all 5 turns should complete");
    assert_eq!(
        resume_calls.len(),
        2,
        "failed rebind should only retry session/resume when target dirs change, saw {resume_calls:?}"
    );
    assert_eq!(
        load_calls.len(),
        2,
        "failed rebind should only retry session/load when target dirs change, saw {load_calls:?}"
    );
    assert_eq!(
        resume_calls[0]["additionalDirectories"],
        json!(["/fixture/linked-repo", "/fixture/second-repo"])
    );
    assert_eq!(
        resume_calls[1]["additionalDirectories"],
        json!(["/fixture/linked-repo", "/fixture/third-repo"])
    );
}

#[test]
fn codex_cross_directory_sandbox_blocked_diagnostic_export_contract() {
    let item = json!({
        "type": "commandExecution",
        "status": "failed",
        "command": "echo hi > /external/repo/out.txt",
        "stderr": "sh: /external/repo/out.txt: Read-only file system"
    });
    let blocked = detect_codex_cross_directory_sandbox_blocked(
        Some("commandExecution"),
        Some("call-99"),
        &item,
        None,
        Path::new("/workspace/main"),
        &[],
    )
    .expect("should detect cross-directory sandbox denial");

    let diag = cross_directory_sandbox_blocked_diagnostic(&blocked);
    assert_eq!(diag["kind"], CROSS_DIRECTORY_SANDBOX_BLOCKED_KIND);
    assert_eq!(diag["targetPath"], "/external/repo/out.txt");
    assert_eq!(diag["toolName"], "commandExecution");
    assert_eq!(diag["toolCallId"], "call-99");
}
