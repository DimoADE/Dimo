use std::path::PathBuf;

use futures::StreamExt;
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use super::*;
use crate::conversation::ContentBlock;

fn test_spec(base_url: Option<&str>) -> EngineStartSpec {
    let mut env = HashMap::new();
    if let Some(url) = base_url {
        env.insert("ANTHROPIC_BASE_URL".to_string(), url.to_string());
    }
    EngineStartSpec {
        workspace_id: Uuid::new_v4(),
        working_dir: PathBuf::from("."),
        provider_instance_id: None,
        auth: EngineAuth::Ambient,
        model: Some("claude-sonnet-4-5".to_string()),
        config_overrides: Value::Null,
        env,
        ..Default::default()
    }
}

async fn send_reply<W: AsyncWrite + Unpin>(writer: &mut W, id: &Option<Value>, result: Value) {
    let line = format!(
        "{}\n",
        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    );
    writer.write_all(line.as_bytes()).await.unwrap();
}

async fn send_event<W: AsyncWrite + Unpin>(writer: &mut W, params: Value) {
    let line = format!(
        "{}\n",
        json!({ "jsonrpc": "2.0", "method": "engine/event", "params": params })
    );
    writer.write_all(line.as_bytes()).await.unwrap();
}

#[tokio::test]
async fn claude_native_driver_handles_permissions_questions_subagents_cache_ttl_and_revert() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, mut server_write) = tokio::io::split(server_io);

    let spec = test_spec(None);
    let sidecar = ClaudeSidecarClient::connect_over_io(client_read, client_write, None, true);

    let mock_sidecar = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let req: Value = serde_json::from_str(&line).expect("valid jsonrpc");
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            let id = req.get("id").cloned();

            match method {
                "initialize" => {
                    let res = json!({
                        "protocolVersion": "1.0",
                        "engineId": "claude-native",
                        "officialAnthropicSession": true,
                        "models": [{ "value": "claude-opus-4-7", "displayName": "Claude Opus 4.7" }],
                    });
                    send_reply(&mut server_write, &id, res).await;
                }
                "prompt/send" => {
                    assert!(req["params"]["sessionId"].is_null());
                    assert_eq!(req["params"]["resume"], false);
                    let pid = req["params"]["promptId"].as_str().unwrap_or("").to_string();
                    let res =
                        json!({ "accepted": true, "promptId": pid, "sessionId": "claude-sess-1" });
                    send_reply(&mut server_write, &id, res).await;

                    let mock_events = [
                        json!({ "kind": "session_initialized", "sessionId": "claude-sess-1", "model": "claude-opus-4-7", "slashCommands": ["compact", "review"] }),
                        json!({ "kind": "permission_requested", "permissionId": "perm-1", "promptId": pid, "sessionId": "claude-sess-1", "toolName": "Bash", "input": { "command": "ls" } }),
                        json!({ "kind": "question_requested", "requestId": "q-1", "promptId": pid, "sessionId": "claude-sess-1", "questions": [{ "question": "Target?", "options": [{ "label": "web" }] }] }),
                        json!({ "kind": "plan_updated", "promptId": pid, "sessionId": "claude-sess-1", "entries": [{ "content": "Audit engine", "status": "in_progress" }] }),
                        json!({ "kind": "usage_updated", "promptId": pid, "sessionId": "claude-sess-1", "usage": { "inputTokens": 200, "outputTokens": 50, "totalCostUsd": 0.01 } }),
                        json!({ "kind": "subagent/spawn", "promptId": pid, "sessionId": "claude-sess-1", "subagentId": "sub-1", "subagentType": "research", "description": "Inspect files" }),
                        json!({ "kind": "cache_status_updated", "promptId": pid, "sessionId": "claude-sess-1", "cacheStatus": { "promptCacheExpiresAt": "2026-11-14T12:05:00Z", "promptCacheTtlRemainingMs": 295_000, "cacheTtlTier": "5m" } }),
                        json!({ "kind": "rate_limits_updated", "promptId": pid, "sessionId": "claude-sess-1", "rateLimits": { "requestsRemaining": 12, "utilization": 0.75, "resetAt": "2026-11-14T13:00:00Z" } }),
                        json!({ "kind": "turn_completed", "promptId": pid, "sessionId": "claude-sess-1", "uuid": "msg-uuid-42", "stopReason": "end_turn", "served_model": "claude-opus-4-7" }),
                    ];
                    for ev in mock_events {
                        send_event(&mut server_write, ev).await;
                    }
                }
                "permission/respond" => {
                    assert_eq!(req["params"]["permissionId"], "perm-1");
                    assert_eq!(req["params"]["approved"], true);
                    let res =
                        json!({ "resolved": true, "permissionId": "perm-1", "behavior": "allow" });
                    send_reply(&mut server_write, &id, res).await;
                }
                "question/respond" => {
                    assert_eq!(req["params"]["requestId"], "q-1");
                    assert_eq!(req["params"]["answers"]["Target?"], "web");
                    let res = json!({ "resolved": true, "requestId": "q-1" });
                    send_reply(&mut server_write, &id, res).await;
                }
                "session/revert" => {
                    assert_eq!(req["params"]["resumeSessionAt"], "msg-uuid-10");
                    let res = json!({ "reverted": true, "sessionId": "claude-sess-1", "resumeSessionAt": "msg-uuid-10" });
                    send_reply(&mut server_write, &id, res).await;
                    break;
                }
                _ => {}
            }
        }
    });

    sidecar.initialize(&spec).await.expect("init succeeds");
    let driver = ClaudeNativeDriver::new();
    let handle = driver.bind_existing_sidecar(
        spec,
        Arc::clone(&sidecar),
        Some("prepared-placeholder".into()),
    );
    assert!(handle.external_session_id().is_none());

    let models = driver.list_models(&handle).await.unwrap();
    assert_eq!(models[0].id, "claude-opus-4-7");

    let req = EnginePromptRequest {
        prompt_id: Uuid::new_v4(),
        blocks: vec![ContentBlock::Text {
            text: "Inspect project".into(),
        }],
        session_id: Some("prepared-placeholder".into()),
        mode: PromptMode::Normal,
        ..Default::default()
    };
    let events: Vec<EngineEvent> = driver
        .send_prompt(&handle, req)
        .await
        .unwrap()
        .collect()
        .await;
    assert!(events.iter().any(|ev| matches!(
        ev,
        EngineEvent::QuestionRequested { request_id, .. } if request_id == "q-1"
    )));
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, EngineEvent::PlanUpdated { .. }))
    );
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, EngineEvent::UsageUpdated { .. }))
    );

    let decision = EnginePermissionDecision {
        permission_id: "perm-1".into(),
        approved: true,
        option_id: Some("allow_always".into()),
        updated_input: None,
        message: None,
        interrupt: false,
    };
    driver.respond_permission(&handle, decision).await.unwrap();
    driver
        .respond_question(&handle, "q-1", json!({ "Target?": "web" }), false)
        .await
        .unwrap();

    let checkpoint = EngineCheckpoint {
        turn_ordinal: 1,
        external_session_point: Some("msg-uuid-10".into()),
        ..Default::default()
    };
    driver.revert_to(&handle, checkpoint).await.unwrap();
    mock_sidecar.await.expect("mock sidecar finished");
}

#[test]
fn resolve_claude_driver_script_never_loads_from_untrusted_working_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_scripts = tmp.path().join("scripts");
    std::fs::create_dir_all(&fake_scripts).unwrap();
    let untrusted = fake_scripts.join("claude-native-driver.mjs");
    std::fs::write(&untrusted, "console.log('hijack');").unwrap();

    let mut spec = test_spec(None);
    spec.working_dir = tmp.path().to_path_buf();

    let resolved = resolve_claude_driver_script(&spec).expect("resolves repo script");
    assert_ne!(
        resolved.canonicalize().unwrap(),
        untrusted.canonicalize().unwrap()
    );
}

#[test]
fn non_official_proxy_sessions_never_expose_synthesized_cache_status() {
    let proxy_spec = test_spec(Some("https://my-proxy.example.com/v1"));
    assert!(
        !proxy_spec
            .auth
            .is_official_anthropic_session(&proxy_spec.env, &proxy_spec.config_overrides)
    );

    let latest_rate = Arc::new(RwLock::new(None));
    let latest_cache = Arc::new(RwLock::new(None));
    let dropped = normalize_sidecar_event(
        &json!({
            "kind": "cache_status_updated",
            "sessionId": "s1",
            "cacheStatus": {
                "promptCacheExpiresAt": "2026-11-14T12:05:00Z",
                "promptCacheTtlRemainingMs": 120_000,
                "cacheTtlTier": "5m"
            }
        }),
        &latest_rate,
        &latest_cache,
        false,
    );
    assert!(dropped.is_none());
    assert!(latest_cache.read().unwrap().is_none());
}

#[test]
fn claude_driver_accepts_model_id_filters_foreign_models_unless_custom_base_url() {
    let driver = ClaudeNativeDriver::new();
    let official = HashMap::new();
    assert!(driver.accepts_model_id("claude-opus-4-7", &official));
    assert!(driver.accepts_model_id("sonnet", &official));
    assert!(!driver.accepts_model_id("gpt-5.4", &official));
    assert!(!driver.accepts_model_id("codex-mini", &official));
    assert!(!driver.accepts_model_id("gemini-2.5-pro", &official));

    let mut custom = HashMap::new();
    custom.insert(
        "ANTHROPIC_BASE_URL".to_string(),
        "https://proxy.example.com/v1".to_string(),
    );
    assert!(driver.accepts_model_id("gpt-5.4", &custom));
}

#[test]
fn assistant_message_event_prefers_message_id_over_per_frame_uuid() {
    let latest_rate = Arc::new(RwLock::new(None));
    let latest_cache = Arc::new(RwLock::new(None));

    let with_message_id = normalize_sidecar_event(
        &json!({
            "kind": "assistant_message",
            "sessionId": "sess-1",
            "promptId": "p-1",
            "messageId": "msg_api_42",
            "uuid": "frame-uuid-99",
            "text": "Hello"
        }),
        &latest_rate,
        &latest_cache,
        true,
    );
    assert!(matches!(
        with_message_id,
        Some(EngineEvent::AssistantMessage {
            message_id: Some(ref mid),
            ref text,
            ..
        }) if mid == "msg_api_42" && text == "Hello"
    ));

    let fallback_uuid = normalize_sidecar_event(
        &json!({
            "kind": "assistant_message",
            "sessionId": "sess-1",
            "promptId": "p-1",
            "uuid": "frame-uuid-100",
            "text": "Fallback"
        }),
        &latest_rate,
        &latest_cache,
        true,
    );
    assert!(matches!(
        fallback_uuid,
        Some(EngineEvent::AssistantMessage {
            message_id: Some(ref mid),
            ref text,
            ..
        }) if mid == "frame-uuid-100" && text == "Fallback"
    ));
}

#[test]
fn apply_claude_env_to_models_replaces_alias_labels_and_inserts_mapped_models() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut models = default_claude_models();
    let mut env = HashMap::new();
    env.insert(
        "CLAUDE_CONFIG_DIR".to_string(),
        dir.path().to_string_lossy().to_string(),
    );
    env.insert("ANTHROPIC_MODEL".to_string(), "glm-5".to_string());
    env.insert(
        "ANTHROPIC_DEFAULT_SONNET_MODEL".to_string(),
        "claude-sonnet-5-5".to_string(),
    );
    env.insert(
        "ANTHROPIC_DEFAULT_FABLE_MODEL".to_string(),
        "glm-fable".to_string(),
    );

    let driver = ClaudeNativeDriver::new();
    driver.apply_env_to_models(&mut models, &env);

    let sonnet = models
        .iter()
        .find(|m| m.id == "sonnet")
        .expect("sonnet alias");
    assert_eq!(sonnet.label, "Claude Sonnet 5.5");

    let opus = models.iter().find(|m| m.id == "opus").expect("opus alias");
    assert_eq!(opus.label, "Opus (Latest Alias)");

    let glm = models
        .iter()
        .find(|m| m.id == "glm-5")
        .expect("glm-5 concrete");
    assert!(glm.is_default);
    assert!(models.iter().any(|m| m.id == "glm-fable"));
}

#[tokio::test]
async fn claude_sidecar_skips_init_probe_and_updates_provider_cache_on_models_events() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, mut server_write) = tokio::io::split(server_io);

    let mut spec = test_spec(None);
    spec.provider_instance_id = Some(format!("test-claude-cache-{}", Uuid::new_v4()));
    let cache_key = claude_provider_cache_key(&spec);
    let sidecar = ClaudeSidecarClient::connect_over_io_with_stderr_and_cache_key(
        client_read,
        client_write,
        None,
        None,
        Arc::new(StderrTail::new()),
        true,
        Some(cache_key.clone()),
    );

    let emit_live_update = Arc::new(tokio::sync::Notify::new());
    let emit_live_update_peer = Arc::clone(&emit_live_update);

    let mock_sidecar = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let req: Value = serde_json::from_str(&line).expect("valid jsonrpc");
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            let id = req.get("id").cloned();
            match method {
                "initialize" => {
                    assert_eq!(req["params"]["skipModelProbe"], true);
                    let res = json!({
                        "protocolVersion": "1.0",
                        "engineId": "claude-native",
                        "officialAnthropicSession": true,
                        "modelsProbeSkipped": true,
                        "models": [{ "value": "custom-local-model", "displayName": "Custom Local" }],
                    });
                    send_reply(&mut server_write, &id, res).await;
                }
                "models/list" => {
                    let res = json!({
                        "models": [
                            { "value": "claude-probed-5", "displayName": "Claude Probed 5" },
                            { "value": "sonnet", "displayName": "Sonnet" }
                        ],
                    });
                    send_reply(&mut server_write, &id, res).await;

                    // Wait until the caller finishes recording the models/list reply,
                    // then emit an async models/updated notification (as on live turns).
                    emit_live_update_peer.notified().await;
                    let notif = format!(
                        "{}\n",
                        json!({
                            "jsonrpc": "2.0",
                            "method": "models/updated",
                            "params": {
                                "models": [
                                    { "value": "claude-live-5-1", "displayName": "Claude Live 5.1" }
                                ]
                            }
                        })
                    );
                    server_write.write_all(notif.as_bytes()).await.unwrap();
                    break;
                }
                _ => {}
            }
        }
    });

    sidecar.initialize(&spec).await.expect("init succeeds");
    let init_models = sidecar.discovered_models();
    assert_eq!(init_models[0].id, "custom-local-model");
    assert!(init_models.iter().any(|m| m.id == "claude-sonnet-4-6"));
    assert!(read_cached_claude_provider_models(&cache_key).is_none());

    let probed = sidecar
        .list_models_full()
        .await
        .expect("models/list succeeds");
    assert_eq!(probed[0].id, "claude-probed-5");
    assert_eq!(
        read_cached_claude_provider_models(&cache_key).unwrap()[0].id,
        "claude-probed-5"
    );

    emit_live_update.notify_one();
    mock_sidecar.await.expect("mock sidecar finished");
    tokio::time::sleep(Duration::from_millis(30)).await;

    let updated = sidecar.discovered_models();
    assert_eq!(updated[0].id, "claude-live-5-1");
    assert_eq!(
        read_cached_claude_provider_models(&cache_key).unwrap()[0].id,
        "claude-live-5-1"
    );
}

#[tokio::test]
async fn claude_native_update_additional_directories_updates_handle_spec_for_respawn() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, mut server_write) = tokio::io::split(server_io);

    let captured_prompts = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured_for_peer = Arc::clone(&captured_prompts);

    let mock_sidecar = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let req: Value = serde_json::from_str(&line).expect("valid jsonrpc");
            let method = req.get("method").and_then(Value::as_str).unwrap_or("");
            let id = req.get("id").cloned();
            match method {
                "initialize" => {
                    send_reply(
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
                    let pid = params["promptId"].as_str().unwrap_or("").to_string();
                    captured_for_peer.lock().unwrap().push(params);
                    send_reply(
                        &mut server_write,
                        &id,
                        json!({
                            "accepted": true,
                            "promptId": pid,
                            "sessionId": "claude-sess-respawn-spec"
                        }),
                    )
                    .await;
                    send_event(
                        &mut server_write,
                        json!({
                            "kind": "turn_completed",
                            "promptId": pid,
                            "sessionId": "claude-sess-respawn-spec",
                            "stopReason": "end_turn"
                        }),
                    )
                    .await;
                }
                _ => {}
            }
        }
    });

    let mut spec = test_spec(None);
    spec.additional_directories = vec![PathBuf::from("/stale/initial")];
    let (driver, handle) =
        ClaudeNativeDriver::connect_duplex(spec, client_read, client_write, None)
            .await
            .unwrap();

    driver.update_additional_directories(
        &handle,
        &[
            PathBuf::from("/linked/a"),
            PathBuf::from(""),
            PathBuf::from("/linked/a"),
            PathBuf::from("/linked/b"),
        ],
    );
    {
        let map = driver.handles.read().unwrap();
        let entry = map.get(&handle.connection_id).expect("handle entry");
        assert_eq!(
            entry.spec.additional_directories,
            vec![PathBuf::from("/linked/a"), PathBuf::from("/linked/b")]
        );
    }

    let mut s1 = driver
        .send_prompt(
            &handle,
            EnginePromptRequest {
                prompt_id: Uuid::new_v4(),
                blocks: vec![ContentBlock::Text { text: "t1".into() }],
                additional_directories: vec![
                    PathBuf::from("/linked/c"),
                    PathBuf::from("/linked/c"),
                ],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    while let Some(ev) = s1.next().await {
        if matches!(ev, EngineEvent::TurnCompleted { .. }) {
            break;
        }
    }
    {
        let map = driver.handles.read().unwrap();
        let entry = map.get(&handle.connection_id).expect("handle entry");
        assert_eq!(
            entry.spec.additional_directories,
            vec![PathBuf::from("/linked/c")]
        );
    }

    let mut s2 = driver
        .send_prompt(
            &handle,
            EnginePromptRequest {
                prompt_id: Uuid::new_v4(),
                blocks: vec![ContentBlock::Text { text: "t2".into() }],
                additional_directories: Vec::new(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    while let Some(ev) = s2.next().await {
        if matches!(ev, EngineEvent::TurnCompleted { .. }) {
            break;
        }
    }
    {
        let map = driver.handles.read().unwrap();
        let entry = map.get(&handle.connection_id).expect("handle entry");
        assert!(entry.spec.additional_directories.is_empty());
    }

    let _ = driver.shutdown(handle).await;
    mock_sidecar.abort();

    let prompts = captured_prompts.lock().unwrap();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0]["additionalDirectories"], json!(["/linked/c"]));
    assert_eq!(prompts[1]["additionalDirectories"], json!([]));
}
