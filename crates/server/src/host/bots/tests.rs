use application::{DomainCommand, Principal};
use remote_protocol::OperationId;
use serde_json::json;

use super::{AutomationUpdateArgs, BotChatSendArgs, GroupChatSendArgs, handles};
use crate::bot_runtime::test_support::build_bot_host_test_harness;

#[test]
fn handles_covers_all_bot_v2_and_group_v2_domain_commands() {
    let bot_and_group_commands: Vec<DomainCommand> = DomainCommand::ALL
        .iter()
        .copied()
        .filter(|cmd| {
            cmd.as_str().starts_with("bot_v2.") || cmd.as_str().starts_with("group_v2.")
        })
        .collect();

    assert_eq!(
        bot_and_group_commands.len(),
        78,
        "expected all 78 bot_v2.* + group_v2.* DomainCommands"
    );
    for cmd in bot_and_group_commands {
        assert!(
            handles(cmd),
            "host::bots::handles must cover command `{}`",
            cmd.as_str()
        );
    }
}

#[tokio::test]
async fn guided_connector_setup_and_oauth_start_roundtrip() {
    let harness = build_bot_host_test_harness().await;
    let principal = Principal::local_desktop();

    let created = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "request": {
                    "name": "Google Helper",
                    "slug": "google-helper",
                    "defaultAgentId": "claude_code",
                    "skipBootstrapGreeting": true
                }
            }),
        )
        .await
        .expect("bot_v2.create");
    let bot_id = created.data["id"].as_str().expect("bot id").to_string();

    let setup = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.connector_setup_start",
            OperationId::new(),
            json!({
                "botId": bot_id,
                "provider": "google",
                "reason": "Search Gmail and manage Calendar"
            }),
        )
        .await
        .expect("bot_v2.connector_setup_start");
    let redirect_uri = setup.data["redirectUri"]
        .as_str()
        .expect("redirectUri");
    assert!(redirect_uri.starts_with("http://127.0.0.1:"));
    assert_eq!(setup.data["offer"]["provider"], "google");
    assert_eq!(
        setup.data["offer"]["suggestedConfig"]["guidedWizard"],
        json!(true)
    );
    let offer_id = setup.data["offer"]["offerId"]
        .as_str()
        .expect("offerId")
        .to_string();

    let oauth = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.connector_oauth_start",
            OperationId::new(),
            json!({
                "botId": bot_id,
                "offerId": offer_id,
                "provider": "google",
                "clientId": "test-google-client-id.apps.googleusercontent.com",
                "selectedServices": ["gmail", "calendar"]
            }),
        )
        .await
        .expect("bot_v2.connector_oauth_start");
    let session_id = oauth.data["sessionId"].as_str().expect("sessionId");
    let authorize_url = oauth.data["authorizeUrl"].as_str().expect("authorizeUrl");
    assert!(authorize_url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    assert!(authorize_url.contains("gmail.readonly"));
    assert!(authorize_url.contains("calendar"));
    assert!(authorize_url.contains("contacts.readonly"));

    let status = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.connector_oauth_status",
            OperationId::new(),
            json!({ "sessionId": session_id }),
        )
        .await
        .expect("bot_v2.connector_oauth_status");
    assert_eq!(status.data["status"], "pending");
}

#[test]
fn automation_update_args_distinguishes_absent_null_and_value() {
    let parsed: AutomationUpdateArgs = serde_json::from_value(json!({
        "botId": "bot_1",
        "automationId": "memory-tidy-up",
        "schedule": null,
        "modelId": "claude-sonnet-4-5"
    }))
    .expect("parse AutomationUpdateArgs");

    assert_eq!(parsed.schedule, Some(None));
    assert_eq!(parsed.model_id, Some(Some("claude-sonnet-4-5".to_string())));

    let omitted: AutomationUpdateArgs = serde_json::from_value(json!({
        "botId": "bot_1",
        "automationId": "memory-tidy-up",
        "enabled": false
    }))
    .expect("parse omitted AutomationUpdateArgs");
    assert_eq!(omitted.schedule, None);
    assert_eq!(omitted.model_id, None);
}

#[tokio::test]
async fn end_to_end_command_registry_dispatch_for_bots_items_workers_files_memory_connectors_and_groups()
 {
    let harness = build_bot_host_test_harness().await;
    let principal = Principal::local_desktop();
    let mut event_rx = harness.events.subscribe();

    // 1. Create & list bots
    let created = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "request": {
                    "name": "Ops Captain",
                    "slug": "ops-captain",
                    "defaultAgentId": "claude_code",
                    "defaultModel": "claude-sonnet-4-5"
                }
            }),
        )
        .await
        .expect("bot_v2.create");
    let bot_id = created.data["id"].as_str().expect("bot id").to_string();
    assert_eq!(created.data["slug"], "ops-captain");

    let listed = harness
        .commands
        .execute_name(&principal, "bot_v2.list", OperationId::new(), json!({}))
        .await
        .expect("bot_v2.list");
    assert_eq!(listed.data.as_array().map(Vec::len), Some(1));

    // 2. Read & write Bot Home files
    let files = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.home_list_files",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.home_list_files");
    assert!(
        files
            .data
            .as_array()
            .is_some_and(|entries| entries.iter().any(|e| e["relativePath"] == "SOUL.md"))
    );

    let written = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.home_write_file",
            OperationId::new(),
            json!({
                "botId": bot_id,
                "relativePath": "SOUL.md",
                "content": "# Ops Captain\nKeep production healthy.\n"
            }),
        )
        .await
        .expect("bot_v2.home_write_file");
    assert!(
        written.data["content"]
            .as_str()
            .unwrap_or("")
            .contains("Keep production healthy")
    );

    let read_back = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.home_read_file",
            OperationId::new(),
            json!({
                "botId": bot_id,
                "relativePath": "SOUL.md"
            }),
        )
        .await
        .expect("bot_v2.home_read_file");
    assert_eq!(read_back.data["content"], written.data["content"]);

    // 3. Create item, list items, dispatch/inspect/steer/hand_over/cancel worker
    let item = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.item_create",
            OperationId::new(),
            json!({
                "request": {
                    "botId": bot_id,
                    "title": "Audit deployment logs",
                    "summary": "Check latest rollout",
                    "sourceKind": "user",
                    "priority": "high"
                }
            }),
        )
        .await
        .expect("bot_v2.item_create");
    let item_id = item.data["id"].as_str().expect("item id").to_string();

    let worker = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.worker_dispatch",
            OperationId::new(),
            json!({
                "request": {
                    "botId": bot_id,
                    "itemId": item_id,
                    "prompt": "Inspect latest rollout status",
                    "worktreeStrategy": "scratch",
                    "agentId": "claude_code"
                }
            }),
        )
        .await
        .expect("bot_v2.worker_dispatch");
    let worker_run_id = worker.data["id"].as_str().expect("worker id").to_string();

    let items_list = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.items_list",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.items_list");
    assert_eq!(items_list.data["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        items_list.data["workersByItemId"][&item_id]
            .as_array()
            .map(Vec::len),
        Some(1)
    );

    let inspected = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.worker_inspect",
            OperationId::new(),
            json!({ "workerRunId": worker_run_id }),
        )
        .await
        .expect("bot_v2.worker_inspect");
    assert_eq!(inspected.data["worker"]["id"], worker_run_id);

    let topology = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.workspace_topology",
            OperationId::new(),
            json!({}),
        )
        .await
        .expect("bot_v2.workspace_topology");
    assert!(topology.data["generatedAt"].is_string());

    // 4. Memory snapshot, tidy dry-run, history, re-add guard, automations
    let memory = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.memory_get",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.memory_get");
    assert_eq!(memory.data["botId"], bot_id);

    let tidy = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.memory_tidy_run",
            OperationId::new(),
            json!({ "botId": bot_id, "dryRun": true }),
        )
        .await
        .expect("bot_v2.memory_tidy_run");
    assert_eq!(tidy.data["botId"], bot_id);
    assert!(tidy.data["id"].is_string());

    let automations = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.automations_list",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.automations_list");
    assert!(automations.data.as_array().is_some_and(|a| a.len() >= 2));

    // 5. Connector account save + binding upsert/list
    let account = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.connector_account_save",
            OperationId::new(),
            json!({
                "provider": "github",
                "label": "Ops Token",
                "authKind": "api_key",
                "secretPayload": { "token": "ghp_test_secret_value" }
            }),
        )
        .await
        .expect("bot_v2.connector_account_save");
    let account_id = account.data["id"].as_str().expect("account id").to_string();

    let binding = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.connector_binding_upsert",
            OperationId::new(),
            json!({
                "ownerKind": "bot",
                "ownerId": bot_id,
                "bindingId": "github-ops",
                "connectorKind": "mcp_server",
                "accountId": account_id,
                "configJson": { "url": "https://api.github.com/mcp" },
                "allowedTools": ["list_issues"],
                "inheritableByWorkers": true,
                "enabled": true
            }),
        )
        .await
        .expect("bot_v2.connector_binding_upsert");
    assert_eq!(binding.data["bindingId"], "github-ops");

    let bindings = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.connector_bindings_list",
            OperationId::new(),
            json!({ "ownerKind": "bot", "ownerId": bot_id }),
        )
        .await
        .expect("bot_v2.connector_bindings_list");
    assert_eq!(bindings.data.as_array().map(Vec::len), Some(1));

    // 6. Group Space v2 create & list
    let group = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.create",
            OperationId::new(),
            json!({
                "name": "Incident War Room",
                "governanceMode": "lead_coordinated",
                "members": [{ "botId": bot_id, "role": "lead" }]
            }),
        )
        .await
        .expect("group_v2.create");
    let group_id = group.data["group"]["id"]
        .as_str()
        .expect("group id")
        .to_string();

    let groups = harness
        .commands
        .execute_name(&principal, "group_v2.list", OperationId::new(), json!({}))
        .await
        .expect("group_v2.list");
    assert_eq!(groups.data.as_array().map(Vec::len), Some(1));

    let group_items = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.items_list",
            OperationId::new(),
            json!({ "groupId": group_id }),
        )
        .await
        .expect("group_v2.items_list");
    assert!(group_items.data.is_array());

    // Verify BotHostEvent -> HostEventBus bridge emitted canonical `bot-v2-host-event`
    let received = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            match event_rx.recv().await {
                Ok(ev) if ev.channel == crate::host::events::BOT_V2_HOST_EVENT => {
                    return Some(ev);
                }
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    })
    .await
    .ok()
    .flatten();
    assert!(
        received.is_some(),
        "expected BotHostEvent to be bridged onto HostEventBus channel `bot-v2-host-event`"
    );
}

#[tokio::test]
async fn server_router_mounts_bot_mcp_relay_and_power_resume_endpoints() {
    use axum::{
        body::{Body, to_bytes},
        http::{Method, Request, StatusCode, header},
    };
    use tower::ServiceExt as _;

    let harness = build_bot_host_test_harness().await;
    let router = harness.server.runtime().router();
    let principal = Principal::local_desktop();

    let created = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "request": {
                    "name": "Relay Guard",
                    "slug": "relay-guard"
                }
            }),
        )
        .await
        .expect("create bot for relay test");
    let bot_id = created.data["id"].as_str().expect("bot id");
    let relay_token = harness.bots.relay_tokens.issue_coordinator_token(bot_id);

    // 1. POST /mcp/bot/{bot_id} with valid coordinator relay bearer token responds with JSON-RPC tools/list
    let relay_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/mcp/bot/{bot_id}"))
        .header(header::AUTHORIZATION, format!("Bearer {relay_token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list",
                "params": {}
            })
            .to_string(),
        ))
        .expect("build relay request");
    let relay_resp = router
        .clone()
        .oneshot(relay_req)
        .await
        .expect("relay oneshot");
    assert_eq!(relay_resp.status(), StatusCode::OK);
    let relay_body = to_bytes(relay_resp.into_body(), 1024 * 64)
        .await
        .expect("read relay body");
    let relay_json: serde_json::Value =
        serde_json::from_slice(&relay_body).expect("parse relay json");
    assert!(relay_json["result"]["tools"].is_array());

    // 2. POST /api/pulse/power-resume with valid host bearer token returns PowerResumeCatchupReport
    let power_req = Request::builder()
        .method(Method::POST)
        .uri("/api/pulse/power-resume")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", harness.token.as_str()),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "event": "resume",
                "sleepDurationSecs": 120
            })
            .to_string(),
        ))
        .expect("build power-resume request");
    let power_resp = router
        .oneshot(power_req)
        .await
        .expect("power-resume oneshot");
    assert_eq!(power_resp.status(), StatusCode::OK);
    let power_body = to_bytes(power_resp.into_body(), 1024 * 64)
        .await
        .expect("read power-resume body");
    let power_json: serde_json::Value =
        serde_json::from_slice(&power_body).expect("parse power-resume json");
    assert_eq!(power_json["event"], "resume");
    assert_eq!(power_json["sleepDurationSecs"], 120);
}

#[tokio::test]
async fn phase3_bot_and_group_host_commands_roundtrip() {
    let harness = build_bot_host_test_harness().await;
    let principal = Principal::local_desktop();

    // 1. Create bot with avatarJson + isSupervisor
    let created = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "request": {
                    "name": "Phase3 Bot",
                    "slug": "phase3-bot",
                    "avatarJson": "{\"shape\":\"star\",\"color\":\"#6366f1\"}",
                    "isSupervisor": true
                }
            }),
        )
        .await
        .expect("bot_v2.create");
    let bot_id = created.data["id"].as_str().expect("bot id").to_string();
    assert_eq!(created.data["isSupervisor"], true);
    assert_eq!(
        created.data["avatarJson"],
        "{\"shape\":\"star\",\"color\":\"#6366f1\"}"
    );

    // 2. Write & delete a user home file, and verify protected file deletion fails
    harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.home_write_file",
            OperationId::new(),
            json!({
                "botId": bot_id,
                "relativePath": "collection/temp.md",
                "content": "temporary note"
            }),
        )
        .await
        .expect("bot_v2.home_write_file");
    let deleted = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.home_delete_file",
            OperationId::new(),
            json!({
                "botId": bot_id,
                "relativePath": "collection/temp.md"
            }),
        )
        .await
        .expect("bot_v2.home_delete_file");
    assert_eq!(deleted.data, true);

    let protected_err = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.home_delete_file",
            OperationId::new(),
            json!({
                "botId": bot_id,
                "relativePath": "AGENTS.md"
            }),
        )
        .await;
    assert!(protected_err.is_err(), "AGENTS.md must not be deletable");

    // 3. Chat session lifecycle: ensure -> new -> list -> switch
    let first = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.chat_ensure",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.chat_ensure");
    let first_conv_id = first.data["conversationId"]
        .as_str()
        .expect("first conversationId")
        .to_string();

    let second = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.chat_new_session",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.chat_new_session");
    let second_conv_id = second.data["conversationId"]
        .as_str()
        .expect("second conversationId")
        .to_string();
    assert_ne!(first_conv_id, second_conv_id);

    let sessions = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.chat_list_sessions",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.chat_list_sessions");
    let session_list = sessions.data.as_array().expect("sessions array");
    assert_eq!(session_list.len(), 2);
    assert!(session_list.iter().any(|s| {
        s["conversationId"].as_str() == Some(second_conv_id.as_str())
            && s["isActive"].as_bool() == Some(true)
    }));

    let switched = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.chat_switch_session",
            OperationId::new(),
            json!({ "botId": bot_id, "conversationId": first_conv_id }),
        )
        .await
        .expect("bot_v2.chat_switch_session");
    assert_eq!(
        switched.data["conversationId"].as_str(),
        Some(first_conv_id.as_str())
    );

    // 4. Group with tagHue + group_v2.chat_list returns empty initially
    let group = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.create",
            OperationId::new(),
            json!({
                "name": "Phase3 Squad",
                "governanceMode": "peer_round_robin",
                "tagHue": "emerald",
                "members": [{ "botId": bot_id, "role": "member" }]
            }),
        )
        .await
        .expect("group_v2.create");
    let group_id = group.data["group"]["id"]
        .as_str()
        .expect("group id")
        .to_string();
    assert_eq!(group.data["group"]["tagHue"], "emerald");

    let chat_list = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.chat_list",
            OperationId::new(),
            json!({ "groupId": group_id }),
        )
        .await
        .expect("group_v2.chat_list");
    assert_eq!(chat_list.data.as_array().map(Vec::len), Some(0));
}

#[test]
fn bot_chat_send_args_deserializes_multimodal_images_and_file_refs_aliases() {
    let camel: BotChatSendArgs = serde_json::from_value(json!({
        "botId": "bot-1",
        "content": "Review this screenshot",
        "images": ["data:image/png;base64,AAAA"],
        "fileRefs": [
            { "path": "src/main.rs", "startLine": 10, "endLine": 25 }
        ]
    }))
    .expect("camelCase BotChatSendArgs");
    assert_eq!(camel.bot_id, "bot-1");
    assert_eq!(camel.content, "Review this screenshot");
    assert_eq!(camel.images, vec!["data:image/png;base64,AAAA"]);
    assert_eq!(camel.file_refs.len(), 1);
    assert_eq!(camel.file_refs[0].path, "src/main.rs");
    assert_eq!(camel.file_refs[0].start_line, Some(10));
    assert_eq!(camel.file_refs[0].end_line, Some(25));

    let snake: BotChatSendArgs = serde_json::from_value(json!({
        "bot_id": "bot-2",
        "images": ["img.png"],
        "file_refs": [
            { "path": "README.md" }
        ]
    }))
    .expect("snake_case BotChatSendArgs with empty default content");
    assert_eq!(snake.bot_id, "bot-2");
    assert_eq!(snake.content, "");
    assert_eq!(snake.images, vec!["img.png"]);
    assert_eq!(snake.file_refs.len(), 1);
    assert_eq!(snake.file_refs[0].path, "README.md");
}

#[test]
fn group_chat_send_args_deserializes_multimodal_images_and_file_refs_aliases() {
    let camel: GroupChatSendArgs = serde_json::from_value(json!({
        "groupId": "grp-1",
        "content": "@all inspect attachment",
        "senderName": "Alice",
        "images": ["data:image/jpeg;base64,BBBB"],
        "fileRefs": [
            { "path": "crates/server/src/bot_runtime.rs", "startLine": 1, "endLine": 40 }
        ]
    }))
    .expect("camelCase GroupChatSendArgs");
    assert_eq!(camel.group_id, "grp-1");
    assert_eq!(camel.sender_name.as_deref(), Some("Alice"));
    assert_eq!(camel.images, vec!["data:image/jpeg;base64,BBBB"]);
    assert_eq!(camel.file_refs.len(), 1);
    assert_eq!(camel.file_refs[0].path, "crates/server/src/bot_runtime.rs");

    let snake: GroupChatSendArgs = serde_json::from_value(json!({
        "group_id": "grp-2",
        "sender_name": "Bob",
        "images": ["diagram.png"],
        "file_refs": [
            { "path": "docs/architecture.md" }
        ]
    }))
    .expect("snake_case GroupChatSendArgs");
    assert_eq!(snake.group_id, "grp-2");
    assert_eq!(snake.content, "");
    assert_eq!(snake.sender_name.as_deref(), Some("Bob"));
    assert_eq!(snake.images, vec!["diagram.png"]);
    assert_eq!(snake.file_refs.len(), 1);
    assert_eq!(snake.file_refs[0].path, "docs/architecture.md");
}

#[tokio::test]
async fn bot_v2_create_accepts_skip_bootstrap_greeting_and_defaults_safely_headless() {
    let harness = build_bot_host_test_harness().await;
    let principal = Principal::local_desktop();

    // Explicit opt-out
    let opt_out = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "name": "Silent Starter",
                "slug": "silent-starter",
                "skipBootstrapGreeting": true
            }),
        )
        .await
        .expect("bot_v2.create with skipBootstrapGreeting=true");
    assert!(opt_out.data["id"].as_str().is_some());

    // Default (false): best-effort background greeting must never fail bot_v2.create
    let default_bot = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "name": "Proactive Starter",
                "slug": "proactive-starter"
            }),
        )
        .await
        .expect("bot_v2.create with default skipBootstrapGreeting");
    assert!(default_bot.data["id"].as_str().is_some());
}

#[tokio::test]
async fn p1_host_commands_connector_offers_and_group_home_usage_roundtrip() {
    let harness = build_bot_host_test_harness().await;
    let principal = Principal::local_desktop();

    let created = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "name": "Wave2 Host Bot",
                "slug": "wave2-host-bot",
                "skipBootstrapGreeting": true
            }),
        )
        .await
        .expect("bot_v2.create");
    let bot_id = created.data["id"].as_str().expect("bot id").to_string();

    // Persist an offer via BotRuntime, list via bot_v2.connector_offers_list, decide via bot_v2.connector_offer_decide
    harness
        .bots
        .persist_connector_offer(api_types::BotConnectorOfferRecord {
            offer_id: "offer_host_1".to_string(),
            bot_id: bot_id.clone(),
            connector_kind: api_types::ConnectorBindingKind::McpServer,
            name: "Docs MCP".to_string(),
            summary: "Search docs".to_string(),
            suggested_config: Some(json!({})),
            provider: Some("docs".to_string()),
            suggested_binding_id: Some("docs-mcp".to_string()),
            suggested_account_id: None,
            suggested_allowed_tools: vec!["search".to_string()],
            inheritable_by_workers: true,
            created_at: "2026-12-01T14:00:00.000Z".to_string(),
            origin: None,
        })
        .await
        .expect("persist offer");

    let listed = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.connector_offers_list",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.connector_offers_list");
    assert_eq!(listed.data.as_array().map(Vec::len), Some(1));
    assert_eq!(listed.data[0]["offerId"], "offer_host_1");

    let decided = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.connector_offer_decide",
            OperationId::new(),
            json!({
                "botId": bot_id,
                "offerId": "offer_host_1",
                "decision": "accept",
                "endpointUrl": "https://docs.example/mcp"
            }),
        )
        .await
        .expect("bot_v2.connector_offer_decide");
    assert_eq!(decided.data["decision"], "accept");
    assert_eq!(decided.data["binding"]["bindingId"], "docs-mcp");

    let listed_after = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.connector_offers_list",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.connector_offers_list after accept");
    assert_eq!(listed_after.data.as_array().map(Vec::len), Some(0));

    // Group home list/read/write + usage_summary
    let group = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.create",
            OperationId::new(),
            json!({
                "name": "Wave2 Squad",
                "governanceMode": "lead_coordinated",
                "members": [{ "botId": bot_id, "role": "lead" }]
            }),
        )
        .await
        .expect("group_v2.create");
    let group_id = group.data["group"]["id"]
        .as_str()
        .expect("group id")
        .to_string();

    let written = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.home_write",
            OperationId::new(),
            json!({
                "groupId": group_id,
                "path": "MEMORY.md",
                "content": "# Group Memory\nAlways verify before deploy.\n"
            }),
        )
        .await
        .expect("group_v2.home_write");
    assert_eq!(written.data["relativePath"], "MEMORY.md");

    let read_back = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.home_read",
            OperationId::new(),
            json!({
                "groupId": group_id,
                "path": "MEMORY.md"
            }),
        )
        .await
        .expect("group_v2.home_read");
    assert_eq!(read_back.data["content"], written.data["content"]);

    let entries = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.home_list",
            OperationId::new(),
            json!({ "groupId": group_id }),
        )
        .await
        .expect("group_v2.home_list");
    assert!(
        entries
            .data
            .as_array()
            .is_some_and(|list| list.iter().any(|e| e["relativePath"] == "MEMORY.md"))
    );

    let usage = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.usage_summary",
            OperationId::new(),
            json!({ "groupId": group_id }),
        )
        .await
        .expect("group_v2.usage_summary");
    assert_eq!(usage.data["groupId"], group_id);
    assert_eq!(usage.data["totalTokens"], 0);
    assert_eq!(usage.data["members"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn bot_v2_delete_and_group_v2_delete_cascade_delete_user_created_pulse_rules() {
    let harness = build_bot_host_test_harness().await;
    let principal = Principal::local_desktop();

    // Create two bots: bot_a (to be deleted) and bot_b (control, must keep its rules).
    let bot_a = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "name": "Cascade Bot A",
                "slug": "cascade-bot-a",
                "skipBootstrapGreeting": true
            }),
        )
        .await
        .expect("create bot_a");
    let bot_a_id = bot_a.data["id"].as_str().expect("bot_a id").to_string();

    let bot_b = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "name": "Cascade Bot B",
                "slug": "cascade-bot-b",
                "skipBootstrapGreeting": true
            }),
        )
        .await
        .expect("create bot_b");
    let bot_b_id = bot_b.data["id"].as_str().expect("bot_b id").to_string();

    // Create two groups: group_a (to be deleted) and group_b (control).
    let group_a = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.create",
            OperationId::new(),
            json!({
                "name": "Cascade Group A",
                "governanceMode": "lead_coordinated",
                "members": [{ "botId": bot_b_id, "role": "lead" }]
            }),
        )
        .await
        .expect("create group_a");
    let group_a_id = group_a.data["group"]["id"]
        .as_str()
        .expect("group_a id")
        .to_string();

    let group_b = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.create",
            OperationId::new(),
            json!({
                "name": "Cascade Group B",
                "governanceMode": "lead_coordinated",
                "members": [{ "botId": bot_b_id, "role": "lead" }]
            }),
        )
        .await
        .expect("create group_b");
    let group_b_id = group_b.data["group"]["id"]
        .as_str()
        .expect("group_b id")
        .to_string();

    // Save user-created Pulse rules targeting bot_a, bot_b, group_a, and group_b.
    for (rule_id, target_json) in [
        (
            "user-rule-bot-a",
            json!({
                "kind": "bot",
                "memberId": bot_a_id,
                "promptTemplate": "Run triage for bot A"
            }),
        ),
        (
            "user-rule-bot-b",
            json!({
                "kind": "bot",
                "memberId": bot_b_id,
                "promptTemplate": "Run triage for bot B"
            }),
        ),
        (
            "user-rule-group-a",
            json!({
                "kind": "group",
                "spaceId": group_a_id,
                "dispatchMode": { "type": "broadcast_log_only" },
                "messageTemplate": "Ping group A"
            }),
        ),
        (
            "user-rule-group-b",
            json!({
                "kind": "group",
                "spaceId": group_b_id,
                "dispatchMode": { "type": "broadcast_log_only" },
                "messageTemplate": "Ping group B"
            }),
        ),
    ] {
        harness
            .commands
            .execute_name(
                &principal,
                "pulse_rule_save",
                OperationId::new(),
                json!({
                    "id": rule_id,
                    "enabled": true,
                    "spec": {
                        "name": format!("User Rule {rule_id}"),
                        "evalMode": "auto",
                        "filter": { "eventTypes": ["custom.ping"] },
                        "targets": [target_json]
                    }
                }),
            )
            .await
            .unwrap_or_else(|err| panic!("save {rule_id}: {err:?}"));
    }

    // Delete bot_a -> must cascade-delete BOTH built-in automations and user-rule-bot-a.
    let bot_deleted = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.delete",
            OperationId::new(),
            json!({ "botId": bot_a_id }),
        )
        .await
        .expect("bot_v2.delete");
    assert_eq!(bot_deleted.data, json!(true));

    let rules_after_bot_delete = harness
        .commands
        .execute_name(
            &principal,
            "pulse_rule_list",
            OperationId::new(),
            json!({}),
        )
        .await
        .expect("pulse_rule_list after bot delete");
    let ids_after_bot: Vec<&str> = rules_after_bot_delete
        .data
        .as_array()
        .expect("rule list array")
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(
        !ids_after_bot.contains(&"user-rule-bot-a"),
        "bot_v2.delete must cascade-delete user-created Pulse rules targeting deleted bot; remaining: {ids_after_bot:?}"
    );
    assert!(
        !ids_after_bot.iter().any(|id| id.contains(&bot_a_id)),
        "bot_v2.delete must remove built-in Pulse automations for deleted bot; remaining: {ids_after_bot:?}"
    );
    assert!(ids_after_bot.contains(&"user-rule-bot-b"));
    assert!(ids_after_bot.contains(&"user-rule-group-a"));
    assert!(ids_after_bot.contains(&"user-rule-group-b"));

    // Delete group_a -> must cascade-delete user-rule-group-a while preserving group_b & bot_b.
    let group_deleted = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.delete",
            OperationId::new(),
            json!({ "groupId": group_a_id }),
        )
        .await
        .expect("group_v2.delete");
    assert_eq!(group_deleted.data, json!(true));

    let rules_after_group_delete = harness
        .commands
        .execute_name(
            &principal,
            "pulse_rule_list",
            OperationId::new(),
            json!({}),
        )
        .await
        .expect("pulse_rule_list after group delete");
    let ids_after_group: Vec<&str> = rules_after_group_delete
        .data
        .as_array()
        .expect("rule list array")
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(
        !ids_after_group.contains(&"user-rule-group-a"),
        "group_v2.delete must cascade-delete Pulse rules targeting deleted group; remaining: {ids_after_group:?}"
    );
    assert!(ids_after_group.contains(&"user-rule-group-b"));
    assert!(ids_after_group.contains(&"user-rule-bot-b"));
}

#[tokio::test]
async fn bot_v2_delete_removes_bot_from_all_groups_promotes_lead_and_blocks_reuse() {
    let harness = build_bot_host_test_harness().await;
    let principal = Principal::local_desktop();

    let bot_a = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "name": "Removable Bot A",
                "slug": "removable-bot-a",
                "skipBootstrapGreeting": true
            }),
        )
        .await
        .expect("create bot_a");
    let bot_a_id = bot_a.data["id"].as_str().expect("bot_a id").to_string();

    let bot_b = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "name": "Surviving Bot B",
                "slug": "surviving-bot-b",
                "skipBootstrapGreeting": true
            }),
        )
        .await
        .expect("create bot_b");
    let bot_b_id = bot_b.data["id"].as_str().expect("bot_b id").to_string();

    let group_1 = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.create",
            OperationId::new(),
            json!({
                "name": "Alpha Squad",
                "governanceMode": "lead_coordinated",
                "members": [
                    { "botId": bot_a_id, "role": "lead" },
                    { "botId": bot_b_id, "role": "member" }
                ]
            }),
        )
        .await
        .expect("create group_1");
    let group_1_id = group_1.data["group"]["id"]
        .as_str()
        .expect("group_1 id")
        .to_string();
    let group_1_home = group_1.data["group"]["homePath"]
        .as_str()
        .expect("group_1 homePath")
        .to_string();

    let group_2 = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.create",
            OperationId::new(),
            json!({
                "name": "Solo Squad",
                "governanceMode": "peer_round_robin",
                "members": [
                    { "botId": bot_a_id, "role": "member" }
                ]
            }),
        )
        .await
        .expect("create group_2");
    let group_2_id = group_2.data["group"]["id"]
        .as_str()
        .expect("group_2 id")
        .to_string();
    let group_2_home = group_2.data["group"]["homePath"]
        .as_str()
        .expect("group_2 homePath")
        .to_string();

    let mut event_rx = harness.events.subscribe();

    // Delete bot_a.
    let deleted = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.delete",
            OperationId::new(),
            json!({ "botId": bot_a_id }),
        )
        .await
        .expect("bot_v2.delete");
    assert_eq!(deleted.data, json!(true));

    // 1. bot_v2.list must no longer contain bot_a.
    let bot_list = harness
        .commands
        .execute_name(&principal, "bot_v2.list", OperationId::new(), json!({}))
        .await
        .expect("bot_v2.list");
    let bot_ids: Vec<&str> = bot_list
        .data
        .as_array()
        .expect("bot list array")
        .iter()
        .filter_map(|b| b["id"].as_str())
        .collect();
    assert!(!bot_ids.contains(&bot_a_id.as_str()));
    assert!(bot_ids.contains(&bot_b_id.as_str()));

    // 2. group_1 must have removed bot_a, promoted bot_b to lead, and synced group.json.
    let g1_after = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.get",
            OperationId::new(),
            json!({ "groupId": group_1_id }),
        )
        .await
        .expect("group_v2.get group_1");
    let g1_members = g1_after.data["memberships"]
        .as_array()
        .expect("group_1 memberships");
    assert_eq!(g1_members.len(), 1);
    assert_eq!(g1_members[0]["botId"], bot_b_id);
    assert_eq!(g1_members[0]["role"], "lead");

    let g1_manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(std::path::Path::new(&group_1_home).join("group.json"))
            .expect("read group_1 group.json"),
    )
    .expect("parse group_1 group.json");
    assert_eq!(g1_manifest["members"].as_array().map(Vec::len), Some(1));
    assert_eq!(g1_manifest["members"][0]["botId"], bot_b_id);
    assert_eq!(g1_manifest["members"][0]["role"], "lead");

    // 3. group_2 must have no remaining members and synced group.json.
    let g2_after = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.get",
            OperationId::new(),
            json!({ "groupId": group_2_id }),
        )
        .await
        .expect("group_v2.get group_2");
    assert_eq!(
        g2_after.data["memberships"].as_array().map(Vec::len),
        Some(0)
    );
    let g2_manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(std::path::Path::new(&group_2_home).join("group.json"))
            .expect("read group_2 group.json"),
    )
    .expect("parse group_2 group.json");
    assert_eq!(g2_manifest["members"].as_array().map(Vec::len), Some(0));

    // 4. Attempting to create or update a group with the deleted bot ID must fail.
    let create_err = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.create",
            OperationId::new(),
            json!({
                "name": "Ghost Group",
                "governanceMode": "lead_coordinated",
                "members": [{ "botId": bot_a_id, "role": "lead" }]
            }),
        )
        .await;
    assert!(
        create_err.is_err(),
        "creating a group with a deleted bot must be rejected"
    );

    let update_err = harness
        .commands
        .execute_name(
            &principal,
            "group_v2.update",
            OperationId::new(),
            json!({
                "groupId": group_1_id,
                "members": [
                    { "botId": bot_b_id, "role": "lead" },
                    { "botId": bot_a_id, "role": "member" }
                ]
            }),
        )
        .await;
    assert!(
        update_err.is_err(),
        "updating a group to include a deleted bot must be rejected"
    );

    // 5. Verify GroupSpaceChanged & BotDeleted events were broadcast.
    let mut saw_g1_changed = false;
    let mut saw_g2_changed = false;
    let mut saw_bot_deleted = false;
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !(saw_g1_changed && saw_g2_changed && saw_bot_deleted) {
            match event_rx.recv().await {
                Ok(ev) if ev.channel == crate::host::events::BOT_V2_HOST_EVENT => {
                    let s = ev.payload.to_string();
                    if s.contains("group_space_changed") && s.contains(&group_1_id) {
                        saw_g1_changed = true;
                    }
                    if s.contains("group_space_changed") && s.contains(&group_2_id) {
                        saw_g2_changed = true;
                    }
                    if s.contains("bot_deleted") && s.contains(&bot_a_id) {
                        saw_bot_deleted = true;
                    }
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }
    })
    .await;
    assert!(saw_g1_changed, "expected group_space_changed for group_1");
    assert!(saw_g2_changed, "expected group_space_changed for group_2");
    assert!(saw_bot_deleted, "expected bot_deleted for bot_a");
}

#[tokio::test]
async fn session_hand_to_bot_and_worker_transfer_roundtrip() {
    use db::models::{
        project::{CreateProject, Project},
        session::{CreateSession, Session},
        task::{CreateTask, Task},
        workspace::{CreateWorkspace, Workspace},
    };

    let harness = build_bot_host_test_harness().await;
    let principal = Principal::local_desktop();

    // Create two active bots (Alpha & Beta).
    let bot_a = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "request": {
                    "name": "Alpha",
                    "slug": "alpha",
                    "defaultAgentId": "claude_code",
                    "skipBootstrapGreeting": true
                }
            }),
        )
        .await
        .expect("create bot alpha");
    let bot_a_id = bot_a.data["id"].as_str().expect("bot a id").to_string();

    let bot_b = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "request": {
                    "name": "Beta",
                    "slug": "beta",
                    "defaultAgentId": "codex",
                    "skipBootstrapGreeting": true
                }
            }),
        )
        .await
        .expect("create bot beta");
    let bot_b_id = bot_b.data["id"].as_str().expect("bot b id").to_string();

    // Seed a regular workspace session (project -> task -> workspace -> session).
    let project_id = uuid::Uuid::new_v4();
    Project::create(
        &harness.bots.pool,
        &CreateProject {
            name: "Demo Repo".to_string(),
            repositories: Vec::new(),
            parent_project_id: None,
            root_path: "/tmp/demo-repo".to_string(),
        },
        project_id,
    )
    .await
    .expect("create project");
    let task_id = uuid::Uuid::new_v4();
    Task::create(
        &harness.bots.pool,
        &CreateTask::from_title_description(project_id, "Fix login bug".into(), None),
        task_id,
    )
    .await
    .expect("create task");
    let workspace_id = uuid::Uuid::new_v4();
    Workspace::create(
        &harness.bots.pool,
        &CreateWorkspace {
            branch: "feat/fix-login".to_string(),
            agent_working_dir: Some("/tmp/demo-worktree".to_string()),
            use_worktree: true,
            project_id,
            container_ref: None,
            parent_workspace_id: None,
        },
        workspace_id,
        task_id,
    )
    .await
    .expect("create workspace");
    let conv_id = uuid::Uuid::new_v4();
    Session::create(
        &harness.bots.pool,
        &CreateSession {
            executor: Some("claude_code".to_string()),
            agent_id: Some(
                agents::AgentId::parse("claude_code").expect("parse agent id"),
            ),
            provider_instance_id: None,
            task_id: Some(task_id),
            name: Some("Investigate OAuth timeout".to_string()),
            initial_prompt: Some("Please trace the OAuth callback timeout".to_string()),
            status: None,
        },
        conv_id,
        workspace_id,
    )
    .await
    .expect("create session");

    // 1. Hand workspace session -> Bot Alpha.
    let handed = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.session_hand_to_bot",
            OperationId::new(),
            json!({
                "conversationId": conv_id.to_string(),
                "targetBotId": bot_a_id,
                "note": "Take over and finish the regression test"
            }),
        )
        .await
        .expect("session_hand_to_bot");
    let worker_id = handed.data["worker"]["id"]
        .as_str()
        .expect("worker id")
        .to_string();
    assert_eq!(handed.data["targetBotId"].as_str(), Some(bot_a_id.as_str()));
    assert_eq!(
        handed.data["conversationId"].as_str(),
        Some(conv_id.to_string().as_str())
    );
    assert!(handed.data["transferredFromBotId"].is_null());
    assert_eq!(
        handed.data["worker"]["status"].as_str(),
        Some("waiting_for_input")
    );
    assert_eq!(
        handed.data["worker"]["gitBranch"].as_str(),
        Some("feat/fix-login")
    );

    // 2. Handing the same session to Alpha again is rejected as duplicate.
    let dup_err = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.session_hand_to_bot",
            OperationId::new(),
            json!({
                "conversationId": conv_id.to_string(),
                "targetBotId": bot_a_id
            }),
        )
        .await;
    assert!(
        dup_err.is_err(),
        "duplicate handoff to same bot must fail"
    );

    // 3. Transfer worker from Bot Alpha -> Bot Beta via `bot_v2.worker_transfer`.
    let transferred = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.worker_transfer",
            OperationId::new(),
            json!({
                "workerRunId": worker_id,
                "targetBotId": bot_b_id,
                "note": "Beta please review and merge"
            }),
        )
        .await
        .expect("worker_transfer");
    assert_eq!(
        transferred.data["fromBotId"].as_str(),
        Some(bot_a_id.as_str())
    );
    assert_eq!(
        transferred.data["toBotId"].as_str(),
        Some(bot_b_id.as_str())
    );
    assert_eq!(
        transferred.data["worker"]["botId"].as_str(),
        Some(bot_b_id.as_str())
    );
    assert_eq!(
        transferred.data["worker"]["status"].as_str(),
        Some("waiting_for_input")
    );

    // 4. Same-bot transfer is rejected.
    let same_bot_err = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.worker_transfer",
            OperationId::new(),
            json!({
                "workerRunId": worker_id,
                "targetBotId": bot_b_id
            }),
        )
        .await;
    assert!(same_bot_err.is_err(), "transfer to same bot must fail");

    // 5. Re-handing an already-owned workspace session to Bot Alpha via `session_hand_to_bot`
    // seamlessly transfers it back from Beta to Alpha.
    let rehanded = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.session_hand_to_bot",
            OperationId::new(),
            json!({
                "conversationId": conv_id.to_string(),
                "targetBotId": bot_a_id,
                "note": "Back to Alpha"
            }),
        )
        .await
        .expect("rehand via session_hand_to_bot");
    assert_eq!(
        rehanded.data["transferredFromBotId"].as_str(),
        Some(bot_b_id.as_str())
    );
    assert_eq!(
        rehanded.data["worker"]["botId"].as_str(),
        Some(bot_a_id.as_str())
    );
}
