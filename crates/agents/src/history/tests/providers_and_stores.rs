use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use api_types::AgentKind;
use rusqlite::Connection;

use super::super::{
    AgentHistorySource, ImportedAgentMessageRole, cursor, import_history_source,
    scan_configured_history,
};

#[test]
fn imports_kimi_event_stream_and_workspace_index() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join(".kimi-code");
    let sessions_root = home.join("sessions");
    let wire = sessions_root
        .join("bucket")
        .join("kimi-session")
        .join("agents")
        .join("main")
        .join("wire.jsonl");
    std::fs::create_dir_all(wire.parent().unwrap()).unwrap();
    std::fs::write(
        &wire,
        concat!(
            r#"{"type":"turn.prompt","input":[{"type":"text","text":"Build the app"}],"time":1782276649227}"#,
            "\n",
            r#"{"type":"context.append_loop_event","event":{"type":"content.part","part":{"type":"think","think":"Checking first"}},"time":1782276650000}"#,
            "\n",
            r#"{"type":"context.append_loop_event","event":{"type":"tool.call","toolCallId":"Bash_0","name":"Bash","args":{"command":"pnpm build"}},"time":1782276651425}"#,
            "\n",
            r#"{"type":"context.append_loop_event","event":{"type":"tool.result","toolCallId":"Bash_0","result":{"output":"success"}},"time":1782276660973}"#,
            "\n",
            r#"{"type":"context.append_loop_event","event":{"type":"content.part","part":{"type":"text","text":"Build passed."}},"time":1782276664343}"#,
            "\n"
        ),
    )
    .unwrap();
    std::fs::write(
        home.join("session_index.jsonl"),
        r#"{"sessionId":"kimi-session","workDir":"/workspace/kimi"}"#,
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::KimiCode,
        path: sessions_root,
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "kimi-session");
    assert_eq!(
        sessions[0].workspace_path,
        Some(PathBuf::from("/workspace/kimi"))
    );
    assert_eq!(sessions[0].messages.len(), 5);
    assert_eq!(sessions[0].messages[0].role, ImportedAgentMessageRole::User);
    assert_eq!(
        sessions[0].messages[4].role,
        ImportedAgentMessageRole::Assistant
    );
    assert!(sessions[0].messages[2].content.contains("pnpm build"));
    assert_eq!(
        sessions[0].messages[1].metadata.kind.as_deref(),
        Some("reasoning")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.tool_call_id.as_deref(),
        Some("Bash_0")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.tool_name.as_deref(),
        Some("Bash")
    );
    assert_eq!(
        sessions[0].messages[3].metadata.raw_output,
        Some(serde_json::Value::String("success".to_string()))
    );
}

#[test]
fn imports_grok_acp_update_stream() {
    let temp = tempfile::tempdir().unwrap();
    let session_dir = temp.path().join("sessions").join("grok-session");
    std::fs::create_dir_all(&session_dir).unwrap();
    std::fs::write(
        session_dir.join("updates.jsonl"),
        concat!(
            r#"{"method":"session/update","params":{"sessionId":"grok-session","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Run tests"}}},"timestamp":1783584019}"#,
            "\n",
            r#"{"method":"session/update","params":{"sessionId":"grok-session","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hidden reminder"},"_meta":{"hideFromScrollback":true}}},"timestamp":1783584020}"#,
            "\n",
            r#"{"method":"session/update","params":{"sessionId":"grok-session","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"I should inspect first"}}},"timestamp":1783584021}"#,
            "\n",
            r#"{"method":"session/update","params":{"sessionId":"grok-session","update":{"sessionUpdate":"tool_call","toolCallId":"call-1","title":"run_terminal_command","rawInput":{"command":"pnpm test"}}},"timestamp":1783584022}"#,
            "\n",
            r#"{"method":"session/update","params":{"sessionId":"grok-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Tests passed."}}},"timestamp":1783584024}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Grok,
        path: temp.path().join("sessions"),
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "grok-session");
    assert_eq!(sessions[0].messages.len(), 4);
    assert_eq!(sessions[0].messages[0].content, "Run tests");
    assert_eq!(sessions[0].messages[2].role, ImportedAgentMessageRole::Tool);
    assert_eq!(sessions[0].messages[3].content, "Tests passed.");
    assert_eq!(
        sessions[0].messages[1].metadata.kind.as_deref(),
        Some("reasoning")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.tool_call_id.as_deref(),
        Some("call-1")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.tool_name.as_deref(),
        Some("run_terminal_command")
    );
}

#[test]
fn grok_summary_json_supplies_cwd_and_skips_subagents() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp
        .path()
        .join("sessions")
        .join("encoded-cwd")
        .join("parent-session");
    let child = temp
        .path()
        .join("sessions")
        .join("encoded-cwd")
        .join("child-session");
    std::fs::create_dir_all(&parent).unwrap();
    std::fs::create_dir_all(&child).unwrap();
    std::fs::write(
        parent.join("updates.jsonl"),
        r#"{"method":"session/update","params":{"sessionId":"parent-session","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Parent prompt"}}},"timestamp":1783584019}"#,
    )
    .unwrap();
    std::fs::write(
        parent.join("summary.json"),
        r#"{"session_kind":"primary","generated_title":"Parent work","info":{"cwd":"/Users/mac/Projects/Dimo"}}"#,
    )
    .unwrap();
    std::fs::write(
        child.join("updates.jsonl"),
        r#"{"method":"session/update","params":{"sessionId":"child-session","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Child prompt"}}},"timestamp":1783584019}"#,
    )
    .unwrap();
    std::fs::write(
        child.join("summary.json"),
        r#"{"session_kind":"subagent","generated_title":"Child"}"#,
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Grok,
        path: temp.path().join("sessions"),
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "parent-session");
    assert_eq!(sessions[0].title.as_deref(), Some("Parent work"));
    assert_eq!(
        sessions[0].workspace_path,
        Some(PathBuf::from("/Users/mac/Projects/Dimo"))
    );
}

#[test]
fn grok_injects_ask_user_answers_from_chat_history() {
    let temp = tempfile::tempdir().unwrap();
    let session_dir = temp.path().join("sessions").join("encoded").join("ask-1");
    std::fs::create_dir_all(&session_dir).unwrap();
    std::fs::write(
        session_dir.join("updates.jsonl"),
        concat!(
            r#"{"method":"session/update","params":{"sessionId":"grok-ask","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Pick one"}}},"timestamp":1784334520}"#,
            "\n",
            r#"{"method":"session/update","params":{"sessionId":"grok-ask","update":{"sessionUpdate":"tool_call","toolCallId":"call-ask-0","title":"ask_user_question","rawInput":{"questions":[{"question":"How?"}]},"_meta":{"x.ai/tool":{"name":"ask_user_question","kind":"ask_user"}}}},"timestamp":1784334521}"#,
            "\n"
        ),
    )
    .unwrap();
    std::fs::write(
        session_dir.join("chat_history.jsonl"),
        concat!(
            r#"{"type":"assistant","content":"demo","tool_calls":[{"id":"call-ask-0","name":"ask_user_question","arguments":"{}"}]}"#,
            "\n",
            r#"{"type":"tool_result","tool_call_id":"call-ask-0","content":"User has answered your questions: \"How?\"=\"Live demo\". You can now continue."}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Grok,
        path: temp.path().join("sessions"),
    })
    .unwrap();
    assert_eq!(sessions.len(), 1);
    let result = sessions[0]
        .messages
        .iter()
        .find(|message| message.metadata.kind.as_deref() == Some("tool_result"))
        .expect("ask result");
    assert_eq!(result.metadata.tool_call_id.as_deref(), Some("call-ask-0"));
    assert!(result.content.contains("Live demo"));
    assert_eq!(
        result
            .metadata
            .raw_output
            .as_ref()
            .and_then(|value| value["declined"].as_bool()),
        Some(false)
    );
}

#[test]
fn deepseek_reads_zstd_session_logs() {
    let temp = tempfile::tempdir().unwrap();
    let session_dir = temp.path().join("sessions").join("demo").join("ds-1");
    std::fs::create_dir_all(&session_dir).unwrap();
    let raw = concat!(
        r#"{"role":"user","content":"Read the file"}"#,
        "\n",
        r#"{"role":"assistant","content":"Done"}"#,
        "\n"
    );
    let compressed = zstd::encode_all(raw.as_bytes(), 0).unwrap();
    std::fs::write(session_dir.join("session.jsonl.zstd"), compressed).unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::DeepseekHarness,
        path: temp.path().join("sessions"),
    })
    .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "ds-1");
    assert_eq!(sessions[0].messages.len(), 2);
    assert_eq!(sessions[0].messages[0].content, "Read the file");
}

#[test]
fn deepseek_image_blocks_become_placeholders() {
    let temp = tempfile::tempdir().unwrap();
    let session_dir = temp.path().join("sessions").join("demo").join("ds-img");
    std::fs::create_dir_all(&session_dir).unwrap();
    std::fs::write(
        session_dir.join("session.jsonl"),
        concat!(
            r#"{"role":"user","content":[{"type":"text","text":"What is this?"},{"type":"image","attachment":{"name":"shot.png","mediaType":"image/png"}}]}"#,
            "\n",
            r#"{"role":"assistant","content":[{"type":"text","text":"A screenshot."}]}"#,
            "\n"
        ),
    )
    .unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::DeepseekHarness,
        path: temp.path().join("sessions"),
    })
    .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "ds-img");
    assert!(sessions[0].messages[0].content.contains("What is this?"));
    assert!(
        sessions[0].messages[0]
            .content
            .contains("[image: shot.png]")
    );
}

#[test]
fn deepseek_event_log_imports_fork_ids_and_compaction() {
    let temp = tempfile::tempdir().unwrap();
    let session_dir = temp.path().join("sessions").join("demo").join("ds-evt");
    std::fs::create_dir_all(&session_dir).unwrap();
    let log = concat!(
        r#"{"type":"session","cwd":"/repo","delegationDepth":0}"#,
        "\n",
        r#"{"type":"turn/start","seq":1,"time":1000,"data":{"turn":1}}"#,
        "\n",
        r#"{"type":"user/message","seq":2,"time":1010,"data":{"content":[{"type":"text","text":"Hi"}],"source":{"kind":"user"},"role":"user","id":"u-1"}}"#,
        "\n",
        r#"{"type":"assistant/message","seq":3,"time":1100,"data":{"message":{"role":"assistant","content":[{"type":"text","text":"Hello"}],"id":"a-1"}}}"#,
        "\n",
        r#"{"type":"compaction/end","seq":4,"time":2400,"data":{"compactionId":"c-1"}}"#,
        "\n",
        r#"{"type":"session/title","seq":5,"time":1020,"data":{"title":"Hi"}}"#,
        "\n"
    );
    std::fs::write(session_dir.join("session.jsonl"), log).unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::DeepseekHarness,
        path: temp.path().join("sessions"),
    })
    .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title.as_deref(), Some("Hi"));
    assert_eq!(sessions[0].workspace_path, Some(PathBuf::from("/repo")));
    assert_eq!(
        sessions[0].messages[1].metadata.agent_message_id.as_deref(),
        Some("a-1")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.tool_name.as_deref(),
        Some("context_compaction")
    );
}

#[test]
fn deepseek_prefers_zstd_over_plaintext_when_both_exist() {
    let temp = tempfile::tempdir().unwrap();
    let session_dir = temp.path().join("sessions").join("demo").join("ds-both");
    std::fs::create_dir_all(&session_dir).unwrap();
    std::fs::write(
        session_dir.join("session.jsonl"),
        r#"{"role":"user","content":"stale"}"#,
    )
    .unwrap();
    let compressed = zstd::encode_all(
        concat!(
            r#"{"role":"user","content":"fresh"}"#,
            "\n",
            r#"{"role":"assistant","content":"ok"}"#,
            "\n"
        )
        .as_bytes(),
        0,
    )
    .unwrap();
    std::fs::write(session_dir.join("session.jsonl.zstd"), compressed).unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::DeepseekHarness,
        path: temp.path().join("sessions"),
    })
    .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].messages[0].content, "fresh");
    assert_eq!(sessions[0].messages.len(), 2);
}

#[test]
fn imports_opencode_sqlite_history() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("opencode.db");
    let connection = Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE session (id TEXT, directory TEXT, title TEXT, time_created INTEGER);\
             CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);\
             CREATE TABLE part (id TEXT, message_id TEXT, time_created INTEGER, data TEXT);",
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO session VALUES (?1, ?2, ?3, ?4)",
            ("oc-1", "/workspace/open", "OpenCode session", 1_i64),
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO message VALUES (?1, ?2, ?3, ?4)",
            (
                "message-1",
                "oc-1",
                1_782_276_649_227_i64,
                r#"{"role":"user","time":{"created":1782276649227}}"#,
            ),
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO part VALUES (?1, ?2, ?3, ?4)",
            (
                "part-1",
                "message-1",
                1_782_276_649_227_i64,
                r#"{"type":"text","text":"Inspect this repository"}"#,
            ),
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO part VALUES (?1, ?2, ?3, ?4)",
            (
                "part-2",
                "message-1",
                1_782_276_649_228_i64,
                r#"{"type":"reasoning","text":"Inspect dependencies first"}"#,
            ),
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO part VALUES (?1, ?2, ?3, ?4)",
            (
                "part-3",
                "message-1",
                1_782_276_649_229_i64,
                r#"{"type":"tool","callID":"call-oc-1","tool":"read","state":{"status":"completed","input":{"path":"package.json"},"output":"ok"}}"#,
            ),
        )
        .unwrap();
    drop(connection);

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Opencode,
        path: database,
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "oc-1");
    assert_eq!(sessions[0].messages[0].content, "Inspect this repository");
    assert_eq!(sessions[0].messages.len(), 3);
    assert_eq!(
        sessions[0].messages[1].metadata.kind.as_deref(),
        Some("reasoning")
    );
    assert_eq!(sessions[0].messages[2].role, ImportedAgentMessageRole::Tool);
    assert_eq!(
        sessions[0].messages[2].metadata.tool_call_id.as_deref(),
        Some("call-oc-1")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.tool_name.as_deref(),
        Some("read")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.raw_output.as_ref(),
        Some(&serde_json::json!("ok"))
    );
}

#[test]
fn imports_hermes_sqlite_history() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("state.db");
    let connection = Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE sessions (id TEXT, cwd TEXT, model_config TEXT, title TEXT, archived INTEGER, started_at REAL);\
             CREATE TABLE messages (id INTEGER, session_id TEXT, role TEXT, content TEXT, reasoning_content TEXT, reasoning TEXT, timestamp REAL, active INTEGER, tool_calls TEXT, tool_call_id TEXT, tool_name TEXT);",
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO sessions VALUES (?1, ?2, ?3, ?4, 0, ?5)",
            (
                "hermes-1",
                "/workspace/hermes",
                "{}",
                "Hermes session",
                1_783_584_019_f64,
            ),
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO messages VALUES (1, ?1, ?2, ?3, ?4, NULL, ?5, 1, ?6, NULL, NULL)",
            (
                "hermes-1",
                "assistant",
                "Hermes response",
                "Hermes reasoning",
                1_783_584_024_f64,
                r#"[{"id":"call-1","function":{"name":"read","arguments":"{\"path\":\"README.md\"}"}}]"#,
            ),
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO messages VALUES (2, ?1, 'tool', 'contents', NULL, NULL, ?2, 1, NULL, 'call-1', 'read')",
            ("hermes-1", 1_783_584_025_f64),
        )
        .unwrap();
    drop(connection);

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Hermes,
        path: database,
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "hermes-1");
    assert_eq!(sessions[0].messages.len(), 4);
    assert_eq!(sessions[0].messages[0].content, "Hermes reasoning");
    assert_eq!(
        sessions[0].messages[0].metadata.kind.as_deref(),
        Some("reasoning")
    );
    assert_eq!(sessions[0].messages[1].content, "Hermes response");
    assert_eq!(
        sessions[0].messages[2].metadata.kind.as_deref(),
        Some("tool_call")
    );
    assert_eq!(sessions[0].messages[2].role, ImportedAgentMessageRole::Tool);
    assert_eq!(
        sessions[0].messages[2].metadata.tool_call_id.as_deref(),
        Some("call-1")
    );
    assert_eq!(
        sessions[0].messages[3].metadata.kind.as_deref(),
        Some("tool_result")
    );
}

fn write_cursor_proto_store(root: &Path, session_id: &str, subagent: bool) {
    use cursor::proto::{field_bytes, field_str, field_varint};

    let session_dir = root.join("chats").join("cwdhash").join(session_id);
    std::fs::create_dir_all(&session_dir).unwrap();
    std::fs::write(
        session_dir.join("meta.json"),
        r#"{"title":"Cursor session","cwd":"/workspace/cursor"}"#,
    )
    .unwrap();

    let user = field_str(1, "Hello from Cursor");
    let thinking = field_bytes(3, &field_str(1, "Planning the reply"));
    let assistant = field_bytes(1, &field_str(1, "All set."));
    let shell_args = [field_str(1, "ls"), field_str(2, "/workspace/cursor")].concat();
    let shell_success = [field_str(5, "README.md"), field_varint(3, 0)].concat();
    let shell_result = field_bytes(1, &shell_success);
    let shell_call = [field_bytes(1, &shell_args), field_bytes(2, &shell_result)].concat();
    let tool_call = [field_bytes(1, &shell_call), field_str(57, "call-shell")].concat();
    let tool_step = field_bytes(2, &tool_call);
    let agent_turn = [
        field_bytes(1, &[0x03]),
        field_bytes(2, &[0x04]),
        field_bytes(2, &[0x05]),
        field_bytes(2, &[0x06]),
    ]
    .concat();
    let turn = field_bytes(1, &agent_turn);
    let timing = [field_varint(1, 1_200), field_varint(2, 1_700_000_123_000)].concat();
    let repo = [field_str(1, "/workspace/cursor"), field_str(2, "main")].concat();
    let state = [
        field_bytes(8, &[0x02]),
        field_bytes(14, &timing),
        field_bytes(21, &repo),
    ]
    .concat();

    let mut meta = serde_json::json!({
        "name": "Cursor metadata",
        "latestRootBlobId": "01",
        "createdAt": 1_700_000_123_000u64,
        "lastUsedModel": "gpt-5"
    });
    if subagent {
        meta["subagentInfo"] = serde_json::json!({ "parentChatId": "parent" });
    }

    let database = session_dir.join("store.db");
    let connection = Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE meta (key TEXT, value TEXT);\
             CREATE TABLE blobs (id TEXT, data BLOB);",
        )
        .unwrap();
    connection
        .execute("INSERT INTO meta VALUES ('0', ?1)", [meta.to_string()])
        .unwrap();
    for (id, data) in [
        ("01", state.as_slice()),
        ("02", turn.as_slice()),
        ("03", user.as_slice()),
        ("04", thinking.as_slice()),
        ("05", tool_step.as_slice()),
        ("06", assistant.as_slice()),
    ] {
        connection
            .execute(
                "INSERT INTO blobs VALUES (?1, ?2)",
                rusqlite::params![id, data],
            )
            .unwrap();
    }
}

#[test]
fn imports_cursor_protobuf_dag_with_roles_tools_and_timestamps() {
    let temp = tempfile::tempdir().unwrap();
    write_cursor_proto_store(temp.path(), "cursor-session", false);

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Cursor,
        path: temp.path().to_path_buf(),
    })
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "cursor-session");
    assert_eq!(sessions[0].title.as_deref(), Some("Cursor session"));
    assert_eq!(
        sessions[0].workspace_path.as_deref(),
        Some(Path::new("/workspace/cursor"))
    );
    assert_eq!(sessions[0].messages[0].role, ImportedAgentMessageRole::User);
    assert_eq!(sessions[0].messages[0].content, "Hello from Cursor");
    assert_eq!(
        sessions[0].messages[1].metadata.kind.as_deref(),
        Some("reasoning")
    );
    assert_eq!(sessions[0].messages[2].role, ImportedAgentMessageRole::Tool);
    assert_eq!(
        sessions[0].messages[2].metadata.kind.as_deref(),
        Some("tool_call")
    );
    assert_eq!(
        sessions[0].messages[2].metadata.tool_name.as_deref(),
        Some("shell")
    );
    assert_eq!(
        sessions[0].messages[3].metadata.kind.as_deref(),
        Some("tool_result")
    );
    assert_eq!(sessions[0].messages[3].content, "README.md");
    assert_eq!(
        sessions[0].messages[4].role,
        ImportedAgentMessageRole::Assistant
    );
    assert_eq!(sessions[0].messages[4].content, "All set.");
    assert_eq!(
        sessions[0].messages[4].metadata.model.as_deref(),
        Some("gpt-5")
    );
    assert!(sessions[0].messages[0].created_at.is_some());
}

#[test]
fn cursor_subagent_and_empty_stores_are_not_listed() {
    let temp = tempfile::tempdir().unwrap();
    write_cursor_proto_store(temp.path(), "cursor-child", true);
    let empty_dir = temp.path().join("acp-sessions").join("cursor-empty");
    std::fs::create_dir_all(&empty_dir).unwrap();
    let database = empty_dir.join("store.db");
    let connection = Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE meta (key TEXT, value TEXT);\
             CREATE TABLE blobs (id TEXT, data BLOB);",
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO meta VALUES ('0', ?1)",
            [r#"{"name":"Empty","latestRootBlobId":"aa"}"#],
        )
        .unwrap();
    drop(connection);

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Cursor,
        path: temp.path().to_path_buf(),
    })
    .unwrap();
    assert!(sessions.is_empty());
}

#[test]
fn scan_lists_cursor_sqlite_stores() {
    let temp = tempfile::tempdir().unwrap();
    write_cursor_proto_store(temp.path(), "cursor-scan", false);
    let entries = scan_configured_history(
        AgentKind::Cursor,
        &HashMap::from([(
            "CURSOR_CONFIG_DIR".to_string(),
            temp.path().to_string_lossy().into_owned(),
        )]),
    )
    .unwrap();
    let scanned = entries
        .iter()
        .find(|entry| entry.external_session_id == "cursor-scan")
        .expect("configured Cursor root is scanned");
    assert_eq!(scanned.title.as_deref(), Some("Cursor session"));
    assert!(scanned.updated_at.is_some());
}

#[cfg(unix)]
#[test]
fn cursor_history_scan_does_not_follow_directory_symlinks() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let chats = temp.path().join("chats");
    std::fs::create_dir_all(&chats).unwrap();
    symlink(&chats, chats.join("loop")).unwrap();

    let sessions = import_history_source(&AgentHistorySource {
        agent_type: AgentKind::Cursor,
        path: chats,
    })
    .unwrap();

    assert!(sessions.is_empty());
}
