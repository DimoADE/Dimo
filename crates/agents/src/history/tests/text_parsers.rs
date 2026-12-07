use std::{collections::HashMap, path::PathBuf};

use api_types::AgentKind;
use chrono::{DateTime, Utc};

use super::{
    super::{
        AgentHistoryError, AgentHistorySource, ImportedAgentMessageRole, import_history_source,
        is_codex_hidden_user_text, jsonl, parse_history_file, providers::parse_omp_session,
    },
    fixture_path,
};

#[test]
fn imports_omp_title_and_messages() {
    let raw = concat!(
        r#"{"type":"title","v":1,"title":"Investigate importer","updatedAt":"2026-10-07T08:16:57.574Z"}"#,
        "\n",
        r#"{"type":"session","version":3,"id":"01a1156f-e6e6-7712-811a-a66cb908610b","timestamp":"2026-10-07T08:16:57.574Z","cwd":"/repo"}"#,
        "\n",
        r#"{"type":"message","id":"u1","timestamp":"2026-10-07T08:17:00.000Z","message":{"role":"user","content":[{"type":"text","text":"Look at adapters"}]}}"#,
        "\n",
        r#"{"type":"message","id":"a1","timestamp":"2026-10-07T08:17:02.000Z","message":{"role":"assistant","content":[{"type":"text","text":"OMP is native ACP."}]}}"#,
        "\n",
    );
    let sessions = parse_omp_session(std::path::Path::new("session.jsonl"), raw).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].source_agent, AgentKind::Omp);
    assert_eq!(
        sessions[0].external_session_id,
        "01a1156f-e6e6-7712-811a-a66cb908610b"
    );
    assert_eq!(sessions[0].title.as_deref(), Some("Investigate importer"));
    assert_eq!(
        sessions[0].workspace_path.as_deref(),
        Some(std::path::Path::new("/repo"))
    );
    assert_eq!(sessions[0].messages.len(), 2);
}

#[test]
fn qoder_custom_title_outranks_ai_title() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"read NOTES.md"},"sessionId":"s1"}"#,
            "\n",
            r#"{"type":"ai-title","sessionId":"s1","aiTitle":"Reading project notes"}"#,
            "\n",
            r#"{"type":"custom-title","sessionId":"s1","customTitle":"notes probe"}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = parse_history_file(AgentKind::Qoder, &path).unwrap();
    assert_eq!(sessions[0].title.as_deref(), Some("notes probe"));
}

#[test]
fn imports_claude_jsonl_fixture() {
    let source = AgentHistorySource {
        agent_type: AgentKind::ClaudeCode,
        path: fixture_path("claude-projects"),
    };

    let sessions = import_history_source(&source).unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "claude-session-1");
    assert_eq!(sessions[0].workspace_path, Some(PathBuf::from("C:/repo")));
    assert_eq!(sessions[0].messages.len(), 2);
    assert_eq!(sessions[0].messages[0].role, ImportedAgentMessageRole::User);
    assert_eq!(
        sessions[0].messages[1].role,
        ImportedAgentMessageRole::Assistant
    );
}

#[test]
fn imports_claude_reasoning_and_tool_blocks_as_independent_events() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("claude-blocks.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"user","sessionId":"claude-blocks","cwd":"/workspace/claude","message":{"role":"user","content":"Inspect it"}}"#,
            "\n",
            r#"{"type":"assistant","sessionId":"claude-blocks","message":{"role":"assistant","content":[{"type":"thinking","thinking":"Read first"},{"type":"tool_use","id":"tool-1","name":"Read","input":{"path":"Cargo.toml"}},{"type":"text","text":"Done"}]}}"#,
            "\n",
            r#"{"type":"user","sessionId":"claude-blocks","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tool-1","content":"workspace"}]}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::ClaudeCode,
        path,
    })
    .unwrap();

    assert_eq!(sessions[0].messages.len(), 5);
    assert_eq!(
        sessions[0].messages[1].metadata.kind.as_deref(),
        Some("reasoning")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.tool_call_id.as_deref(),
        Some("tool-1")
    );
    assert_eq!(
        sessions[0].messages[4].metadata.kind.as_deref(),
        Some("tool_result")
    );
}

#[test]
fn imports_codex_json_fixture() {
    let source = AgentHistorySource {
        agent_type: AgentKind::Codex,
        path: fixture_path("codex-sessions"),
    };

    let sessions = import_history_source(&source).unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "codex-session-1");
    assert_eq!(sessions[0].messages[0].content, "Inspect the repo");
    assert_eq!(
        sessions[0].messages[0].created_at,
        Some(
            DateTime::parse_from_rfc3339("2026-06-11T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc)
        )
    );
}

#[test]
fn parse_codex_rollout_keeps_envelope_and_unix_timestamps() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"timestamp":"2026-04-02T08:00:00Z","type":"session_meta","payload":{"id":"codex-rollout","cwd":"/tmp/codex"}}"#,
            "\n",
            r#"{"timestamp":1712044800,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello"}]}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hi"}],"timestamp":"2026-04-02T08:01:00Z"}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Codex,
        path,
    })
    .unwrap();
    let times = sessions[0].activity_times().expect("activity times");
    assert_eq!(times.0, DateTime::from_timestamp(1_712_044_800, 0).unwrap());
    assert_eq!(
        times.1,
        DateTime::parse_from_rfc3339("2026-04-02T08:01:00Z")
            .unwrap()
            .with_timezone(&Utc)
    );
}

#[test]
fn load_configured_history_session_reads_only_the_requested_rollout() {
    let temp = tempfile::tempdir().unwrap();
    let sessions_dir = temp.path().join("sessions");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    std::fs::write(
        sessions_dir.join("keep.jsonl"),
        concat!(
            r#"{"type":"session_meta","payload":{"id":"keep-me","cwd":"/keep"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"keep"}]}}"#,
            "\n"
        ),
    )
    .unwrap();
    std::fs::write(sessions_dir.join("zz-skip.jsonl"), "not-json").unwrap();
    let env = HashMap::from([(
        "CODEX_HOME".to_string(),
        temp.path().to_string_lossy().into_owned(),
    )]);

    let session =
        crate::load_configured_history_session(AgentKind::Codex, &env, "keep-me").unwrap();
    assert_eq!(session.external_session_id, "keep-me");
    assert_eq!(session.messages[0].content, "keep");
    assert!(crate::load_configured_history_session(AgentKind::Codex, &env, "missing").is_err());
}

#[test]
fn skips_oversized_codex_jsonl_lines_without_dropping_the_session() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout-huge.jsonl");
    let huge = "x".repeat(jsonl::MAX_HISTORY_LINE_BYTES + 8);
    std::fs::write(
        &path,
        format!(
            "{}\n{huge}\n{}\n",
            r#"{"timestamp":"2026-08-01T00:00:00Z","type":"session_meta","payload":{"id":"codex-huge-1","cwd":"/workspace/codex"}}"#,
            r#"{"timestamp":"2026-08-01T00:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Keep me"}]}}"#,
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Codex,
        path,
    })
    .unwrap();

    assert_eq!(sessions[0].external_session_id, "codex-huge-1");
    assert_eq!(sessions[0].messages.len(), 1);
    assert_eq!(sessions[0].messages[0].content, "Keep me");
}

#[test]
fn imports_codex_rollout_event_envelopes() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout-2026.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"timestamp":"2026-08-01T00:00:00Z","type":"session_meta","payload":{"id":"codex-rollout-1","cwd":"/workspace/codex"}}"#,
            "\n",
            r#"{"timestamp":"2026-08-01T00:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Inspect the rollout"}]}}"#,
            "\n",
            r#"{"timestamp":"2026-08-01T00:00:02Z","type":"event_msg","payload":{"type":"agent_message","message":"Inspection complete"}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Codex,
        path,
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "codex-rollout-1");
    assert_eq!(
        sessions[0].workspace_path,
        Some(PathBuf::from("/workspace/codex"))
    );
    assert_eq!(sessions[0].messages.len(), 2);
    assert_eq!(
        sessions[0].messages[1].role,
        ImportedAgentMessageRole::Assistant
    );
}

#[test]
fn codex_title_skips_injected_recommended_plugins_context() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout-with-context.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"session_meta","payload":{"id":"codex-context-1"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<recommended_plugins>\n- GitHub\n</recommended_plugins>\n# AGENTS.md instructions"}]}}"#,
            "\n",
            r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# Files mentioned by the user:\n\n- picker.png\n\n## My request:\nFix the previous-session picker"}]}}"##,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"agent_message","message":"Done"}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Codex,
        path,
    })
    .unwrap();

    assert_eq!(
        sessions[0].title.as_deref(),
        Some("Fix the previous-session picker")
    );
    assert_eq!(sessions[0].messages.len(), 2);
}

#[test]
fn codex_drops_host_history_user_blocks_including_windows_newlines() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout-leaked-history.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"session_meta","payload":{"id":"codex-leak-1","cwd":"/repo"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Previous conversation:\r\nUser:拉取当前项目仓库的最新代码到本地\r\nAssistant: Warning: Model metadata for gpt-6-astra not found"},{"type":"input_text","text":"再拉一次"}]}}"#,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"agent_message","message":"Done"}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Codex,
        path,
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].messages.len(), 2);
    assert_eq!(sessions[0].messages[0].role, ImportedAgentMessageRole::User);
    assert_eq!(sessions[0].messages[0].content, "再拉一次");
    assert!(
        !sessions[0].messages[0]
            .content
            .contains("Previous conversation")
    );
    assert!(!sessions[0].messages[0].content.contains("Assistant:"));
    assert!(is_codex_hidden_user_text(
        "Previous conversation:\r\nUser:拉取当前项目仓库的最新代码到本地"
    ));
    assert!(!is_codex_hidden_user_text("再拉一次"));
}

#[test]
fn codex_title_skips_injected_previous_conversation_context() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("rollout-with-host-history.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"session_meta","payload":{"id":"codex-history-1"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Previous conversation:\nUser: earlier question\nAssistant: earlier answer\n"}]}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Fix the login form"}]}}"#,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"agent_message","message":"Done"}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Codex,
        path,
    })
    .unwrap();

    assert_eq!(sessions[0].title.as_deref(), Some("Fix the login form"));
    assert_eq!(sessions[0].messages.len(), 2);
    assert_eq!(sessions[0].messages[0].content, "Fix the login form");
}

#[test]
fn codex_ignores_duplicate_event_msg_and_prefers_session_index_title() {
    let temp = tempfile::tempdir().unwrap();
    let sessions_dir = temp
        .path()
        .join("sessions")
        .join("2026")
        .join("04")
        .join("02");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    std::fs::write(
        temp.path().join("session_index.jsonl"),
        r#"{"id":"codex-titled","thread_name":"Indexed Codex title"}"#,
    )
    .unwrap();
    std::fs::write(
        sessions_dir.join("rollout-codex-titled.jsonl"),
        concat!(
            r#"{"timestamp":"2026-04-02T08:00:00Z","type":"session_meta","payload":{"id":"codex-titled","cwd":"/repo"}}"#,
            "\n",
            r#"{"timestamp":"2026-04-02T08:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Hello"}]}}"#,
            "\n",
            r#"{"timestamp":"2026-04-02T08:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"Hello"}}"#,
            "\n",
            r#"{"timestamp":"2026-04-02T08:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Hi"}]}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Codex,
        path: temp.path().join("sessions"),
    })
    .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title.as_deref(), Some("Indexed Codex title"));
    assert_eq!(sessions[0].messages.len(), 2);
    assert_eq!(sessions[0].messages[0].content, "Hello");
    assert_eq!(sessions[0].messages[1].content, "Hi");
}

#[test]
fn claude_sidechain_records_are_not_imported_as_user_turns() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("claude-sidechain.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"user","sessionId":"claude-main","cwd":"/repo","message":{"role":"user","content":"Main prompt"}}"#,
            "\n",
            r#"{"type":"user","isSidechain":true,"sessionId":"claude-main","message":{"role":"user","content":"Sidechain prompt"}}"#,
            "\n",
            r#"{"type":"assistant","sessionId":"claude-main","message":{"role":"assistant","content":"Main reply"}}"#,
            "\n"
        ),
    )
    .unwrap();
    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::ClaudeCode,
        path,
    })
    .unwrap();
    assert_eq!(sessions[0].messages.len(), 2);
    assert_eq!(sessions[0].messages[0].content, "Main prompt");
    assert_eq!(sessions[0].messages[1].content, "Main reply");
}

#[test]
fn imports_openclaw_transcripts() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("openclaw-session.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"message","timestamp":"2026-08-01T00:00:00Z","message":{"role":"user","content":[{"type":"text","text":"Open the claw"}]}}"#,
            "\n",
            r#"{"type":"message","timestamp":"2026-08-01T00:00:01Z","message":{"role":"assistant","content":[{"type":"text","text":"Done"}]}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Openclaw,
        path,
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "openclaw-session");
    assert_eq!(sessions[0].messages.len(), 2);
}

#[test]
fn imports_openclaw_thinking_tool_calls_and_results() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("openclaw-tools.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"session","id":"openclaw-tools","cwd":"/workspace/claw"}"#,
            "\n",
            r#"{"type":"message","message":{"role":"assistant","content":[{"type":"thinking","thinking":"Need a file"},{"type":"toolCall","id":"call-1","name":"read","arguments":{"file_path":"a.txt"}}]}}"#,
            "\n",
            r#"{"type":"message","message":{"role":"toolResult","toolCallId":"call-1","toolName":"read","content":[{"type":"text","text":"contents"}],"isError":false}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Openclaw,
        path,
    })
    .unwrap();

    assert_eq!(sessions[0].external_session_id, "openclaw-tools");
    assert_eq!(sessions[0].messages.len(), 3);
    assert_eq!(
        sessions[0].messages[0].metadata.kind.as_deref(),
        Some("reasoning")
    );
    assert_eq!(
        sessions[0].messages[1].metadata.tool_name.as_deref(),
        Some("read")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.tool_status.as_deref(),
        Some("completed")
    );
}

#[test]
fn openclaw_strips_sender_metadata_and_reads_working_directory() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("openclaw-meta.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"Sender (untrusted metadata):\n```\nfrom: alice\n```\n[Working directory: /Users/mac/Projects/Dimo]\n[12:01]\nShip it"}]}}"#,
            "\n",
            r#"{"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"Shipped"}]}}"#,
            "\n"
        ),
    )
    .unwrap();
    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Openclaw,
        path,
    })
    .unwrap();
    assert_eq!(sessions[0].messages[0].content, "Ship it");
    assert_eq!(
        sessions[0].workspace_path,
        Some(PathBuf::from("/Users/mac/Projects/Dimo"))
    );
}

#[test]
fn imports_cline_task_history_with_the_task_directory_as_session_id() {
    let temp = tempfile::tempdir().unwrap();
    let task = temp.path().join("tasks/task-42");
    std::fs::create_dir_all(&task).unwrap();
    std::fs::write(
        task.join("api_conversation_history.json"),
        r#"[{"role":"user","content":"Fix the task"},{"role":"assistant","content":"Task fixed"}]"#,
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Cline,
        path: temp.path().join("tasks"),
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "task-42");
    assert_eq!(sessions[0].messages.len(), 2);
}

#[test]
fn imports_codebuddy_project_history() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("codebuddy.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"sessionId":"codebuddy-1","message":{"role":"user","content":"Buddy up"}}"#,
            "\n",
            r#"{"sessionId":"codebuddy-1","message":{"role":"assistant","content":"Ready"}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Codebuddy,
        path,
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "codebuddy-1");
    assert_eq!(sessions[0].messages.len(), 2);
}

#[test]
fn imports_codebuddy_reasoning_and_function_events() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("codebuddy-tools.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"message","role":"user","sessionId":"buddy-tools","cwd":"/workspace/buddy","content":[{"type":"input_text","text":"Run build"}]}"#,
            "\n",
            r#"{"type":"reasoning","sessionId":"buddy-tools","rawContent":[{"type":"reasoning_text","text":"Check package scripts"}]}"#,
            "\n",
            r#"{"type":"function_call","sessionId":"buddy-tools","name":"Bash","callId":"call-1","arguments":"{\"command\":\"pnpm build\"}"}"#,
            "\n",
            r#"{"type":"function_call_result","sessionId":"buddy-tools","name":"Bash","callId":"call-1","status":"completed","output":{"type":"text","text":"Error: failed"},"providerData":{"toolResult":{"content":"Error: failed","error":"failed"}}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Codebuddy,
        path,
    })
    .unwrap();

    assert_eq!(sessions[0].messages.len(), 4);
    assert_eq!(
        sessions[0].messages[1].metadata.kind.as_deref(),
        Some("reasoning")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.raw_input,
        Some(serde_json::json!({"command": "pnpm build"}))
    );
    assert_eq!(
        sessions[0].messages[3].metadata.tool_status.as_deref(),
        Some("failed")
    );
    assert!(sessions[0].messages[3].metadata.raw_output.is_some());
}

#[test]
fn imports_pi_session_headers_and_messages() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("pi-session.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"session","id":"pi-1","cwd":"/workspace/pi","timestamp":"2026-08-01T00:00:00Z"}"#,
            "\n",
            r#"{"type":"message","timestamp":"2026-08-01T00:00:01Z","message":{"role":"user","content":[{"type":"text","text":"Run Pi"}]}}"#,
            "\n",
            r#"{"type":"message","timestamp":"2026-08-01T00:00:02Z","message":{"role":"assistant","content":[{"type":"text","text":"Pi complete"}]}}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Pi,
        path,
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "pi-1");
    assert_eq!(
        sessions[0].workspace_path,
        Some(PathBuf::from("/workspace/pi"))
    );
    assert_eq!(sessions[0].messages.len(), 2);
}

#[test]
fn pi_bash_execution_becomes_a_tool_pair() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("pi-bash.jsonl");
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"session","id":"pi-bash","cwd":"/repo"}"#,
            "\n",
            r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"Run it"}]}}"#,
            "\n",
            r#"{"type":"bash_execution","id":"1","command":"ls","output":"src","exitCode":0}"#,
            "\n"
        ),
    )
    .unwrap();
    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Pi,
        path,
    })
    .unwrap();
    assert_eq!(sessions[0].messages.len(), 3);
    assert_eq!(
        sessions[0].messages[1].metadata.kind.as_deref(),
        Some("tool_call")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.kind.as_deref(),
        Some("tool_result")
    );
    assert_eq!(sessions[0].messages[2].content, "src");
}

#[test]
fn rejects_corrupt_jsonl_fixture() {
    let source = AgentHistorySource {
        agent_type: AgentKind::ClaudeCode,
        path: fixture_path("corrupt-jsonl"),
    };

    let error = import_history_source(&source).unwrap_err();

    assert!(matches!(error, AgentHistoryError::Parse { .. }));
}

#[test]
fn caps_huge_claude_tool_result_payloads() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("claude-huge.jsonl");
    let huge = "x".repeat(crate::conversation::MAX_TIMELINE_PREVIEW_BYTES + 4096);
    let line = format!(
        r#"{{"type":"user","sessionId":"claude-huge","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"tool-1","content":"{huge}"}}]}}}}"#
    );
    std::fs::write(&path, format!("{line}\n")).unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::ClaudeCode,
        path,
    })
    .unwrap();

    let output = match sessions[0].messages[0].metadata.raw_output.as_ref() {
        Some(serde_json::Value::String(text)) => text.clone(),
        other => other.map(ToString::to_string).unwrap_or_default(),
    };
    assert!(output.len() <= crate::conversation::MAX_TIMELINE_PREVIEW_BYTES + 4);
    assert!(output.starts_with("…\n"));
    assert!(
        sessions[0].messages[0].content.len()
            <= crate::conversation::MAX_TIMELINE_PREVIEW_BYTES + 4
    );
}
