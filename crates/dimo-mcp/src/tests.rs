use delegation_proto::BrokerMessage;

use super::*;

fn companion(features: &str) -> Arc<Companion> {
    companion_with_mode(features, ExposureMode::Full)
}

fn companion_with_mode(features: &str, exposure_mode: ExposureMode) -> Arc<Companion> {
    Arc::new(Companion::new(Args {
        parent_connection_id: "conn-1".to_string(),
        socket_path: "/tmp/does-not-matter.sock".to_string(),
        token: "tok".to_string(),
        features: CompanionFeatures::parse(Some(features)),
        server_url: None,
        server_token: None,
        conversation_id: None,
        workspace_root: None,
        product: "delegation".to_string(),
        exposure_mode,
    }))
}

fn classify(features: &str, line: &str) -> LineAction {
    let value: Value = serde_json::from_str(line).unwrap();
    companion(features).classify(&value)
}

fn respond_text(action: LineAction) -> Value {
    match action {
        LineAction::Respond(text) => serde_json::from_str(&text).unwrap(),
        _ => panic!("expected Respond"),
    }
}

#[test]
fn initialize_returns_server_info() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
    ));
    assert_eq!(value["result"]["serverInfo"]["name"], "dimo-mcp");
    assert_eq!(value["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(value["id"], 1);
}

#[test]
fn initialize_echoes_a_legacy_protocol_version_claude_code_requests() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
    ));
    assert_eq!(value["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(value["result"]["capabilities"]["tools"], json!({}));
}

#[test]
fn initialize_echoes_2025_03_26_when_requested() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
    ));
    assert_eq!(value["result"]["protocolVersion"], "2025-03-26");
}

#[test]
fn initialize_echoes_2025_06_18_when_claude_code_requests_it() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
    ));
    assert_eq!(
        value["result"]["protocolVersion"], "2025-06-18",
        "Claude Code's MCP client still requests 2025-06-18; answering 2026-07-28 makes it refuse the server as too new"
    );
}

#[test]
fn initialize_keeps_modern_protocol_when_requested() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28"}}"#,
    ));
    assert_eq!(value["result"]["protocolVersion"], "2026-07-28");
}

#[test]
fn initialize_falls_back_when_the_client_asks_for_an_unknown_revision() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#,
    ));
    assert_eq!(value["result"]["protocolVersion"], "2025-11-25");
}

#[test]
fn discover_answers_claude_code_2026_stdio_probe() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":"server-discover-probe-1","method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"claude-code","version":"2.1.303"}}}}"#,
    ));
    assert!(
        value.get("error").is_none(),
        "Claude Code 2.1.292+ stdio probes server/discover first; method-not-found makes it fall back to the handshake"
    );
    assert_eq!(value["result"]["resultType"], "complete");
    assert_eq!(
        value["result"]["supportedVersions"],
        json!(["2026-07-28"]),
        "listing only the modern revision keeps Claude on 2026-07-28 after the probe"
    );
    assert_eq!(value["result"]["capabilities"]["tools"], json!({}));
    assert_eq!(
        value["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "dimo-mcp"
    );
}

#[test]
fn tools_list_after_modern_discover_does_not_need_initialize() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#,
    ));
    assert!(value["result"]["tools"].is_array());
    assert_eq!(value["result"]["resultType"], "complete");
    assert_eq!(
        value["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "dimo-mcp"
    );
}

#[test]
fn ping_returns_an_empty_result() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":10,"method":"ping"}"#,
    ));
    assert_eq!(value["id"], 10);
    assert_eq!(value["result"], json!({}));
    assert!(value.get("error").is_none());
}

#[test]
fn tools_list_reflects_features() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    ));
    let names: Vec<&str> = value["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"orchestrator_capabilities"));
    assert!(names.contains(&"environment_links"));
    assert!(names.contains(&"delegate_task"));
    assert!(names.contains(&"task_status"));
    assert!(names.contains(&"task_cancel"));
    assert!(names.contains(&"thread_launch"));
    assert!(names.contains(&"project_list"));
    assert!(names.contains(&"pending_request"));
    assert!(names.contains(&"worktree_status"));
    assert!(names.contains(&"worktree_switch"));
    assert_eq!(names.len(), 20);
    assert!(!names.contains(&"check_user_feedback"));
    assert!(!names.contains(&"ask_user_question"));
    assert!(!names.contains(&"plugin_dev_link_request"));
    assert!(!names.contains(&"ask_person"));
}

#[test]
fn send_session_input_member_id_distinguishes_identity_and_seat() {
    let value = respond_text(classify(
        "collaboration",
        r#"{"jsonrpc":"2.0","id":24,"method":"tools/list"}"#,
    ));
    let tools = value["result"]["tools"].as_array().unwrap();
    let send = tools
        .iter()
        .find(|tool| tool["name"] == "send_session_input")
        .expect("send_session_input");
    let member_id = send["inputSchema"]["properties"]["member_id"]["description"]
        .as_str()
        .expect("member_id description");
    assert!(member_id.contains("identity_member_id"));
    assert!(member_id.contains("list_spaces"));
    assert!(member_id.contains("manage_group"));
    assert!(member_id.contains("different namespaces"));

    let list = tools
        .iter()
        .find(|tool| tool["name"] == "list_spaces")
        .expect("list_spaces");
    let list_desc = list["description"].as_str().expect("list description");
    assert!(list_desc.contains("identity_member_id"));
    assert!(list_desc.contains("lead_bot"));
}

#[test]
fn post_to_space_schema_asks_for_progress_reports() {
    let value = respond_text(classify(
        "collaboration,space",
        r#"{"jsonrpc":"2.0","id":25,"method":"tools/list"}"#,
    ));
    let tools = value["result"]["tools"].as_array().unwrap();
    let post = tools
        .iter()
        .find(|tool| tool["name"] == "post_space_message")
        .expect("post_space_message");
    let desc = post["description"].as_str().expect("description");
    assert!(
        desc.contains("ordinary assistant text") && desc.contains("in-space progress"),
        "{desc}"
    );
    assert!(
        !desc.contains("report progress during a long task"),
        "{desc}"
    );
    assert!(!desc.contains("acknowledgment/plan"), "{desc}");
    assert!(
        desc.contains("restate") || desc.contains("already posted") || desc.contains("incremental"),
        "{desc}"
    );
    assert!(
        desc.contains("lead") || desc.contains("space lead") || desc.contains("lead_bot"),
        "{desc}"
    );
    assert!(
        desc.contains("ordinary assistant text") || desc.contains("ordinary"),
        "{desc}"
    );
    assert!(desc.contains("Person"), "{desc}");
    assert!(
        post["inputSchema"]["properties"]
            .get("operation_id")
            .is_none(),
        "operation_id must not be an LLM argument"
    );
}

#[test]
fn list_space_member_schema_exposes_space_lead() {
    let value = respond_text(classify(
        "collaboration",
        r#"{"jsonrpc":"2.0","id":26,"method":"tools/list"}"#,
    ));
    let tools = value["result"]["tools"].as_array().unwrap();
    let list = tools
        .iter()
        .find(|tool| tool["name"] == "list_spaces")
        .expect("list_spaces");
    let list_desc = list["description"].as_str().expect("list description");
    assert!(
        list_desc.contains("lead_nickname") && list_desc.contains("lead_bot"),
        "{list_desc}"
    );
    assert!(
        list_desc.contains("activity")
            && list_desc.contains("waiting_for_bot")
            && list_desc.contains("working"),
        "{list_desc}"
    );
    assert!(
        list_desc.contains("BotSpace") && list_desc.contains("GroupSpace"),
        "{list_desc}"
    );
}

#[test]
fn read_only_collaboration_tools_advertise_read_only_hint() {
    let value = respond_text(classify(
        "collaboration,space",
        r#"{"jsonrpc":"2.0","id":35,"method":"tools/list"}"#,
    ));
    let tools = value["result"]["tools"].as_array().unwrap();
    for name in ["list_spaces", "read_space_messages", "memory_search"] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name}"));
        assert_eq!(tool["annotations"]["readOnlyHint"], true, "{name}");
        assert_eq!(tool["annotations"]["destructiveHint"], false, "{name}");
        assert_eq!(tool["annotations"]["openWorldHint"], false, "{name}");
    }
    let manage = tools
        .iter()
        .find(|tool| tool["name"] == "manage_group")
        .expect("manage_group");
    assert_eq!(manage["annotations"]["readOnlyHint"], false);
    assert_eq!(manage["annotations"]["destructiveHint"], true);
    assert_eq!(manage["annotations"]["idempotentHint"], false);
    assert_eq!(manage["annotations"]["openWorldHint"], false);
}

#[test]
fn tool_schema_explains_agent_mentions() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":23,"method":"tools/list"}"#,
    ));
    let description = value["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "delegate_task")
        .and_then(|tool| tool["description"].as_str())
        .expect("delegate_task description");

    assert!(description.contains("every AgentMention"));
    assert!(description.contains("[&Codex](dimo://agent/codex)"));
    assert!(description.contains("does not itself start"));
    assert!(description.contains("do NOT poll in a loop"));
    assert!(description.contains("do not call search_tool"));
}

#[test]
fn all_features_expose_orchestration_feedback_and_ask_tools() {
    let value = respond_text(classify(
        "delegation,feedback,ask",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    ));
    assert_eq!(value["result"]["tools"].as_array().unwrap().len(), 23);
}

#[test]
fn session_info_feature_is_independent() {
    let value = respond_text(classify(
        "sessions",
        r#"{"jsonrpc":"2.0","id":31,"method":"tools/list"}"#,
    ));
    let names = value["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect::<Vec<_>>();

    assert_eq!(names, vec!["get_session_info", "thread_read_history"]);
}

#[test]
fn session_control_exposes_send_cancel_and_wait_only() {
    let value = respond_text(classify(
        "session-control",
        r#"{"jsonrpc":"2.0","id":32,"method":"tools/list"}"#,
    ));
    let names = value["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect::<Vec<_>>();

    assert_eq!(
        names,
        vec![
            "send_session_input",
            "cancel_session_turn",
            "wait_for_session"
        ]
    );
}

#[test]
fn collaboration_opens_same_workspace_tools_without_session_control() {
    let value = respond_text(classify(
        "collaboration",
        r#"{"jsonrpc":"2.0","id":33,"method":"tools/list"}"#,
    ));
    let names = value["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect::<Vec<_>>();

    assert_eq!(
        names,
        vec![
            "ask_user_question",
            "request_secret",
            "get_session_info",
            "thread_read_history",
            "send_session_input",
            "list_conversations",
            "create_conversation",
            "list_spaces",
            "manage_bot",
        ]
    );
    assert!(!names.contains(&"read_space_messages"));
    assert!(!names.contains(&"post_space_message"));
    assert!(!names.contains(&"manage_group"));
    assert!(!names.contains(&"request_approval"));
    assert!(!names.contains(&"memory_search"));
    assert!(!names.contains(&"memory_write"));
    assert!(!names.contains(&"cancel_session_turn"));
    assert!(!names.contains(&"wait_for_session"));
    assert!(!names.contains(&"delegate_task"));
    assert!(!names.contains(&"thread_launch"));
    assert!(!names.contains(&"handoff"));
    assert!(!names.contains(&"ask_person"));
    assert!(!names.contains(&"resolve_card"));
    assert!(!names.contains(&"list_space_collection"));
    assert!(!names.contains(&"create_role"));
    assert!(!names.contains(&"list_collaboration_spaces"));
    assert!(!names.contains(&"post_to_space"));
}

#[test]
fn space_session_opens_the_full_collaboration_toolset() {
    let value = respond_text(classify(
        "collaboration,space",
        r#"{"jsonrpc":"2.0","id":34,"method":"tools/list"}"#,
    ));
    let names = value["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect::<Vec<_>>();

    assert_eq!(
        names,
        vec![
            "ask_user_question",
            "request_secret",
            "get_session_info",
            "thread_read_history",
            "send_session_input",
            "list_conversations",
            "create_conversation",
            "list_spaces",
            "read_space_messages",
            "post_space_message",
            "manage_bot",
            "manage_group",
            "request_approval",
            "memory_search",
            "memory_write",
        ]
    );
}

#[test]
fn collaboration_write_injects_operation_id_from_tool_use_id() {
    let mut args = json!({"space_id": "space-1", "content": "hi"});
    ensure_operation_id(
        &mut args,
        Some(&json!({"tool_use_id": "call-abc"})),
        Some(&json!(7)),
    );
    let expected = Uuid::new_v5(&Uuid::NAMESPACE_URL, b"call-abc");
    assert_eq!(args["operation_id"], expected.to_string());
}

#[test]
fn collaboration_write_injects_operation_id_from_request_id() {
    let mut args = json!({"space_id": "space-1", "content": "hi"});
    ensure_operation_id(&mut args, None, Some(&json!(42)));
    let expected = Uuid::new_v5(&Uuid::NAMESPACE_URL, b"42");
    assert_eq!(args["operation_id"], expected.to_string());
}

#[test]
fn collaboration_write_keeps_explicit_operation_id() {
    let mut args = json!({"operation_id": "550e8400-e29b-41d4-a716-446655440000"});
    ensure_operation_id(
        &mut args,
        Some(&json!({"tool_use_id": "other"})),
        Some(&json!(1)),
    );
    assert_eq!(args["operation_id"], "550e8400-e29b-41d4-a716-446655440000");
}

#[test]
fn companion_scopes_operation_id_per_call_and_instance() {
    let c1 = companion("collaboration,space");
    let c2 = companion("collaboration,space");
    let mut first = json!({"space_id": "space-1", "content": "msg 1"});
    let mut second = json!({"space_id": "space-1", "content": "msg 2"});
    let mut other_bot = json!({"space_id": "space-1", "content": "msg 1"});

    c1.ensure_call_operation_id(
        "post_space_message",
        &mut first,
        Some(&json!({"progressToken": 1})),
        Some(&json!(1)),
    );
    c1.ensure_call_operation_id(
        "post_space_message",
        &mut second,
        Some(&json!({"progressToken": 1})),
        Some(&json!(1)),
    );
    c2.ensure_call_operation_id(
        "post_space_message",
        &mut other_bot,
        Some(&json!({"progressToken": 1})),
        Some(&json!(1)),
    );

    let op1 = first["operation_id"].as_str().unwrap();
    let op2 = second["operation_id"].as_str().unwrap();
    let op3 = other_bot["operation_id"].as_str().unwrap();
    assert_ne!(op1, op2);
    assert_ne!(op1, op3);
    assert_ne!(op2, op3);
}

#[test]
fn manage_bot_list_agents_does_not_need_operation_id() {
    assert!(!collaboration_needs_operation_id(
        "manage_bot",
        &json!({"action": "list_agents"})
    ));
    assert!(!collaboration_needs_operation_id(
        "manage_bot",
        &json!({"action": "list_options"})
    ));
    assert!(collaboration_needs_operation_id(
        "manage_bot",
        &json!({"action": "create", "nickname": "Bot"})
    ));
    assert!(collaboration_needs_operation_id(
        "manage_bot",
        &json!({"action": "update"})
    ));
}

#[test]
fn session_send_requires_explicit_operation_id() {
    let companion = companion("session-control");
    let error = companion
        .build_message(
            "send_session_input",
            &json!({
                "conversation_id": "550e8400-e29b-41d4-a716-446655440000",
                "text": "continue"
            }),
            None,
        )
        .unwrap_err();
    assert_eq!(error, "operation_id is required");
}

#[test]
fn delegate_reads_progress_token_as_parent_tool_use_id() {
    let companion = companion("delegation");
    let message = companion
        .build_message(
            "delegate_to_agent",
            &json!({"agent_type":"codex","task":"x"}),
            Some(&json!({"progressToken": "call-1"})),
        )
        .unwrap();
    match message {
        BrokerMessage::Call(req) => assert_eq!(req.parent_tool_use_id, "call-1"),
        _ => panic!("expected Call"),
    }
}

#[test]
fn tools_call_classifies_as_call() {
    let action = classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"delegate_task","arguments":{"target":{"agent_id":"codex"},"task":"x"}}}"#,
    );
    match action {
        LineAction::Call { name, .. } => assert_eq!(name, "delegate_task"),
        _ => panic!("expected Call"),
    }
}

#[test]
fn cancelled_notification_classifies_as_cancel() {
    let action = classify(
        "delegation",
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#,
    );
    match action {
        LineAction::Cancel { request_id } => assert_eq!(request_id, Some(json!(7))),
        _ => panic!("expected Cancel"),
    }
}

#[test]
fn other_notifications_are_ignored() {
    assert!(matches!(
        classify(
            "delegation",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        ),
        LineAction::Ignore
    ));
}

#[test]
fn unknown_method_errors() {
    let value = respond_text(classify(
        "delegation",
        r#"{"jsonrpc":"2.0","id":9,"method":"nope"}"#,
    ));
    assert_eq!(value["error"]["code"], -32601);
}

#[test]
fn companion_prefers_http_when_a_server_url_is_present() {
    let injected = Companion::new(Args {
        parent_connection_id: "conn-1".to_string(),
        socket_path: "/tmp/dimo-delegation.sock".to_string(),
        token: "tok".to_string(),
        features: CompanionFeatures::parse(Some("delegation")),
        server_url: Some("http://127.0.0.1:9".to_string()),
        server_token: Some("plugin-token".to_string()),
        conversation_id: Some("conv".to_string()),
        workspace_root: None,
        product: "delegation".to_string(),
        exposure_mode: ExposureMode::Full,
    });
    assert!(injected.uses_http());
    let native = Companion::new(Args {
        parent_connection_id: String::new(),
        socket_path: String::new(),
        token: "plugin-token".to_string(),
        features: CompanionFeatures::parse(Some("delegation")),
        server_url: Some("http://127.0.0.1:9".to_string()),
        server_token: Some("plugin-token".to_string()),
        conversation_id: None,
        workspace_root: None,
        product: "delegation".to_string(),
        exposure_mode: ExposureMode::Full,
    });
    assert!(native.uses_http());
}

#[test]
fn bot_v2_companion_prefers_bound_session_token_for_http_calls() {
    let coordinator_no_server_token = Companion::new(Args {
        parent_connection_id: "conn-bot".to_string(),
        socket_path: "/tmp/dimo-delegation.sock".to_string(),
        token: "bot-session-token-1".to_string(),
        features: CompanionFeatures::parse(Some("bot-coordinator,feedback,ask")),
        server_url: Some("http://127.0.0.1:9".to_string()),
        server_token: None,
        conversation_id: Some("conv-bot".to_string()),
        workspace_root: None,
        product: "bot-coordinator".to_string(),
        exposure_mode: ExposureMode::Full,
    });
    assert_eq!(
        coordinator_no_server_token.effective_bearer_token(),
        Some("bot-session-token-1")
    );

    let worker_with_server_token = Companion::new(Args {
        parent_connection_id: "conn-worker".to_string(),
        socket_path: "/tmp/dimo-delegation.sock".to_string(),
        token: "worker-session-token-2".to_string(),
        features: CompanionFeatures::parse(Some("bot-worker,feedback,ask")),
        server_url: Some("http://127.0.0.1:9".to_string()),
        server_token: Some("shared-product-token".to_string()),
        conversation_id: Some("conv-worker".to_string()),
        workspace_root: None,
        product: "bot-worker".to_string(),
        exposure_mode: ExposureMode::Full,
    });
    assert_eq!(
        worker_with_server_token.effective_bearer_token(),
        Some("worker-session-token-2")
    );
}

#[test]
fn http_client_builds_after_crypto_provider_install() {
    client::install_rustls_crypto_provider();
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .expect("sidecar HTTP client requires an installed rustls provider");
}

#[test]
fn conversation_id_falls_back_to_the_parent_process_env() {
    assert_eq!(
        resolve_conversation_id(Some("from-flag".to_string())).as_deref(),
        Some("from-flag")
    );
    // SAFETY: this process-local env key is only read by resolve_conversation_id
    // in this test and is restored afterwards.
    let previous = std::env::var("DIMO_CONVERSATION_ID").ok();
    unsafe {
        std::env::set_var("DIMO_CONVERSATION_ID", " from-env ");
    }
    assert_eq!(resolve_conversation_id(None).as_deref(), Some("from-env"));
    unsafe {
        match previous {
            Some(value) => std::env::set_var("DIMO_CONVERSATION_ID", value),
            None => std::env::remove_var("DIMO_CONVERSATION_ID"),
        }
    }
}

#[test]
fn feature_gate_rejects_disabled_tool() {
    let c = companion("delegation");
    assert!(!c.features.allows_tool("check_user_feedback"));
    assert!(c.features.allows_tool("delegate_task"));
    assert!(c.features.allows_tool("thread_launch"));
    assert!(c.features.allows_tool("orchestrator_capabilities"));
    assert!(!c.features.allows_tool("delegate_to_agent"));
}

#[test]
fn build_message_validates_status_args() {
    let c = companion("delegation");
    let err = c
        .build_message("get_delegation_status", &json!({ "task_ids": [] }), None)
        .unwrap_err();
    assert!(err.contains("non-empty"));
}

// End-to-end transport round-trip over the real platform socket.
#[cfg(windows)]
#[tokio::test]
async fn call_broker_round_trips_over_named_pipe() {
    use delegation_proto::{
        BrokerResponse, DelegationTaskReport, TaskStatus, read_frame, write_frame,
    };
    use tokio::net::windows::named_pipe::ServerOptions;

    let path = format!(r"\\.\pipe\dimo-mcp-test-{}", std::process::id());
    let server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&path)
        .unwrap();
    let server_task = tokio::spawn(async move {
        let mut conn = server;
        conn.connect().await.unwrap();
        let received: BrokerMessage = read_frame(&mut conn).await.unwrap();
        let response = BrokerResponse::Task(DelegationTaskReport {
            task_id: Some("t1".to_string()),
            status: TaskStatus::Running,
            child_session_id: None,
            agent_type: None,
            text: None,
            error_code: None,
            message: None,
            duration_ms: None,
        });
        write_frame(&mut conn, &response).await.unwrap();
        received
    });

    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let message = BrokerMessage::Status(BrokerStatusRequest {
        token: "tok".to_string(),
        task_ids: vec!["t1".to_string()],
        wait_ms: None,
    });
    let response = client::call_broker(&path, &message)
        .await
        .unwrap()
        .into_outcome();
    assert_eq!(response["status"], "running");
    assert!(matches!(
        server_task.await.unwrap(),
        BrokerMessage::Status(_)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn call_broker_round_trips_over_uds() {
    use delegation_proto::{
        BrokerResponse, DelegationTaskReport, TaskStatus, read_frame, write_frame,
    };

    let dir = std::env::temp_dir();
    let path = dir.join(format!("dimo-mcp-test-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let path_str = path.to_string_lossy().to_string();
    let server_task = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let received: BrokerMessage = read_frame(&mut conn).await.unwrap();
        let response = BrokerResponse::Task(DelegationTaskReport {
            task_id: Some("t1".to_string()),
            status: TaskStatus::Running,
            child_session_id: None,
            agent_type: None,
            text: None,
            error_code: None,
            message: None,
            duration_ms: None,
        });
        write_frame(&mut conn, &response).await.unwrap();
        received
    });

    let message = BrokerMessage::Status(BrokerStatusRequest {
        token: "tok".to_string(),
        task_ids: vec!["t1".to_string()],
        wait_ms: None,
    });
    let response = client::call_broker(&path_str, &message)
        .await
        .unwrap()
        .into_outcome();
    assert_eq!(response["status"], "running");
    assert!(matches!(
        server_task.await.unwrap(),
        BrokerMessage::Status(_)
    ));
}

#[test]
fn thread_read_history_maps_item_ids_to_session_info_and_never_exposes_tool_search() {
    let comp = companion("sessions");
    assert!(comp.features.allows_tool("thread_read_history"));
    assert!(!comp.features.allows_tool("tool_search"));

    let listed = respond_text(classify(
        "sessions",
        r#"{"jsonrpc":"2.0","id":77,"method":"tools/list"}"#,
    ));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"thread_read_history"));
    assert!(!names.contains(&"tool_search"));

    let msg = comp
        .build_message(
            "thread_read_history",
            &json!({
                "conversation_id": "550e8400-e29b-41d4-a716-446655440000",
                "item_ids": ["row-1", "row-2"]
            }),
            None,
        )
        .expect("valid thread_read_history message");
    match msg {
        BrokerMessage::SessionInfo(req) => {
            assert_eq!(req.conversation_id, "550e8400-e29b-41d4-a716-446655440000");
            assert_eq!(req.max_messages, 0);
            assert_eq!(req.history.item_ids, vec!["row-1", "row-2"]);
            assert!(req.history.is_paged());
        }
        other => panic!("unexpected broker message: {other:?}"),
    }

    let err = comp
        .build_message("thread_read_history", &json!({ "item_ids": [] }), None)
        .expect_err("empty item_ids must be rejected");
    assert!(err.contains("item_ids"));
}

const ALL_FEATURES: &str =
    "delegation,feedback,ask,sessions,session-control,collaboration,space,pulse,workflow";

async fn call_tool_json(
    comp: &Arc<Companion>,
    id: i64,
    name: &str,
    arguments: Value,
) -> Value {
    let inflight = Arc::new(Inflight::default());
    let sink = Arc::new(Mutex::new(Vec::<u8>::new()));
    comp.run_call_into(
        Some(json!(id)),
        name.to_string(),
        arguments,
        None,
        inflight,
        sink.clone(),
    )
    .await;
    let bytes = sink.lock().await.clone();
    let line = String::from_utf8(bytes).expect("utf-8 json-rpc response");
    serde_json::from_str(line.trim()).expect("valid json-rpc response")
}

fn assert_strict_json_schema_node(node: &Value, path: &str) {
    let obj = node
        .as_object()
        .unwrap_or_else(|| panic!("{path}: schema node must be a JSON object"));
    let ty = obj
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{path}: schema node must declare a single string `type`"));
    assert!(
        matches!(
            ty,
            "object" | "array" | "string" | "integer" | "number" | "boolean"
        ),
        "{path}: unexpected JSON schema type `{ty}`"
    );
    if ty == "array" {
        let items = obj
            .get("items")
            .unwrap_or_else(|| panic!("{path}: array schema must define `items`"));
        assert_strict_json_schema_node(items, &format!("{path}.items"));
    }
    if ty == "object" {
        if let Some(props) = obj.get("properties") {
            let prop_map = props
                .as_object()
                .unwrap_or_else(|| panic!("{path}: `properties` must be a JSON object"));
            for (key, value) in prop_map {
                assert_strict_json_schema_node(value, &format!("{path}.properties.{key}"));
            }
        } else {
            assert!(
                obj.get("additionalProperties").is_some(),
                "{path}: object schema without `properties` must declare `additionalProperties`"
            );
        }
    }
}

#[test]
fn exposure_mode_resolves_cli_env_and_default_full() {
    assert_eq!(
        ExposureMode::resolve_with_env(None, None).unwrap(),
        ExposureMode::Full
    );
    assert_eq!(
        ExposureMode::resolve_with_env(None, Some("deferred_proxy")).unwrap(),
        ExposureMode::DeferredProxy
    );
    assert_eq!(
        ExposureMode::resolve_with_env(None, Some("deferred-proxy")).unwrap(),
        ExposureMode::DeferredProxy
    );
    assert_eq!(
        ExposureMode::resolve_with_env(Some("full"), Some("deferred_proxy")).unwrap(),
        ExposureMode::Full,
        "explicit CLI flag must take precedence over env var"
    );
    assert_eq!(
        ExposureMode::resolve_with_env(Some("deferred_proxy"), Some("full")).unwrap(),
        ExposureMode::DeferredProxy
    );
    assert!(ExposureMode::resolve_with_env(Some("bogus"), None).is_err());
    assert!(ExposureMode::resolve_with_env(None, Some("bogus")).is_err());
}

#[test]
fn deferred_proxy_tools_list_is_compact_and_filters_core_tools_by_features() {
    let full_comp = companion_with_mode(ALL_FEATURES, ExposureMode::Full);
    let deferred_comp = companion_with_mode(ALL_FEATURES, ExposureMode::DeferredProxy);
    let req = json!({ "jsonrpc": "2.0", "id": 100, "method": "tools/list" });

    let LineAction::Respond(full_raw) = full_comp.classify(&req) else {
        panic!("expected full Respond");
    };
    let LineAction::Respond(deferred_raw) = deferred_comp.classify(&req) else {
        panic!("expected deferred Respond");
    };

    assert!(
        deferred_raw.len() < 12 * 1024,
        "DeferredProxy tools/list must stay < 12 KB, got {} bytes",
        deferred_raw.len()
    );
    assert!(
        full_raw.len() > 50 * 1024,
        "expected full superagent tools/list to be > 50 KB for meaningful reduction check, got {} bytes",
        full_raw.len()
    );
    assert!(
        deferred_raw.len() * 4 < full_raw.len(),
        "DeferredProxy ({} bytes) should be vastly smaller than Full ({} bytes)",
        deferred_raw.len(),
        full_raw.len()
    );

    let deferred_json: Value = serde_json::from_str(&deferred_raw).unwrap();
    let names: Vec<&str> = deferred_json["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "orchestrator_capabilities",
            "delegate_task",
            "task_status",
            "worktree_status",
            "worktree_switch",
            "ask_user_question",
            "request_secret",
            "tool_search",
            "tool_call",
        ]
    );

    // Feature filtering still applies to core tools in DeferredProxy mode.
    let pulse_only = companion_with_mode("pulse", ExposureMode::DeferredProxy);
    let pulse_listed = respond_text(pulse_only.classify(&req));
    let pulse_names: Vec<&str> = pulse_listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(pulse_names, vec!["tool_search", "tool_call"]);
}

#[tokio::test]
async fn full_exposure_mode_never_exposes_or_allows_proxy_tools() {
    let comp = companion_with_mode(ALL_FEATURES, ExposureMode::Full);
    let listed = respond_text(comp.classify(&json!({
        "jsonrpc": "2.0",
        "id": 101,
        "method": "tools/list"
    })));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(!names.contains(&"tool_search"));
    assert!(!names.contains(&"tool_call"));

    let search_err = call_tool_json(&comp, 102, "tool_search", json!({ "query": "workflow" })).await;
    assert_eq!(search_err["error"]["code"], -32601);

    let call_err = call_tool_json(
        &comp,
        103,
        "tool_call",
        json!({ "name": "pulse_catalog_inspect", "arguments": {} }),
    )
    .await;
    assert_eq!(call_err["error"]["code"], -32601);
}

#[tokio::test]
async fn tool_search_matches_by_name_description_group_and_empty_query() {
    let comp = companion_with_mode(ALL_FEATURES, ExposureMode::DeferredProxy);

    // 1. Exact/substring name match
    let by_name = call_tool_json(
        &comp,
        201,
        "tool_search",
        json!({ "query": "workflow_cancel_run" }),
    )
    .await;
    let matches = by_name["result"]["structuredContent"]["matches"]
        .as_array()
        .expect("matches array");
    assert!(!matches.is_empty());
    assert_eq!(matches[0]["name"], "workflow_cancel_run");
    assert_eq!(matches[0]["group"], "workflow");
    assert_eq!(matches[0]["deferred"], true);
    assert_eq!(matches[0]["annotations"]["readOnlyHint"], false);
    assert_eq!(matches[0]["annotations"]["destructiveHint"], true);
    assert_eq!(matches[0]["inputSchema"]["type"], "object");
    assert!(
        matches[0]["inputSchema"]["properties"]
            .get("runId")
            .is_some()
    );

    // 2. Description keyword match
    let by_desc = call_tool_json(
        &comp,
        202,
        "tool_search",
        json!({ "query": "BM25 long-term memory" }),
    )
    .await;
    let desc_matches = by_desc["result"]["structuredContent"]["matches"]
        .as_array()
        .unwrap();
    assert!(
        desc_matches.iter().any(|m| m["name"] == "memory_search"),
        "expected memory_search in description matches: {desc_matches:?}"
    );

    // 3. Group filter + query
    let by_group = call_tool_json(
        &comp,
        203,
        "tool_search",
        json!({ "group": "pulse", "query": "dry_run" }),
    )
    .await;
    let group_matches = by_group["result"]["structuredContent"]["matches"]
        .as_array()
        .unwrap();
    assert!(!group_matches.is_empty());
    assert_eq!(group_matches[0]["name"], "pulse_rule_dry_run");
    assert_eq!(group_matches[0]["annotations"]["readOnlyHint"], true);
    assert!(group_matches.iter().all(|m| m["group"] == "pulse"));

    // 4. Empty/broad query honors default limit (10) and clamps max limit (25)
    let default_list = call_tool_json(&comp, 204, "tool_search", json!({})).await;
    let default_sc = &default_list["result"]["structuredContent"];
    assert_eq!(default_sc["returned"], 10);
    assert_eq!(default_sc["totalEnabled"], comp.all_tools.len());

    let clamped_list = call_tool_json(&comp, 205, "tool_search", json!({ "limit": 999 })).await;
    assert_eq!(clamped_list["result"]["structuredContent"]["returned"], 25);
}

#[tokio::test]
async fn tool_call_proxies_enabled_tool_and_rejects_disabled_unknown_and_recursive_calls() {
    let comp = Arc::new(Companion::new(Args {
        parent_connection_id: "conn-1".to_string(),
        socket_path: String::new(),
        token: "tok".to_string(),
        features: CompanionFeatures::parse(Some("delegation,pulse")),
        server_url: None,
        server_token: None,
        conversation_id: None,
        workspace_root: None,
        product: "delegation".to_string(),
        exposure_mode: ExposureMode::DeferredProxy,
    }));

    // 1. Proxies directly to enabled deferred tool (`pulse_catalog_inspect`) and returns exact real result.
    let direct = call_tool_json(
        &comp,
        301,
        "pulse_catalog_inspect",
        json!({ "category": "presets" }),
    )
    .await;
    let proxied = call_tool_json(
        &comp,
        302,
        "tool_call",
        json!({
            "name": "pulse_catalog_inspect",
            "arguments": { "category": "presets" }
        }),
    )
    .await;
    assert_eq!(proxied["result"], direct["result"]);
    assert_eq!(
        proxied["result"]["structuredContent"]["workflowPresets"]
            .as_array()
            .unwrap()
            .len(),
        5
    );

    // 2. Rejects disabled tool (workflow feature not enabled).
    let disabled = call_tool_json(
        &comp,
        303,
        "tool_call",
        json!({
            "name": "workflow_catalog",
            "arguments": {}
        }),
    )
    .await;
    assert_eq!(disabled["error"]["code"], -32601);
    assert!(
        disabled["error"]["message"]
            .as_str()
            .unwrap()
            .contains("workflow_catalog")
    );

    // 3. Rejects unknown tool.
    let unknown = call_tool_json(
        &comp,
        304,
        "tool_call",
        json!({ "name": "nonexistent_tool", "arguments": {} }),
    )
    .await;
    assert_eq!(unknown["error"]["code"], -32601);

    // 4. Rejects recursive tool_call and tool_search loops.
    let recursive_call = call_tool_json(
        &comp,
        305,
        "tool_call",
        json!({
            "name": "tool_call",
            "arguments": { "name": "pulse_catalog_inspect", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(recursive_call["error"]["code"], -32602);
    assert!(
        recursive_call["error"]["message"]
            .as_str()
            .unwrap()
            .contains("recursive")
    );

    let recursive_search = call_tool_json(
        &comp,
        306,
        "tool_call",
        json!({
            "name": "tool_search",
            "arguments": { "query": "pulse" }
        }),
    )
    .await;
    assert_eq!(recursive_search["error"]["code"], -32602);

    // 5. Rejects non-object arguments.
    let bad_args = call_tool_json(
        &comp,
        307,
        "tool_call",
        json!({ "name": "pulse_catalog_inspect", "arguments": "not-an-object" }),
    )
    .await;
    assert_eq!(bad_args["error"]["code"], -32602);
}

#[test]
fn every_tool_in_full_and_deferred_modes_has_valid_annotations_and_strict_json_schema() {
    let required_read_only = [
        "orchestrator_capabilities",
        "environment_links",
        "task_status",
        "thread_list",
        "thread_read",
        "thread_wait",
        "project_list",
        "project_read",
        "worktree_status",
        "get_session_info",
        "thread_read_history",
        "list_conversations",
        "list_spaces",
        "read_space_messages",
        "memory_search",
        "check_user_feedback",
        "pulse_catalog_inspect",
        "pulse_rule_dry_run",
        "workflow_source_read",
        "workflow_validate",
        "workflow_catalog",
        "workflow_run_inspect",
        "tool_search",
    ];
    let required_destructive = [
        "task_cancel",
        "thread_interrupt",
        "worktree_switch",
        "workflow_cancel_run",
        "manage_group",
    ];

    for mode in [ExposureMode::Full, ExposureMode::DeferredProxy] {
        let comp = companion_with_mode(ALL_FEATURES, mode);
        let listed = respond_text(comp.classify(&json!({
            "jsonrpc": "2.0",
            "id": 400,
            "method": "tools/list"
        })));
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert!(!tools.is_empty());

        for tool in tools {
            let name = tool["name"].as_str().expect("tool name");
            let schema = tool
                .get("inputSchema")
                .unwrap_or_else(|| panic!("{name}: missing inputSchema"));
            assert_eq!(
                schema.get("type").and_then(Value::as_str),
                Some("object"),
                "{name}: root inputSchema.type must be object"
            );
            assert_strict_json_schema_node(schema, &format!("{name}.inputSchema"));

            let annotations = tool
                .get("annotations")
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("{name}: missing annotations"));
            for hint in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(
                    annotations.get(hint).and_then(Value::as_bool).is_some(),
                    "{name}: annotations.{hint} must be boolean"
                );
            }

            let read_only = annotations["readOnlyHint"].as_bool().unwrap();
            let destructive = annotations["destructiveHint"].as_bool().unwrap();
            if required_read_only.contains(&name) {
                assert!(read_only, "{name}: expected readOnlyHint == true");
                assert!(!destructive, "{name}: expected destructiveHint == false");
            }
            if required_destructive.contains(&name) {
                assert!(!read_only, "{name}: expected readOnlyHint == false");
                assert!(destructive, "{name}: expected destructiveHint == true");
            }
        }
    }
}

#[test]
fn request_secret_validates_and_builds_broker_message() {
    let comp = companion_with_mode("ask", ExposureMode::Full);
    assert!(comp.features.allows_tool("request_secret"));

    let valid = json!({
        "title": "API Credentials",
        "reason": "Needed to authenticate",
        "fields": [
            { "id": "api_key", "label": "API Key", "delivery": "secret_ref" },
            { "id": "cert", "label": "TLS Cert", "required": false, "delivery": "file" }
        ]
    });
    let msg = comp
        .build_message("request_secret", &valid, None)
        .expect("valid request_secret should build BrokerMessage::RequestSecret");
    match msg {
        BrokerMessage::RequestSecret(req) => {
            assert_eq!(req.token, comp.token);
            assert_eq!(req.request["title"], "API Credentials");
            assert_eq!(req.request["fields"].as_array().unwrap().len(), 2);
        }
        other => panic!("expected BrokerMessage::RequestSecret, got {other:?}"),
    }

    let invalid = json!({
        "title": "",
        "fields": []
    });
    let err = comp
        .build_message("request_secret", &invalid, None)
        .expect_err("invalid request_secret should fail validation");
    assert!(err.contains("title"), "expected title error: {err}");
    assert!(err.contains("fields"), "expected fields error: {err}");
}

