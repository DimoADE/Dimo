use chrono::Utc;
use db::models::session::SessionStatus;

use super::*;

#[test]
fn conversation_detail_uses_open_path_snake_case_keys() {
    let now = Utc::now();
    let detail = HostConversationDetail {
        summary: DbConversationSummary {
            id: Uuid::nil(),
            workspace_id: Uuid::nil(),
            task_id: None,
            title: Some("Conversation".into()),
            title_locked: false,
            status: SessionStatus::Todo,
            agent_id: None,
            provider_instance_id: None,
            model: None,
            external_session_id: None,
            message_count: 0,
            pinned_at: None,
            parent_session_id: None,
            parent_tool_use_id: None,
            delegation_call_id: None,
            created_at: now,
            updated_at: now,
        },
        turns: Vec::new(),
        turns_offset: 0,
        turns_total: 0,
        prefix_hash: None,
        user_turns_before_offset: 0,
        timeline: ConversationTimeline {
            conversation_id: Uuid::nil(),
            projection_version: CONVERSATION_PROJECTION_VERSION,
            last_sequence: 0,
            live_sequence: None,
            rows: Vec::new(),
            truncated_from_start: false,
            older_cursor: None,
        },
        active_binding: Some(HostConversationActiveBinding {
            id: Uuid::nil(),
            agent_type: "grok".into(),
            working_dir: "/tmp".into(),
            acp_session_id: None,
            status: "active".into(),
            capabilities: AcpCapabilitySnapshot::default(),
            delegation_mcp_delivered: false,
        }),
        current_turn: None,
        projection_version: CONVERSATION_PROJECTION_VERSION,
        session_stats: None,
        in_flight_user_turn_id: None,
        session_modes: Some(ConversationSessionModes {
            current: Some("plan".into()),
            modes: Vec::new(),
        }),
        session_config_options: Vec::new(),
        available_commands: None,
        session_goal: None,
        async_tasks: Vec::new(),
        prompt_suggestion: None,
        persona: None,
    };

    let value = serde_json::to_value(&detail).expect("conversation detail");
    assert!(value.get("session_modes").is_some());
    assert!(value.get("session_config_options").is_some());
    assert!(value.get("active_binding").is_some());
    assert!(value.get("sessionModes").is_none());
    assert!(value.get("sessionConfigOptions").is_none());
    assert!(value.get("activeBinding").is_none());
    assert_eq!(value["active_binding"]["agent_type"], "grok");
    assert!(value["active_binding"].get("agentType").is_none());
}

#[test]
fn conversation_id_args_accept_open_path_session_id() {
    let from_session: ConversationIdArgs = crate::domains::parse(serde_json::json!({
        "sessionId": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    }))
    .expect("sessionId");
    assert_eq!(
        from_session.conversation_id,
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    );
    let from_request: EventsSinceArgs = crate::domains::parse(serde_json::json!({
        "request": {
            "sessionId": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "afterSequence": 0,
            "limit": 500
        }
    }))
    .expect("events since sessionId");
    assert_eq!(
        from_request.conversation_id,
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    );
    assert_eq!(from_request.after_sequence, 0);
}

#[test]
fn conversation_extra_args_accept_frontend_wrappers() {
    let close: CloseArgsProbe = crate::domains::parse(serde_json::json!({
        "request": { "conversationId": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa", "reason": "done" }
    }))
    .expect("close");
    assert_eq!(
        close.conversation_id,
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    );
    let export: ExportArgsProbe = crate::domains::parse(serde_json::json!({
        "conversationId": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "destinationPath": "/tmp/out.json"
    }))
    .expect("export");
    assert_eq!(export.destination_path.as_deref(), Some("/tmp/out.json"));
    let imported: conversations::ConversationForkResult =
        conversations::ConversationForkResult::history_only(
            conversations::ConversationImportResult {
                conversation_id: Uuid::nil(),
                imported_event_count: 2,
                projection_version: 1,
            },
            Uuid::nil(),
            "copied history",
        );
    let value = serde_json::to_value(&imported).expect("fork");
    assert_eq!(value["continuity"], "history_only");
    assert!(value.get("conversationId").is_some() || value.get("conversation_id").is_some());

    let fork_args: ConversationForkArgs = crate::domains::parse(serde_json::json!({
        "conversationId": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "atTurnId": "turn-1",
        "targetAgentId": "codex"
    }))
    .expect("fork args");
    assert_eq!(fork_args.target_agent_id.as_deref(), Some("codex"));
    assert_eq!(fork_args.at_turn_id.as_deref(), Some("turn-1"));
}

#[test]
fn truncate_args_default_and_accept_restore_files_aliases() {
    let default_args: TruncateArgs = crate::domains::parse(serde_json::json!({
        "request": {
            "conversationId": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "ordinal": 3
        }
    }))
    .expect("default truncate args");
    assert_eq!(
        default_args.conversation_id,
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    );
    assert_eq!(default_args.ordinal, 3);
    assert!(!default_args.restore_files);

    let camel_args: TruncateArgs = crate::domains::parse(serde_json::json!({
        "request": {
            "conversationId": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "ordinal": 4,
            "restoreFiles": true
        }
    }))
    .expect("camelCase restoreFiles");
    assert_eq!(camel_args.ordinal, 4);
    assert!(camel_args.restore_files);

    let snake_args: TruncateArgs = crate::domains::parse(serde_json::json!({
        "conversation_id": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "ordinal": 5,
        "restore_files": true
    }))
    .expect("snake_case restore_files");
    assert_eq!(snake_args.ordinal, 5);
    assert!(snake_args.restore_files);
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloseArgsProbe {
    conversation_id: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportArgsProbe {
    destination_path: Option<String>,
}
