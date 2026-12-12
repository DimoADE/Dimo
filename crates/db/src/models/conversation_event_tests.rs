use std::{str::FromStr, time::Duration};

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

use super::*;
use crate::models::{
    conversation::{ConversationRecord, CreateConversationRecord},
    conversation_turn::{ConversationTurnRecord, CreateConversationTurn},
    project::{CreateProject, Project},
    task::{CreateTask, Task},
    workspace::{CreateWorkspace, Workspace},
};

async fn setup_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("connect memory db");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .expect("disable foreign keys");
    pool
}

async fn setup_concurrent_file_pool() -> (SqlitePool, String) {
    let db_path = std::env::temp_dir().join(format!(
        "dimo-conversation-events-{}.sqlite",
        Uuid::new_v4()
    ));
    let options = SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(5))
        .foreign_keys(false);
    let db_path = db_path.to_string_lossy().to_string();
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                sqlx::query("PRAGMA foreign_keys = OFF")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await
        .expect("connect file db");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .expect("disable foreign keys");
    (pool, db_path)
}

#[tokio::test]
async fn conversation_event_append_allocates_sequence_and_dedupes() {
    let pool = setup_pool().await;
    let conversation_id = Uuid::new_v4();
    ConversationRecord::create(
        &pool,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: None,
            initial_prompt: None,
            status: None,
            executor: Some("agent"),
        },
    )
    .await
    .expect("create conversation");
    let turn = ConversationTurnRecord::create_pending(
        &pool,
        Uuid::new_v4(),
        CreateConversationTurn {
            conversation_id,
            prompt_id: Some("prompt-1"),
            text_preview: Some("hello"),
            input_blocks_json: "[]",
        },
    )
    .await
    .expect("create turn");

    let first = ConversationEventRecord::append(
        &pool,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: Some(turn.id),
            binding_id: None,
            connection_id: Some("connection-1"),
            prompt_id: Some("prompt-1"),
            source: "user",
            event_kind: "user_turn_created",
            normalized_json: r#"{"kind":"user_turn_created"}"#,
            raw_json: None,
            idempotency_key: Some("turn-created:1"),
        },
    )
    .await
    .expect("append first");
    assert_eq!(first.sequence, 1);

    let second = ConversationEventRecord::append(
        &pool,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: Some(turn.id),
            binding_id: None,
            connection_id: Some("connection-1"),
            prompt_id: Some("prompt-1"),
            source: "acp",
            event_kind: "assistant_text_delta",
            normalized_json: r#"{"kind":"assistant_text_delta","text":"hi"}"#,
            raw_json: Some(r#"{"method":"session/update"}"#),
            idempotency_key: None,
        },
    )
    .await
    .expect("append second");
    assert_eq!(second.sequence, 2);

    let duplicate = ConversationEventRecord::append(
        &pool,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: Some(turn.id),
            binding_id: None,
            connection_id: Some("connection-1"),
            prompt_id: Some("prompt-1"),
            source: "user",
            event_kind: "user_turn_created",
            normalized_json: r#"{"kind":"user_turn_created"}"#,
            raw_json: None,
            idempotency_key: Some("turn-created:1"),
        },
    )
    .await
    .expect("append duplicate");
    assert_eq!(duplicate.id, first.id);
    assert_eq!(duplicate.sequence, 1);

    let page = ConversationEventRecord::events_since(&pool, conversation_id, 1, 10)
        .await
        .expect("events since");
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].sequence, 2);
}

#[tokio::test]
async fn insert_nullifies_a_turn_id_that_does_not_exist() {
    let pool = setup_pool().await;

    let conversation_id = Uuid::new_v4();
    ConversationRecord::create(
        &pool,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: None,
            initial_prompt: None,
            status: None,
            executor: Some("agent"),
        },
    )
    .await
    .expect("create conversation");

    let record = ConversationEventRecord::append(
        &pool,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: Some(Uuid::new_v4()),
            binding_id: None,
            connection_id: Some("connection-1"),
            prompt_id: None,
            source: "acp",
            event_kind: "assistant_text_delta",
            normalized_json: r#"{"kind":"assistant_text_delta","text":"hi"}"#,
            raw_json: None,
            idempotency_key: Some("orphan-turn"),
        },
    )
    .await
    .expect("append with missing turn");
    assert_eq!(record.turn_id, None);
}

#[tokio::test]
async fn recent_of_kind_with_executor_covers_historical_spellings_newest_first() {
    // Recovering an agent's last-advertised session controls must see
    // conversations stored under ANY historical executor spelling
    // (`CLAUDE_CODE`, `claude_code`, …) and yield the newest event first.
    let pool = setup_pool().await;

    let append_mode_event = |executor: &'static str, payload: &'static str| {
        let pool = pool.clone();
        async move {
            let conversation_id = Uuid::new_v4();
            ConversationRecord::create(
                &pool,
                conversation_id,
                CreateConversationRecord {
                    workspace_id: Uuid::new_v4(),
                    task_id: None,
                    title: None,
                    initial_prompt: None,
                    status: None,
                    executor: Some(executor),
                },
            )
            .await
            .expect("create conversation");
            ConversationEventRecord::append(
                &pool,
                AppendConversationEvent {
                    id: Uuid::new_v4(),
                    conversation_id,
                    turn_id: None,
                    binding_id: None,
                    connection_id: None,
                    prompt_id: None,
                    source: "acp",
                    event_kind: "session_mode_updated",
                    normalized_json: payload,
                    raw_json: None,
                    idempotency_key: None,
                },
            )
            .await
            .expect("append event");
        }
    };

    append_mode_event(
        "CLAUDE_CODE",
        r#"{"kind":"session_mode_updated","modes":[{"id":"old"}]}"#,
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    append_mode_event(
        "claude_code",
        r#"{"kind":"session_mode_updated","modes":[{"id":"new"}]}"#,
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    append_mode_event(
        "codex",
        r#"{"kind":"session_mode_updated","modes":[{"id":"codex"}]}"#,
    )
    .await;

    let rows =
        ConversationEventRecord::recent_of_kind_with_executor(&pool, "session_mode_updated", 50)
            .await
            .expect("query recent events");
    assert_eq!(rows.len(), 3);

    let claude: Vec<_> = rows
        .iter()
        .filter(|(executor, _)| {
            api_types::AgentKind::from_lenient(executor) == Some(api_types::AgentKind::ClaudeCode)
        })
        .collect();
    assert_eq!(claude.len(), 2, "both historical spellings must match");
    assert!(
        claude[0].1.normalized_json.contains("\"new\""),
        "newest claude event must come first"
    );
    assert!(
        rows.iter().any(|(executor, _)| executor == "codex"),
        "other agents' events remain available for their own lookups"
    );
}

#[tokio::test]
async fn conversation_event_append_serializes_concurrent_sequence_allocation() {
    let (pool, db_path) = setup_concurrent_file_pool().await;
    let project_id = Uuid::new_v4();
    Project::create(
        &pool,
        &CreateProject {
            name: "Test Project".to_string(),
            ..Default::default()
        },
        project_id,
    )
    .await
    .expect("create project");
    let task_id = Uuid::new_v4();
    Task::create(
        &pool,
        &CreateTask {
            project_id,
            title: "Test Task".to_string(),
            description: None,
            status: None,
            parent_workspace_id: None,
            image_ids: None,
        },
        task_id,
    )
    .await
    .expect("create task");
    let workspace_id = Uuid::new_v4();
    Workspace::create(
        &pool,
        &CreateWorkspace {
            project_id,
            parent_workspace_id: None,
            branch: "main".to_string(),
            container_ref: None,
            use_worktree: false,
            agent_working_dir: None,
        },
        workspace_id,
        task_id,
    )
    .await
    .expect("create workspace");
    let conversation_id = Uuid::new_v4();
    ConversationRecord::create(
        &pool,
        conversation_id,
        CreateConversationRecord {
            workspace_id,
            task_id: Some(task_id),
            title: None,
            initial_prompt: None,
            status: None,
            executor: Some("agent"),
        },
    )
    .await
    .expect("create conversation");
    let turn = ConversationTurnRecord::create_pending(
        &pool,
        Uuid::new_v4(),
        CreateConversationTurn {
            conversation_id,
            prompt_id: Some("prompt-1"),
            text_preview: Some("hello"),
            input_blocks_json: "[]",
        },
    )
    .await
    .expect("create turn");

    let mut join_set = tokio::task::JoinSet::new();
    for index in 0..24 {
        let pool = pool.clone();
        let turn_id = turn.id;
        join_set.spawn(async move {
            let idempotency_key = format!("event:{index}");
            ConversationEventRecord::append(
                &pool,
                AppendConversationEvent {
                    id: Uuid::new_v4(),
                    conversation_id,
                    turn_id: Some(turn_id),
                    binding_id: None,
                    connection_id: Some("connection-1"),
                    prompt_id: Some("prompt-1"),
                    source: "acp",
                    event_kind: "assistant_text_delta",
                    normalized_json: r#"{"kind":"assistant_text_delta","text":"hi"}"#,
                    raw_json: Some(r#"{"method":"session/update"}"#),
                    idempotency_key: Some(idempotency_key.as_str()),
                },
            )
            .await
        });
    }

    let mut sequences = Vec::new();
    while let Some(result) = join_set.join_next().await {
        let record = result.expect("join task").expect("append event");
        sequences.push(record.sequence);
    }

    sequences.sort_unstable();
    assert_eq!(sequences, (1..=24).collect::<Vec<_>>());

    pool.close().await;
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{db_path}{suffix}"));
    }
}

#[test]
fn small_assistant_text_is_not_copied_or_capped() {
    let (normalized, raw) = cap_stored_event_payloads(
        "assistant_text_delta",
        r#"{"kind":"assistant_text_delta","text":"hi"}"#,
        Some(r#"{"method":"session/update"}"#),
    );
    assert!(matches!(normalized, std::borrow::Cow::Borrowed(_)));
    assert!(matches!(raw, Some(std::borrow::Cow::Borrowed(_))));
}

#[tokio::test]
async fn oversized_tool_call_is_stored_with_a_visible_truncation_marker() {
    let pool = setup_pool().await;
    let conversation_id = Uuid::new_v4();
    let output = "x".repeat(100_000);
    let normalized = format!(
        r#"{{"kind":"tool_call_upsert","tool_call":{{"tool_call_id":"call-1","status":"completed","raw_output":"{output}"}}}}"#
    );
    let stored = ConversationEventRecord::append(
        &pool,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: None,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            source: "acp",
            event_kind: "tool_call_upsert",
            normalized_json: &normalized,
            raw_json: Some(&normalized),
            idempotency_key: None,
        },
    )
    .await
    .expect("append oversized tool call");

    assert!(stored.normalized_json.len() <= MAX_STORED_EVENT_JSON_BYTES);
    assert!(stored.normalized_json.contains("[truncated]"));
    assert!(stored.raw_json.is_none());
    let parsed: serde_json::Value =
        serde_json::from_str(&stored.normalized_json).expect("capped json parses");
    assert_eq!(parsed["kind"], "tool_call_upsert");
    assert_eq!(parsed["tool_call"]["tool_call_id"], "call-1");
}

#[test]
fn truncated_terminal_output_is_marked() {
    let output = "y".repeat(20_000);
    let normalized = format!(
        r#"{{"kind":"terminal_updated","terminal":{{"terminal_id":"term-1","status":"finished","output_summary":"{output}","output_truncated":false}}}}"#
    );
    let (capped, raw) =
        cap_stored_event_payloads("terminal_updated", &normalized, Some(r#"{"raw":true}"#));
    assert!(raw.is_none());
    let parsed: serde_json::Value =
        serde_json::from_str(capped.as_ref()).expect("terminal json parses");
    assert_eq!(parsed["terminal"]["output_truncated"], true);
    assert!(
        parsed["terminal"]["output_summary"]
            .as_str()
            .unwrap_or("")
            .contains("[truncated]")
    );
}

#[tokio::test]
async fn compact_oversized_payloads_rewrites_rows_inserted_before_the_cap() {
    let pool = setup_pool().await;
    let id = Uuid::new_v4();
    let conversation_id = Uuid::new_v4();
    let output = "z".repeat(80_000);
    let normalized = format!(
        r#"{{"kind":"tool_call_upsert","tool_call":{{"tool_call_id":"old","status":"completed","raw_output":"{output}"}}}}"#
    );
    sqlx::query(
        "INSERT INTO conversation_events (
            id, conversation_id, sequence, source, event_kind, normalized_json, raw_json
         ) VALUES (?, ?, 1, 'acp', 'tool_call_upsert', ?, ?)",
    )
    .bind(id)
    .bind(conversation_id)
    .bind(&normalized)
    .bind(&normalized)
    .execute(&pool)
    .await
    .expect("insert historical oversized row");

    let reclaimed = ConversationEventRecord::compact_oversized_payloads(&pool, 25)
        .await
        .expect("compact");
    assert!(reclaimed > 0);

    let stored = sqlx::query_as::<_, ConversationEventRecord>(&format!(
        "SELECT {EVENT_COLUMNS} FROM conversation_events WHERE id = ?"
    ))
    .bind(id)
    .fetch_one(&pool)
    .await
    .expect("read compacted row");
    assert!(stored.normalized_json.len() <= MAX_STORED_EVENT_JSON_BYTES);
    assert!(stored.normalized_json.contains("[truncated]"));
    assert!(stored.raw_json.is_none());
    assert_eq!(
        ConversationEventRecord::compact_oversized_payloads(&pool, 25)
            .await
            .expect("second compact"),
        0
    );
}

async fn seed_test_session(pool: &SqlitePool, session_id: Uuid) {
    let project_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let workspace_id = Uuid::new_v4();
    sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, 'Test', ?, 0)")
        .bind(project_id)
        .bind(format!("/tmp/conv-evt-{}", project_id.simple()))
        .execute(pool)
        .await
        .expect("seed project");
    sqlx::query("INSERT INTO tasks (id, project_id, title, status) VALUES (?, ?, 'T', 'todo')")
        .bind(task_id)
        .bind(project_id)
        .execute(pool)
        .await
        .expect("seed task");
    sqlx::query(
        "INSERT INTO workspaces (id, project_id, task_id, branch, use_worktree) VALUES (?, ?, ?, 'main', 0)",
    )
    .bind(workspace_id)
    .bind(project_id)
    .bind(task_id)
    .execute(pool)
    .await
    .expect("seed workspace");
    sqlx::query(
        "INSERT INTO sessions (id, workspace_id, task_id, name, status) VALUES (?, ?, ?, 'S', 'todo')",
    )
    .bind(session_id)
    .bind(workspace_id)
    .bind(task_id)
    .execute(pool)
    .await
    .expect("seed session");
}

#[tokio::test]
async fn compact_oversized_payloads_with_reader_skips_write_pool_when_clean() {
    let db = crate::DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db with separate reader/writer pools");
    let conversation_id = Uuid::new_v4();
    seed_test_session(db.writer().as_pool(), conversation_id).await;
    let small_json = r#"{"kind":"assistant_text_delta","text":"hello"}"#;
    sqlx::query(
        "INSERT INTO conversation_events (
            id, conversation_id, sequence, source, event_kind, normalized_json
         ) VALUES (?, ?, 1, 'acp', 'assistant_text_delta', ?)",
    )
    .bind(Uuid::new_v4())
    .bind(conversation_id)
    .bind(small_json)
    .execute(db.writer().as_pool())
    .await
    .expect("insert small row");

    // Hold the sole WritePool(1) connection open to prove the clean scan never touches it.
    let held_writer = db
        .writer()
        .as_pool()
        .acquire()
        .await
        .expect("checkout sole writer connection");

    let clean_reclaimed = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        ConversationEventRecord::compact_oversized_payloads_with_reader(
            db.reader().as_pool(),
            db.writer().as_pool(),
            25,
        ),
    )
    .await
    .expect("clean compaction scan must not wait on WritePool")
    .expect("clean compaction succeeds");
    assert_eq!(clean_reclaimed, 0);

    drop(held_writer);

    // Now insert an oversized historical row and confirm read_pool + write_pool compacts it.
    let oversized_id = Uuid::new_v4();
    let output = "w".repeat(80_000);
    let oversized = format!(
        r#"{{"kind":"tool_call_upsert","tool_call":{{"tool_call_id":"legacy","status":"completed","raw_output":"{output}"}}}}"#
    );
    sqlx::query(
        "INSERT INTO conversation_events (
            id, conversation_id, sequence, source, event_kind, normalized_json, raw_json
         ) VALUES (?, ?, 2, 'acp', 'tool_call_upsert', ?, ?)",
    )
    .bind(oversized_id)
    .bind(conversation_id)
    .bind(&oversized)
    .bind(&oversized)
    .execute(db.writer().as_pool())
    .await
    .expect("insert oversized row");

    let reclaimed = ConversationEventRecord::compact_oversized_payloads_with_reader(
        db.reader().as_pool(),
        db.writer().as_pool(),
        25,
    )
    .await
    .expect("compact with reader");
    assert!(reclaimed > 0);
}

#[tokio::test]
async fn apply_compacted_event_payloads_skips_concurrently_modified_row() {
    let db = crate::DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let conversation_id = Uuid::new_v4();
    seed_test_session(db.writer().as_pool(), conversation_id).await;
    let row_id = Uuid::new_v4();
    let original_normalized = r#"{"kind":"assistant_text_delta","text":"part1"}"#;
    let oversized_raw = "r".repeat(MAX_STORED_EVENT_JSON_BYTES + 1024);

    sqlx::query(
        "INSERT INTO conversation_events (
            id, conversation_id, sequence, source, event_kind, normalized_json, raw_json
         ) VALUES (?, ?, 1, 'acp', 'assistant_text_delta', ?, ?)",
    )
    .bind(row_id)
    .bind(conversation_id)
    .bind(original_normalized)
    .bind(&oversized_raw)
    .execute(db.writer().as_pool())
    .await
    .expect("insert event with oversized raw_json");

    // Phase 1: scan & plan on read_pool.
    let rows = fetch_oversized_event_payloads(db.reader().as_pool(), 25)
        .await
        .expect("scan oversized rows");
    let planned = plan_compacted_event_payloads(rows);
    assert_eq!(planned.len(), 1);

    // Concurrent writer (e.g. EventFolder) folds the row before compaction acquires WritePool.
    let folded_normalized = r#"{"kind":"assistant_text_delta","text":"part1+part2+part3"}"#;
    let folded_raw = r#"{"folded":true,"foldedType":"assistant_text","eventCount":3,"firstSequence":1,"lastSequence":3}"#;
    sqlx::query(
        "UPDATE conversation_events SET source = 'system', normalized_json = ?, raw_json = ? WHERE id = ?",
    )
    .bind(folded_normalized)
    .bind(folded_raw)
    .bind(row_id)
    .execute(db.writer().as_pool())
    .await
    .expect("simulate concurrent fold");

    // Phase 2: apply stale compaction plan — must not clobber the folded row.
    let mut conn = db.writer().as_pool().acquire().await.expect("writer conn");
    let reclaimed = apply_compacted_event_payloads(&mut conn, &planned)
        .await
        .expect("apply planned compaction");
    assert_eq!(reclaimed, 0);

    let stored = sqlx::query_as::<_, ConversationEventRecord>(&format!(
        "SELECT {EVENT_COLUMNS} FROM conversation_events WHERE id = ?"
    ))
    .bind(row_id)
    .fetch_one(db.reader().as_pool())
    .await
    .expect("read preserved folded row");
    assert_eq!(stored.source, "system");
    assert_eq!(stored.normalized_json, folded_normalized);
    assert_eq!(stored.raw_json.as_deref(), Some(folded_raw));
}

#[tokio::test]
async fn compact_oversized_payloads_for_conversation_is_scoped_and_batched() {
    let db = crate::DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let target_conv = Uuid::new_v4();
    let other_conv = Uuid::new_v4();
    seed_test_session(db.writer().as_pool(), target_conv).await;
    seed_test_session(db.writer().as_pool(), other_conv).await;
    let output = "m".repeat(80_000);
    let oversized = format!(
        r#"{{"kind":"tool_call_upsert","tool_call":{{"tool_call_id":"legacy","status":"completed","raw_output":"{output}"}}}}"#
    );

    let mut target_ids = Vec::new();
    for seq in 1..=5i64 {
        let id = Uuid::new_v4();
        target_ids.push(id);
        sqlx::query(
            "INSERT INTO conversation_events (
                id, conversation_id, sequence, source, event_kind, normalized_json, raw_json
             ) VALUES (?, ?, ?, 'acp', 'tool_call_upsert', ?, ?)",
        )
        .bind(id)
        .bind(target_conv)
        .bind(seq)
        .bind(&oversized)
        .bind(&oversized)
        .execute(db.writer().as_pool())
        .await
        .expect("insert target oversized row");
    }

    let other_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO conversation_events (
            id, conversation_id, sequence, source, event_kind, normalized_json, raw_json
         ) VALUES (?, ?, 1, 'acp', 'tool_call_upsert', ?, ?)",
    )
    .bind(other_id)
    .bind(other_conv)
    .bind(&oversized)
    .bind(&oversized)
    .execute(db.writer().as_pool())
    .await
    .expect("insert other conversation oversized row");

    // Compact only target_conv in small batches of 2.
    let reclaimed = ConversationEventRecord::compact_oversized_payloads_for_conversation(
        db.reader().as_pool(),
        db.writer().as_pool(),
        target_conv,
        2,
    )
    .await
    .expect("compact target conversation");
    assert!(reclaimed > 0);

    for id in target_ids {
        let row = sqlx::query_as::<_, ConversationEventRecord>(&format!(
            "SELECT {EVENT_COLUMNS} FROM conversation_events WHERE id = ?"
        ))
        .bind(id)
        .fetch_one(db.reader().as_pool())
        .await
        .expect("read compacted target row");
        assert!(row.normalized_json.len() <= MAX_STORED_EVENT_JSON_BYTES);
        assert!(row.raw_json.is_none());
    }

    // Other conversation must remain completely untouched.
    let untouched = sqlx::query_as::<_, ConversationEventRecord>(&format!(
        "SELECT {EVENT_COLUMNS} FROM conversation_events WHERE id = ?"
    ))
    .bind(other_id)
    .fetch_one(db.reader().as_pool())
    .await
    .expect("read other conversation row");
    assert_eq!(untouched.normalized_json.len(), oversized.len());
    assert_eq!(untouched.raw_json.as_deref(), Some(oversized.as_str()));
}

#[test]
fn available_commands_updated_omits_raw_json_and_caps_oversized_payload_as_valid_json() {
    let small = serde_json::json!({
        "kind": "available_commands_updated",
        "commands": [{ "name": "help", "description": "Show help" }]
    })
    .to_string();
    let (norm, raw) = cap_stored_event_payloads("available_commands_updated", &small, Some(&small));
    assert_eq!(norm.as_ref(), small);
    assert!(raw.is_none());

    // Oversized available_commands_updated must be capped to <= MAX_STORED_EVENT_JSON_BYTES
    // while staying valid JSON with kind + commands array.
    let huge_desc = "x".repeat(4096);
    let commands: Vec<Value> = (0..64)
        .map(|i| {
            serde_json::json!({
                "name": format!("cmd-{i}"),
                "description": huge_desc,
            })
        })
        .collect();
    let oversized = serde_json::json!({
        "kind": "available_commands_updated",
        "commands": commands,
    })
    .to_string();
    assert!(oversized.len() > MAX_STORED_EVENT_JSON_BYTES);

    let (capped, capped_raw) =
        cap_stored_event_payloads("available_commands_updated", &oversized, Some(&oversized));
    assert!(capped.len() <= MAX_STORED_EVENT_JSON_BYTES);
    assert!(capped_raw.is_none());
    let parsed: Value = serde_json::from_str(&capped).expect("valid json");
    assert_eq!(parsed["kind"], "available_commands_updated");
    assert!(parsed["commands"].is_array());

    // Identical raw_json is dropped for any event kind.
    let generic = r#"{"kind":"plan_updated","entries":[]}"#;
    let (_, dedup_raw) = cap_stored_event_payloads("plan_updated", generic, Some(generic));
    assert!(dedup_raw.is_none());
}
