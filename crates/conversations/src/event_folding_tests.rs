use agents::conversation::{ContentBlock, ConversationInputBlock, ConversationTimelineRow};
use db::{DBService, models::conversation_event::AppendConversationEvent};

use super::*;
use crate::projection::{ConversationEventAppender, ConversationProjector};

async fn create_test_session(pool: &SqlitePool) -> Uuid {
    let project_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let workspace_id = Uuid::new_v4();
    let conv_id = Uuid::new_v4();
    let root_path = format!("/tmp/fold-{project_id}");
    sqlx::query(
        "INSERT INTO projects (id, name, root_path, created_at, updated_at) \
         VALUES (?, 'Fold Project', ?, datetime('now'), datetime('now'))",
    )
    .bind(project_id)
    .bind(&root_path)
    .execute(pool)
    .await
    .expect("insert project");
    sqlx::query(
        "INSERT INTO tasks (id, project_id, title, status, created_at, updated_at) \
         VALUES (?, ?, 'Fold Task', 'todo', datetime('now'), datetime('now'))",
    )
    .bind(task_id)
    .bind(project_id)
    .execute(pool)
    .await
    .expect("insert task");
    sqlx::query(
        "INSERT INTO workspaces (id, project_id, task_id, container_ref, branch, use_worktree, archived, pinned, created_at, updated_at) \
         VALUES (?, ?, ?, ?, 'main', 0, 0, 0, datetime('now'), datetime('now'))",
    )
    .bind(workspace_id)
    .bind(project_id)
    .bind(task_id)
    .bind(&root_path)
    .execute(pool)
    .await
    .expect("insert workspace");
    sqlx::query(
        "INSERT INTO sessions (id, workspace_id, name, status, created_at, updated_at) \
         VALUES (?, ?, 'Fold Test', 'todo', datetime('now'), datetime('now'))",
    )
    .bind(conv_id)
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("insert session");
    conv_id
}

async fn append_ev(
    pool: &SqlitePool,
    conv_id: Uuid,
    turn_id: Option<Uuid>,
    source: &str,
    kind: &str,
    ev: &ConversationEvent,
) -> ConversationEventRecord {
    let json = serde_json::to_string(ev).unwrap();
    ConversationEventAppender::append(
        pool,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id: conv_id,
            turn_id,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            source,
            event_kind: kind,
            normalized_json: &json,
            raw_json: None,
            idempotency_key: None,
        },
    )
    .await
    .expect("append test event")
}

async fn append_streaming_turn(
    pool: &SqlitePool,
    conv_id: Uuid,
    chunks: &[&str],
    complete: bool,
) -> Uuid {
    let turn_id = Uuid::new_v4();
    let user_ev = ConversationEvent::UserTurnCreated {
        blocks: vec![ConversationInputBlock::Text {
            text: "Hello".into(),
        }],
        workflow_refs: Vec::new(),
        visibility: agents::ConversationInputVisibility::User,
        internal_event_kind: None,
    };
    append_ev(
        pool,
        conv_id,
        Some(turn_id),
        "user",
        "user_turn_created",
        &user_ev,
    )
    .await;
    for chunk in chunks {
        let delta = ConversationEvent::AssistantTextDelta {
            text: (*chunk).to_string(),
            message_id: Some("msg-1".into()),
        };
        append_ev(
            pool,
            conv_id,
            Some(turn_id),
            "agent",
            "assistant_text_delta",
            &delta,
        )
        .await;
    }
    if complete {
        let done = ConversationEvent::TurnCompleted {
            stop_reason: Some("end_turn".into()),
        };
        append_ev(
            pool,
            conv_id,
            Some(turn_id),
            "agent",
            "turn_completed",
            &done,
        )
        .await;
    }
    turn_id
}

#[tokio::test]
async fn fold_preserves_sequence_continuity() {
    let db = DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let pool = db.writer().as_pool();
    let conv_id = create_test_session(pool).await;

    let chunks = vec!["token "; 100];
    append_streaming_turn(pool, conv_id, &chunks, true).await;

    let alloc_before: i64 = sqlx::query_scalar(
        "SELECT last_allocated_sequence FROM conversation_projection_snapshots WHERE conversation_id = ?",
    )
    .bind(conv_id)
    .fetch_one(pool)
    .await
    .expect("alloc_before");
    assert_eq!(alloc_before, 102);

    let report = EventFolder::fold_conversation_with_buffer(db.writer(), conv_id, 0)
        .await
        .expect("fold");
    assert_eq!(report.events_before, 102);
    // 1 UserTurnCreated + 1 folded AssistantTextDelta + 1 TurnCompleted = 3!
    assert_eq!(report.events_after, 3);
    assert_eq!(report.fold_operations, 1);

    let alloc_after: i64 = sqlx::query_scalar(
        "SELECT last_allocated_sequence FROM conversation_projection_snapshots WHERE conversation_id = ?",
    )
    .bind(conv_id)
    .fetch_one(pool)
    .await
    .expect("alloc_after");
    assert_eq!(alloc_after, alloc_before);

    // Next appended event strictly advances to 103.
    let next_rec = append_ev(
        pool,
        conv_id,
        None,
        "user",
        "user_turn_queued",
        &ConversationEvent::UserTurnQueued,
    )
    .await;
    assert_eq!(next_rec.sequence, 103);
}

#[tokio::test]
async fn fold_does_not_touch_unsettled_turns() {
    let db = DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let pool = db.writer().as_pool();
    let conv_id = create_test_session(pool).await;

    let chunks = vec!["streaming "; 50];
    append_streaming_turn(pool, conv_id, &chunks, false).await;

    let report = EventFolder::fold_conversation_with_buffer(db.writer(), conv_id, 0)
        .await
        .expect("fold unsettled");
    assert_eq!(report.fold_operations, 0);
    assert_eq!(report.events_before, 51);
    assert_eq!(report.events_after, 51);
}

#[tokio::test]
async fn fold_preserves_full_content() {
    let db = DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let pool = db.writer().as_pool();
    let conv_id = create_test_session(pool).await;

    // 100 chunks * 520 bytes = 52,000 bytes (> 32 KiB preview cap!).
    let piece = "A".repeat(520);
    let chunks: Vec<&str> = (0..100).map(|_| piece.as_str()).collect();
    append_streaming_turn(pool, conv_id, &chunks, true).await;

    let report = EventFolder::fold_conversation_with_buffer(db.writer(), conv_id, 0)
        .await
        .expect("fold 50KB");
    assert_eq!(report.events_after, 3);

    let remaining = ConversationEventRecord::events_since(pool, conv_id, 0, i64::MAX)
        .await
        .expect("remaining");
    let folded_row = remaining
        .iter()
        .find(|r| r.source == FOLDED_EVENT_SOURCE)
        .expect("folded row");
    let meta = FoldedEvent::from_record(folded_row).expect("folded metadata");
    assert_eq!(meta.event_count, 100);
    assert_eq!(meta.full_content.len(), 52_000);
}

#[tokio::test]
async fn fold_survives_projection_version_upgrade() {
    let db = DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let pool = db.writer().as_pool();
    let conv_id = create_test_session(pool).await;

    let chunks = vec![
        "Hello ",
        "world, ",
        "event ",
        "folding ",
        "is ",
        "lossless!",
    ];
    append_streaming_turn(pool, conv_id, &chunks, true).await;

    let timeline_before = ConversationProjector::project(pool, conv_id)
        .await
        .expect("project before");

    let report = EventFolder::fold_conversation_with_buffer(db.writer(), conv_id, 0)
        .await
        .expect("fold");
    assert_eq!(report.fold_operations, 1);

    // Simulate a projection version bump / cold snapshot wipe.
    sqlx::query("DELETE FROM conversation_projection_snapshots WHERE conversation_id = ?")
        .bind(conv_id)
        .execute(pool)
        .await
        .expect("wipe snapshot");
    sqlx::query("DELETE FROM conversation_timeline_rows WHERE conversation_id = ?")
        .bind(conv_id)
        .execute(pool)
        .await
        .expect("wipe timeline rows");

    let timeline_after = ConversationProjector::project(pool, conv_id)
        .await
        .expect("cold rebuild after fold");
    assert_eq!(timeline_after.rows, timeline_before.rows);
    assert_eq!(timeline_after.last_sequence, timeline_before.last_sequence);

    let assistant_text = timeline_after
        .rows
        .iter()
        .find_map(|r| match &r.row {
            ConversationTimelineRow::MessageTurn { turn, .. }
                if matches!(turn.role, agents::conversation::TurnRole::Assistant) =>
            {
                turn.blocks.iter().find_map(|b| match b {
                    ContentBlock::Text { text } => Some(text.clone()),
                    _ => None,
                })
            }
            _ => None,
        })
        .expect("assistant text");
    assert_eq!(assistant_text, "Hello world, event folding is lossless!");
}

#[tokio::test]
async fn fold_all_settled_with_reader_skips_write_pool_when_nothing_to_fold() {
    let db = DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let pool = db.writer().as_pool();
    let conv_id = create_test_session(pool).await;

    // Only 1 settled turn — well inside RECENT_TURN_BUFFER (50), so nothing should fold.
    append_streaming_turn(pool, conv_id, &["a", "b", "c"], true).await;

    // Hold the sole WritePool(1) connection open to prove the no-op scan never acquires it.
    let held_writer = db
        .writer()
        .as_pool()
        .acquire()
        .await
        .expect("checkout sole writer connection");

    let report = tokio::time::timeout(
        Duration::from_secs(2),
        EventFolder::fold_all_settled_with_reader(db.reader(), db.writer()),
    )
    .await
    .expect("clean folding scan must not wait on WritePool")
    .expect("fold_all_settled_with_reader succeeds");
    assert_eq!(report.fold_operations, 0);

    drop(held_writer);

    // With buffer = 0, the settled turn is now eligible and folds cleanly via ReadPool + WritePool.
    let folded = EventFolder::fold_all_settled_with_reader_and_buffer(db.reader(), db.writer(), 0)
        .await
        .expect("fold eligible settled turn");
    assert_eq!(folded.fold_operations, 1);
    assert_eq!(folded.events_after, 3);
}

#[tokio::test]
async fn concurrent_fold_does_not_double_apply_stale_plan() {
    let db = DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let pool = db.writer().as_pool();
    let conv_id = create_test_session(pool).await;

    // Turn 1 is outside recent_turn_buffer = 1; Turn 2 keeps MAX(sequence) unchanged.
    append_streaming_turn(pool, conv_id, &["old-1", "old-2", "old-3"], true).await;
    append_streaming_turn(pool, conv_id, &["new-1", "new-2"], true).await;

    let (r1, r2) = tokio::join!(
        EventFolder::fold_all_settled_with_reader_and_buffer(db.reader(), db.writer(), 1),
        EventFolder::fold_all_settled_with_reader_and_buffer(db.reader(), db.writer(), 1),
    );
    let r1 = r1.expect("first concurrent fold succeeds");
    let r2 = r2.expect("second concurrent fold succeeds");
    assert_eq!(
        r1.fold_operations + r2.fold_operations,
        1,
        "stale concurrent fold plan must recompute when event count changes"
    );
}

#[tokio::test]
async fn fold_compacts_legacy_oversized_bulky_events_per_conversation_before_folding() {
    let db = DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let write_pool = db.writer().as_pool();
    let conv_id = create_test_session(write_pool).await;
    let unrelated_conv_id = create_test_session(write_pool).await;

    // Seed a settled turn with foldable assistant text chunks.
    let turn_id = append_streaming_turn(
        write_pool,
        conv_id,
        &["alpha ", "beta ", "gamma ", "delta"],
        true,
    )
    .await;

    // Insert a legacy oversized bulky tool_call_upsert row directly via SQL (bypassing
    // write-time capping) into both the target conversation and an unrelated conversation.
    let oversized_output = "x".repeat(90_000);
    let oversized_json = format!(
        r#"{{"kind":"tool_call_upsert","tool_call":{{"tool_call_id":"legacy-call","status":"completed","raw_output":"{oversized_output}"}}}}"#
    );
    let target_bulky_id = Uuid::new_v4();
    let next_seq = ConversationEventRecord::max_sequence(write_pool, conv_id)
        .await
        .expect("max sequence")
        + 1;
    sqlx::query(
        "INSERT INTO conversation_events (
            id, conversation_id, turn_id, sequence, source, event_kind, normalized_json, raw_json
         ) VALUES (?, ?, ?, ?, 'acp', 'tool_call_upsert', ?, ?)",
    )
    .bind(target_bulky_id)
    .bind(conv_id)
    .bind(turn_id)
    .bind(next_seq)
    .bind(&oversized_json)
    .bind(&oversized_json)
    .execute(write_pool)
    .await
    .expect("insert legacy oversized bulky row");

    let unrelated_bulky_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO conversation_events (
            id, conversation_id, sequence, source, event_kind, normalized_json, raw_json
         ) VALUES (?, ?, 1, 'acp', 'tool_call_upsert', ?, ?)",
    )
    .bind(unrelated_bulky_id)
    .bind(unrelated_conv_id)
    .bind(&oversized_json)
    .bind(&oversized_json)
    .execute(write_pool)
    .await
    .expect("insert unrelated oversized bulky row");

    assert!(
        conversation_has_oversized_bulky_events(db.reader().as_pool(), conv_id)
            .await
            .expect("check oversized before fold")
    );

    // Without setting DIMO_COMPACT_OVERSIZED_EVENTS=1, folding this conversation must
    // locally compact its oversized bulky events via the conversation_id index and then fold.
    let report =
        fold_conversation_on_pools(db.reader().as_pool(), db.writer().as_pool(), conv_id, 0)
            .await
            .expect("per-conversation compact + fold succeeds");
    assert_eq!(report.fold_operations, 1);
    assert!(report.bytes_reclaimed > 0);
    assert!(
        !conversation_has_oversized_bulky_events(db.reader().as_pool(), conv_id)
            .await
            .expect("check oversized after fold")
    );

    // Verify the target bulky row was capped and raw_json cleared.
    let (compacted_len, compacted_raw): (i64, Option<String>) = sqlx::query_as(
        "SELECT length(CAST(normalized_json AS BLOB)), raw_json
         FROM conversation_events WHERE id = ?",
    )
    .bind(target_bulky_id)
    .fetch_one(db.reader().as_pool())
    .await
    .expect("read compacted target bulky row");
    assert!(compacted_len as usize <= MAX_STORED_EVENT_JSON_BYTES);
    assert!(compacted_raw.is_none());

    // Verify the unrelated conversation was NOT touched (no global table scan).
    assert!(
        conversation_has_oversized_bulky_events(db.reader().as_pool(), unrelated_conv_id)
            .await
            .expect("unrelated conversation remains untouched")
    );
}

#[tokio::test]
async fn fold_skips_blob_scan_when_already_folded_and_watermarks_skip_unchanged_conversations() {
    let db = DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let write_pool = db.writer().as_pool();
    let conv_id = create_test_session(write_pool).await;

    // Seed a settled turn with a single assistant chunk (no consecutive foldable run).
    let turn_id = append_streaming_turn(write_pool, conv_id, &["single"], true).await;

    // Insert a single oversized tool_call_upsert row (not consecutive with another tool_call_upsert).
    let oversized_output = "y".repeat(90_000);
    let oversized_json = format!(
        r#"{{"kind":"tool_call_upsert","tool_call":{{"tool_call_id":"single-call","status":"completed","raw_output":"{oversized_output}"}}}}"#
    );
    let next_seq = ConversationEventRecord::max_sequence(write_pool, conv_id)
        .await
        .expect("max sequence")
        + 1;
    sqlx::query(
        "INSERT INTO conversation_events (
            id, conversation_id, turn_id, sequence, source, event_kind, normalized_json, raw_json
         ) VALUES (?, ?, ?, ?, 'acp', 'tool_call_upsert', ?, ?)",
    )
    .bind(Uuid::new_v4())
    .bind(conv_id)
    .bind(turn_id)
    .bind(next_seq)
    .bind(&oversized_json)
    .bind(&oversized_json)
    .execute(write_pool)
    .await
    .expect("insert oversized single row");

    // Because there are no consecutive foldable runs, the metadata pre-check returns early
    // without running the expensive oversized-blob scan or acquiring WritePool.
    let mut watermarks = HashMap::new();
    let first = fold_all_settled_on_pools_with_watermarks(
        db.reader().as_pool(),
        db.writer().as_pool(),
        0,
        &mut watermarks,
        None,
    )
    .await
    .expect("first watermarked sweep");
    assert_eq!(first.conversations_scanned, 1);
    assert_eq!(first.fold_operations, 0);
    assert_eq!(first.bytes_reclaimed, 0);

    // Second sweep with unchanged max_sequence must skip the conversation completely.
    let second = fold_all_settled_on_pools_with_watermarks(
        db.reader().as_pool(),
        db.writer().as_pool(),
        0,
        &mut watermarks,
        None,
    )
    .await
    .expect("second watermarked sweep");
    assert_eq!(second.conversations_scanned, 0);
}
