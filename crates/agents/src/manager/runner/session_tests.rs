use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::*;

fn antigravity_test_runner(
    working_dir: PathBuf,
    initial_dirs: Vec<PathBuf>,
    event_tx: ManagerEventSender,
) -> AgentConnectionRunner {
    let agent_id = AgentId::parse("antigravity").unwrap();
    AgentConnectionRunner::new(
        ManagedAgentConnectionSnapshot {
            connection_id: AgentConnectionId::new(),
            agent_id: agent_id.clone(),
            launch_lock: SessionLaunchLock {
                agent_id,
                absolute_acp_program: PathBuf::from("agy"),
                args: vec!["acp".to_string()],
                env: BTreeMap::new(),
                runtime_version: "1.5.29".to_string(),
                acp_version: "1.5.29".to_string(),
            },
            workspace_id: uuid::Uuid::nil(),
            working_dir,
            additional_directories: initial_dirs,
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        },
        event_tx,
        None,
    )
}

fn empty_model_antigravity_session_result(session_id: &str) -> serde_json::Value {
    serde_json::json!({
        "sessionId": session_id,
        "modes": {
            "currentModeId": "default",
            "availableModes": [
                { "id": "default", "name": "Default" },
                { "id": "accept-edits", "name": "Accept edits" },
                { "id": "plan", "name": "Plan" }
            ]
        },
        "configOptions": [
            {
                "id": "mode",
                "name": "Mode",
                "category": "mode",
                "type": "select",
                "currentValue": "default",
                "options": [
                    { "value": "default", "name": "Default" },
                    { "value": "accept-edits", "name": "Accept edits" },
                    { "value": "plan", "name": "Plan" }
                ]
            }
        ]
    })
}

#[tokio::test]
async fn antigravity_resume_rejects_empty_models_without_falling_through_to_load_or_new() {
    let tmp = tempfile::tempdir().unwrap();
    let (event_tx, _event_rx) = manager_event_channel();
    let runner = antigravity_test_runner(tmp.path().to_path_buf(), Vec::new(), event_tx);
    let session_id = AgentSessionId::new();
    let external_sid = "ad1bf644-89d7-4531-9f6a-f80cdb567bb3";

    let (client_to_agent, agent_from_client) = tokio::io::duplex(64 * 1024);
    let (mut agent_to_client, client_from_agent) = tokio::io::duplex(64 * 1024);
    let recorded_methods = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let recorded_for_agent = Arc::clone(&recorded_methods);

    let agent_task = tokio::spawn(async move {
        let mut reader = BufReader::new(agent_from_client).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            let req: serde_json::Value = serde_json::from_str(&line).unwrap();
            let id = req.get("id").cloned();
            let method = req
                .get("method")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            recorded_for_agent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(method.clone());
            let resp = match method.as_str() {
                "session/resume" | "session/load" | "session/new" => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": empty_model_antigravity_session_result(external_sid),
                }),
                _ => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": "Method not found" }
                }),
            };
            let _ = agent_to_client
                .write_all(format!("{resp}\n").as_bytes())
                .await;
            let _ = agent_to_client.flush().await;
        }
    });

    let transport =
        acp::ByteStreams::new(client_to_agent.compat_write(), client_from_agent.compat());
    let runner_for_conn = runner.clone();
    let working_dir = tmp.path().to_path_buf();
    let outcome = acp::Client
        .builder()
        .name("test-antigravity-resume-no-models")
        .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
            let result = runner_for_conn
                .load_or_new_acp_session(
                    &conn,
                    &working_dir,
                    session_id,
                    external_sid.to_string(),
                    SessionRestoreSupport {
                        load: true,
                        resume: true,
                    },
                    CompanionCapabilities::default(),
                )
                .await;
            Ok::<_, acp::Error>(result)
        })
        .await
        .expect("connect_with");
    agent_task.abort();

    let err = outcome.expect_err("empty-model Antigravity resume must fail");
    assert!(
        err.to_string()
            .contains("Antigravity returned no models. Check the active account or gateway in Settings."),
        "unexpected error: {err}"
    );
    let methods = recorded_methods
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    assert_eq!(
        methods.as_slice(),
        &["session/resume".to_string()],
        "must not fall through to session/load or session/new on empty-model resume"
    );
    assert!(
        !runner.session_map.read().await.contains_key(&session_id),
        "broken model-less Antigravity session must not be bound"
    );
}

#[tokio::test]
async fn antigravity_load_rejects_empty_models_without_falling_through_to_new() {
    let tmp = tempfile::tempdir().unwrap();
    let (event_tx, _event_rx) = manager_event_channel();
    let runner = antigravity_test_runner(tmp.path().to_path_buf(), Vec::new(), event_tx);
    let session_id = AgentSessionId::new();
    let external_sid = "ad1bf644-89d7-4531-9f6a-f80cdb567bb3";

    let (client_to_agent, agent_from_client) = tokio::io::duplex(64 * 1024);
    let (mut agent_to_client, client_from_agent) = tokio::io::duplex(64 * 1024);
    let recorded_methods = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let recorded_for_agent = Arc::clone(&recorded_methods);

    let agent_task = tokio::spawn(async move {
        let mut reader = BufReader::new(agent_from_client).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            let req: serde_json::Value = serde_json::from_str(&line).unwrap();
            let id = req.get("id").cloned();
            let method = req
                .get("method")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            recorded_for_agent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(method.clone());
            let resp = match method.as_str() {
                "session/load" | "session/new" => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": empty_model_antigravity_session_result(external_sid),
                }),
                _ => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": "Method not found" }
                }),
            };
            let _ = agent_to_client
                .write_all(format!("{resp}\n").as_bytes())
                .await;
            let _ = agent_to_client.flush().await;
        }
    });

    let transport =
        acp::ByteStreams::new(client_to_agent.compat_write(), client_from_agent.compat());
    let runner_for_conn = runner.clone();
    let working_dir = tmp.path().to_path_buf();
    let outcome = acp::Client
        .builder()
        .name("test-antigravity-load-no-models")
        .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
            let result = runner_for_conn
                .load_or_new_acp_session(
                    &conn,
                    &working_dir,
                    session_id,
                    external_sid.to_string(),
                    SessionRestoreSupport {
                        load: true,
                        resume: false,
                    },
                    CompanionCapabilities::default(),
                )
                .await;
            Ok::<_, acp::Error>(result)
        })
        .await
        .expect("connect_with");
    agent_task.abort();

    let err = outcome.expect_err("empty-model Antigravity load must fail");
    assert!(
        err.to_string()
            .contains("Antigravity returned no models. Check the active account or gateway in Settings."),
        "unexpected error: {err}"
    );
    let methods = recorded_methods.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        methods.as_slice(),
        &["session/load".to_string()],
        "must not fall through to session/new on empty-model load"
    );
}

#[tokio::test]
async fn antigravity_additional_directories_rebind_ignores_empty_models_and_preserves_controls() {
    let tmp = tempfile::tempdir().unwrap();
    let (event_tx, _event_rx) = manager_event_channel();
    let runner = antigravity_test_runner(
        tmp.path().to_path_buf(),
        vec![PathBuf::from("/linked/a")],
        event_tx,
    );
    runner.capabilities.write().await.additional_directories = true;
    runner.capabilities.write().await.resume_session = true;
    let session_id = AgentSessionId::new();
    let external_sid = "ad1bf644-89d7-4531-9f6a-f80cdb567bb3";
    runner
        .session_map
        .write()
        .await
        .insert(session_id, external_sid.to_string());
    runner
        .record_bound_additional_directories(session_id, vec![PathBuf::from("/linked/a")])
        .await;
    {
        let mut controls = runner.session_controls.write().await;
        controls.entry(session_id).or_default().config_options = vec![
            AcpSessionConfigOption::select(
                "model",
                "Model",
                "gemini-4-neon",
                SessionConfigSelectOptions::Ungrouped(vec![SessionConfigSelectOption::new(
                    "gemini-4-neon",
                    "Gemini 4 Neon",
                )]),
            )
            .category(SessionConfigOptionCategory::Model),
        ];
    }
    *runner.additional_directories.write().await =
        vec![PathBuf::from("/linked/a"), PathBuf::from("/linked/b")];

    let (client_to_agent, agent_from_client) = tokio::io::duplex(64 * 1024);
    let (mut agent_to_client, client_from_agent) = tokio::io::duplex(64 * 1024);

    let agent_task = tokio::spawn(async move {
        let mut reader = BufReader::new(agent_from_client).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            let req: serde_json::Value = serde_json::from_str(&line).unwrap();
            let id = req.get("id").cloned();
            let resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": empty_model_antigravity_session_result(external_sid),
            });
            let _ = agent_to_client
                .write_all(format!("{resp}\n").as_bytes())
                .await;
            let _ = agent_to_client.flush().await;
        }
    });

    let transport =
        acp::ByteStreams::new(client_to_agent.compat_write(), client_from_agent.compat());
    let runner_for_conn = runner.clone();
    let working_dir = tmp.path().to_path_buf();
    acp::Client
        .builder()
        .name("test-antigravity-rebind-empty-models")
        .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
            runner_for_conn
                .maybe_rebind_acp_session_for_additional_directories(
                    &conn,
                    &working_dir,
                    session_id,
                    external_sid,
                    CompanionCapabilities::default(),
                )
                .await;
            Ok::<_, acp::Error>(())
        })
        .await
        .expect("connect_with");
    agent_task.abort();

    let snapshot = runner.session_controls_snapshot(session_id).await;
    assert!(
        snapshot
            .config_options
            .iter()
            .any(|opt| opt.key == "model" && !opt.choices.is_empty()),
        "healthy model controls must survive an empty-model rebind response: {:?}",
        snapshot.config_options
    );
}

#[test]
fn resolve_grok_session_working_dir_uses_recorded_cwd_when_session_lives_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let grok_home = tmp.path().join(".grok");
    let worktree_cwd = tmp.path().join("worktree-repo");
    let parent_cwd = tmp.path().join("parent-repo");
    std::fs::create_dir_all(&worktree_cwd).unwrap();
    std::fs::create_dir_all(&parent_cwd).unwrap();

    let sid = "01a18b38-1111-2222-3333-444444444444";
    let encoded_dir = grok_home
        .join("sessions")
        .join("encoded-worktree")
        .join(sid);
    std::fs::create_dir_all(&encoded_dir).unwrap();
    std::fs::write(
        encoded_dir.join("summary.json"),
        serde_json::json!({
            "info": {
                "id": sid,
                "cwd": worktree_cwd.to_string_lossy(),
            }
        })
        .to_string(),
    )
    .unwrap();

    let resolved = resolve_grok_session_working_dir_in_home(Some(&grok_home), &parent_cwd, sid);
    assert_eq!(resolved, worktree_cwd);
}

#[test]
fn read_chain_in_falls_back_across_agents_and_releases_empty_failed_replay_claim() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let s1 = "a1096fb6-7a70-4bb7-85c1-f7217f751b52";
    let s2 = "01a18b38-10cb-77b1-9951-3efe7341ae44";

    let h1 = crate::acp_transcript::TranscriptHeader::new("antigravity", s1, "/repo", 100);
    crate::acp_transcript::claim_replay_transcript_in(root, "antigravity", s1, &h1);
    crate::acp_transcript::append_line_in(
        root,
        "antigravity",
        s1,
        &serde_json::to_string(&crate::acp_transcript::TranscriptEntry {
            t: 101,
            k: crate::acp_transcript::EntryKind::Prompt,
            p: serde_json::json!([{"type": "text", "text": "turn 1"}]),
            steer: false,
        })
        .unwrap(),
    );

    // Simulate a failed session/load replay claim in `grok` for `s1`.
    let h1_grok = crate::acp_transcript::TranscriptHeader::new("grok", s1, "/repo", 200);
    assert!(crate::acp_transcript::claim_replay_transcript_in(
        root, "grok", s1, &h1_grok
    ));
    let h2 = crate::acp_transcript::TranscriptHeader::new("grok", s2, "/repo", 201).continuing(s1);
    crate::acp_transcript::claim_replay_transcript_in(root, "grok", s2, &h2);
    crate::acp_transcript::append_line_in(
        root,
        "grok",
        s2,
        &serde_json::to_string(&crate::acp_transcript::TranscriptEntry {
            t: 202,
            k: crate::acp_transcript::EntryKind::Prompt,
            p: serde_json::json!([{"type": "text", "text": "turn 2"}]),
            steer: false,
        })
        .unwrap(),
    );

    // Even while the 0-entry claim exists in `grok`, `read_chain_in` finds `antigravity/s1.jsonl`.
    let chain = crate::acp_transcript::read_chain_in(root, "grok", s2);
    assert_eq!(chain.entries.len(), 2);

    // Releasing the failed replay claim removes `grok/s1.jsonl` but preserves `antigravity/s1.jsonl`.
    crate::acp_transcript::release_unrecorded_replay_claim_in(root, "grok", s1);
    assert!(
        !crate::acp_transcript::transcript_path_in(root, "grok", s1)
            .unwrap()
            .exists()
    );
    assert!(
        crate::acp_transcript::transcript_path_in(root, "antigravity", s1)
            .unwrap()
            .exists()
    );
}

fn test_acp_runner(
    working_dir: PathBuf,
    initial_dirs: Vec<PathBuf>,
    event_tx: ManagerEventSender,
) -> AgentConnectionRunner {
    let agent_id = AgentId::parse("test.rebind").unwrap();
    AgentConnectionRunner::new(
        ManagedAgentConnectionSnapshot {
            connection_id: AgentConnectionId::new(),
            agent_id: agent_id.clone(),
            launch_lock: SessionLaunchLock {
                agent_id,
                absolute_acp_program: PathBuf::from("test-acp"),
                args: Vec::new(),
                env: BTreeMap::new(),
                runtime_version: "1.0.0".to_string(),
                acp_version: "1.0.0".to_string(),
            },
            workspace_id: uuid::Uuid::nil(),
            working_dir,
            additional_directories: initial_dirs,
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        },
        event_tx,
        None,
    )
}

#[tokio::test]
async fn rebind_reconciles_returned_session_controls_and_reapplies_asserted_selections() {
    for (use_load_fallback, legacy_modes_only) in [(false, false), (true, true)] {
        let tmp = tempfile::tempdir().unwrap();
        let (event_tx, mut event_rx) = manager_event_channel();
        let runner = test_acp_runner(
            tmp.path().to_path_buf(),
            vec![PathBuf::from("/linked/a")],
            event_tx,
        );
        runner.capabilities.write().await.additional_directories = true;
        runner.capabilities.write().await.resume_session = !use_load_fallback;
        let session_id = AgentSessionId::new();
        runner
            .session_map
            .write()
            .await
            .insert(session_id, "acp-rebind-1".to_string());
        runner
            .record_bound_additional_directories(session_id, vec![PathBuf::from("/linked/a")])
            .await;
        {
            let mut controls = runner.session_controls.write().await;
            let state = controls.entry(session_id).or_default();
            state
                .asserted_config_values
                .insert("mode".to_string(), "plan".to_string());
            if !legacy_modes_only {
                state
                    .asserted_config_values
                    .insert("model".to_string(), "opus".to_string());
            }
        }
        *runner.additional_directories.write().await =
            vec![PathBuf::from("/linked/a"), PathBuf::from("/linked/b")];

        let (client_to_agent, agent_from_client) = tokio::io::duplex(64 * 1024);
        let (agent_to_client, client_from_agent) = tokio::io::duplex(64 * 1024);
        let recorded_rpcs = Arc::new(std::sync::Mutex::new(
            Vec::<(String, serde_json::Value)>::new(),
        ));
        let recorded_for_agent = Arc::clone(&recorded_rpcs);

        let agent_task = tokio::spawn(async move {
            let mut reader = BufReader::new(agent_from_client).lines();
            let mut writer = agent_to_client;
            let mut current_mode = "default".to_string();
            let mut current_model = "sonnet".to_string();
            let mut current_effort = "medium".to_string();
            while let Ok(Some(line)) = reader.next_line().await {
                let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                let id = req.get("id").cloned();
                let method = req
                    .get("method")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let params = req
                    .get("params")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                recorded_for_agent
                    .lock()
                    .unwrap()
                    .push((method.to_string(), params.clone()));

                let make_config_options = |mode: &str, model: &str, effort: &str| {
                    serde_json::json!([
                        {
                            "id": "mode",
                            "name": "Mode",
                            "category": "mode",
                            "type": "select",
                            "currentValue": mode,
                            "options": [
                                { "value": "default", "name": "Default" },
                                { "value": "plan", "name": "Plan" }
                            ]
                        },
                        {
                            "id": "model",
                            "name": "Model",
                            "category": "model",
                            "type": "select",
                            "currentValue": model,
                            "options": [
                                { "value": "sonnet", "name": "Sonnet" },
                                { "value": "opus", "name": "Opus" }
                            ]
                        },
                        {
                            "id": "effort",
                            "name": "Effort",
                            "category": "thought_level",
                            "type": "select",
                            "currentValue": effort,
                            "options": [
                                { "value": "low", "name": "Low" },
                                { "value": "medium", "name": "Medium" },
                                { "value": "high", "name": "High" }
                            ]
                        }
                    ])
                };

                let resp = match method {
                    "session/resume" if use_load_fallback => serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": "Method not found" }
                    }),
                    "session/resume" | "session/load" if legacy_modes_only => {
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "modes": {
                                    "currentModeId": current_mode,
                                    "availableModes": [
                                        { "id": "default", "name": "Default" },
                                        { "id": "plan", "name": "Plan" }
                                    ]
                                }
                            }
                        })
                    }
                    "session/resume" | "session/load" => serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "configOptions": make_config_options(
                                &current_mode,
                                &current_model,
                                &current_effort
                            )
                        }
                    }),
                    "session/set_mode" => {
                        if let Some(mode_id) =
                            params.get("modeId").and_then(serde_json::Value::as_str)
                        {
                            current_mode = mode_id.to_string();
                        }
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {}
                        })
                    }
                    "session/set_config_option" => {
                        let config_id = params
                            .get("configId")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("");
                        let value = params
                            .get("value")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("");
                        match config_id {
                            "mode" => current_mode = value.to_string(),
                            "model" => current_model = value.to_string(),
                            "effort" => current_effort = value.to_string(),
                            _ => {}
                        }
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "configOptions": make_config_options(
                                    &current_mode,
                                    &current_model,
                                    &current_effort
                                )
                            }
                        })
                    }
                    _ => serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": "Method not found" }
                    }),
                };
                writer
                    .write_all(format!("{resp}\n").as_bytes())
                    .await
                    .unwrap();
                writer.flush().await.unwrap();
            }
        });

        let transport =
            acp::ByteStreams::new(client_to_agent.compat_write(), client_from_agent.compat());
        let runner_for_conn = runner.clone();
        let working_dir = tmp.path().to_path_buf();
        acp::Client
            .builder()
            .name("test-rebind")
            .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
                runner_for_conn
                    .maybe_rebind_acp_session_for_additional_directories(
                        &conn,
                        &working_dir,
                        session_id,
                        "acp-rebind-1",
                        CompanionCapabilities::default(),
                    )
                    .await;
                Ok(())
            })
            .await
            .expect("connect_with");
        agent_task.abort();

        let snapshot = runner.session_controls_snapshot(session_id).await;
        let rpcs = recorded_rpcs.lock().unwrap();
        assert_eq!(snapshot.current_mode.as_deref(), Some("plan"));

        if legacy_modes_only {
            assert!(
                rpcs.iter()
                    .any(|(m, p)| m == "session/set_mode" && p["modeId"] == "plan"),
                "legacy-modes rebind should re-apply retained mode=plan via session/set_mode, saw {rpcs:?}"
            );
        } else {
            assert!(
                rpcs.iter().any(|(m, p)| m == "session/set_config_option"
                    && p["configId"] == "mode"
                    && p["value"] == "plan"),
                "configOptions rebind should re-apply retained mode=plan, saw {rpcs:?}"
            );
            assert!(
                rpcs.iter().any(|(m, p)| m == "session/set_config_option"
                    && p["configId"] == "model"
                    && p["value"] == "opus"),
                "configOptions rebind should re-apply retained model=opus, saw {rpcs:?}"
            );
            assert!(
                snapshot.config_options.iter().any(|opt| {
                    opt.key == "model"
                        && opt.value.as_ref().and_then(serde_json::Value::as_str)
                            == Some("opus")
                }),
                "rebound controls should settle model=opus, got {:?}",
                snapshot.config_options
            );
            assert!(
                snapshot
                    .config_options
                    .iter()
                    .any(|opt| opt.key == "effort"),
                "rebound controls should include newly returned effort option, got {:?}",
                snapshot.config_options
            );
        }

        let mut saw_modes = false;
        let mut saw_config = false;
        while let Ok(env) = event_rx.try_recv() {
            match env.event {
                AgentEvent::SessionModes { current, .. }
                    if current.as_deref() == Some("plan") =>
                {
                    saw_modes = true;
                }
                AgentEvent::SessionConfigOptions { options }
                    if legacy_modes_only || options.iter().any(|opt| opt.key == "effort") =>
                {
                    saw_config = true;
                }
                _ => {}
            }
        }
        assert!(saw_modes, "expected SessionModes event with current=plan");
        assert!(saw_config, "expected SessionConfigOptions event");
    }
}

#[tokio::test]
async fn load_or_new_skips_session_resume_when_capability_not_advertised() {
    let tmp = tempfile::tempdir().unwrap();
    let (event_tx, _event_rx) = manager_event_channel();
    let runner = test_acp_runner(tmp.path().to_path_buf(), Vec::new(), event_tx);
    let session_id = AgentSessionId::new();

    let (client_to_agent, agent_from_client) = tokio::io::duplex(64 * 1024);
    let (mut agent_to_client, client_from_agent) = tokio::io::duplex(64 * 1024);
    let recorded_methods = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let recorded_for_agent = Arc::clone(&recorded_methods);

    let agent_task = tokio::spawn(async move {
        let mut reader = BufReader::new(agent_from_client).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            let req: serde_json::Value = serde_json::from_str(&line).unwrap();
            let id = req.get("id").cloned();
            let method = req
                .get("method")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            recorded_for_agent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(method.clone());
            let resp = match method.as_str() {
                "session/load" => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {}
                }),
                _ => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": "Method not found" }
                }),
            };
            let _ = agent_to_client
                .write_all(format!("{resp}\n").as_bytes())
                .await;
            let _ = agent_to_client.flush().await;
        }
    });

    let transport =
        acp::ByteStreams::new(client_to_agent.compat_write(), client_from_agent.compat());
    let runner_for_conn = runner.clone();
    let working_dir = tmp.path().to_path_buf();
    let result = acp::Client
        .builder()
        .name("test-skip-resume")
        .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
            let outcome = runner_for_conn
                .load_or_new_acp_session(
                    &conn,
                    &working_dir,
                    session_id,
                    "ext-session-123".to_string(),
                    SessionRestoreSupport {
                        load: true,
                        resume: false,
                    },
                    CompanionCapabilities::default(),
                )
                .await;
            Ok::<_, acp::Error>(outcome)
        })
        .await
        .expect("connect_with")
        .expect("load_or_new_acp_session succeeds via session/load");
    agent_task.abort();

    assert_eq!(result.0, "ext-session-123");
    assert_eq!(
        result.1,
        Some(crate::conversation::SessionRecoveryStrategy::Loaded)
    );
    let methods = recorded_methods.lock().unwrap_or_else(|e| e.into_inner());
    assert!(
        !methods.iter().any(|m| m == "session/resume"),
        "session/resume must be skipped when unadvertised; saw {methods:?}"
    );
    assert_eq!(methods.as_slice(), &["session/load".to_string()]);
}
