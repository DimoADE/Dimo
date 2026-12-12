use agents::{
    AgentId,
    acp_transcript::{self, EntryKind, TranscriptHeader, dimo_acp_transcripts_root},
    conversation::ConversationTimelineRow,
};
use db::models::conversation::CreateConversationRecord;

use super::*;

async fn seed_legacy_session(
    db: &db::DBService,
    title: &str,
    prompt: &str,
    assistant_reply: &str,
) -> Uuid {
    let writer = db.writer().as_pool();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(writer)
        .await
        .expect("disable fk for test seed");

    let conversation_id = Uuid::new_v4();
    let turn_id = Uuid::new_v4();
    let external_sid = format!("acp-backfill-{}", Uuid::new_v4().simple());
    let agent_id = AgentId::parse("codex").expect("agent id");

    ConversationRecord::create(
        writer,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some(title),
            initial_prompt: Some(prompt),
            status: None,
            executor: Some("agent"),
        },
    )
    .await
    .expect("create conversation");

    Session::update_agent_metadata(
        writer,
        conversation_id,
        Some(&external_sid),
        Some(&agent_id),
    )
    .await
    .expect("bind external session id");

    ConversationTurnRecord::create_pending(
        writer,
        turn_id,
        CreateConversationTurn {
            conversation_id,
            prompt_id: None,
            text_preview: Some(prompt),
            input_blocks_json: "[]",
        },
    )
    .await
    .expect("create turn");

    // Mark session as legacy unmigrated (`0`), simulating a pre-cutover row.
    sqlx::query("UPDATE sessions SET legacy_jsonl_migrated = 0 WHERE id = ?")
        .bind(conversation_id)
        .execute(writer)
        .await
        .expect("set legacy_jsonl_migrated = 0");

    // Ensure test transcript isolation is active before writing JSONL entries.
    let _ = crate::jsonl_history::read_existing_transcript_turns(conversation_id);
    let root = dimo_acp_transcripts_root();
    let header = TranscriptHeader::new("codex", &external_sid, "/workspace", 1_700_000_000_000);
    let _ = acp_transcript::record_header_in(&root, "codex", &header).await;
    let _ = acp_transcript::record_entry_in(
        &root,
        "codex",
        &external_sid,
        EntryKind::Prompt,
        serde_json::json!([{ "type": "text", "text": prompt }]),
    )
    .await;
    drop(acp_transcript::record_entry_in(
        &root,
        "codex",
        &external_sid,
        EntryKind::Update,
        serde_json::json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": assistant_reply }
        }),
    ));
    drop(acp_transcript::record_entry_in(
        &root,
        "codex",
        &external_sid,
        EntryKind::Update,
        serde_json::json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-legacy-1",
            "title": "Run cargo test",
            "kind": "execute",
            "status": "in_progress",
            "rawInput": { "command": "cargo test" }
        }),
    ));
    drop(acp_transcript::record_entry_in(
        &root,
        "codex",
        &external_sid,
        EntryKind::Update,
        serde_json::json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-legacy-1",
            "status": "completed",
            "content": [{ "type": "content", "content": { "type": "text", "text": "ok" } }]
        }),
    ));
    let _ = acp_transcript::record_entry_in(
        &root,
        "codex",
        &external_sid,
        EntryKind::TurnEnd,
        serde_json::json!({
            "stopReason": "end_turn",
            "durationMs": 250,
            "usage": {
                "inputTokens": 120,
                "outputTokens": 45,
                "cacheCreationInputTokens": 0,
                "cacheReadInputTokens": 0
            }
        }),
    )
    .await;

    conversation_id
}

#[tokio::test]
async fn read_only_read_pool_plus_write_pool_backfills_legacy_jsonl_once_and_indexes_fts() {
    let db = db::DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory dual-pool db");
    let conversation_id = seed_legacy_session(
        &db,
        "Legacy Backfill Test",
        "Inspect legacy quantum circuit",
        "Backfilled answer token QuartzNebula99.",
    )
    .await;

    // First call: Phase 1 reads on `query_only = ON` ReadPool (no SQLITE_READONLY!),
    // Phase 2 writes on WritePool(1) and flips `legacy_jsonl_migrated = 1`.
    let migrated = ensure_legacy_jsonl_migrated(db.reader(), db.writer(), conversation_id)
        .await
        .expect("two-phase backfill succeeds without SQLITE_READONLY");
    assert!(migrated, "first backfill should migrate session");
    assert_eq!(
        ConversationRecord::is_legacy_jsonl_migrated(db.reader().as_pool(), conversation_id)
            .await
            .expect("read migration flag"),
        Some(true)
    );

    let event_count_after_first: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_events WHERE conversation_id = ?")
            .bind(conversation_id)
            .fetch_one(db.reader().as_pool())
            .await
            .expect("count events");
    assert!(event_count_after_first >= 4);

    // Pure ReadPool `project_open` returns full user + assistant + tool blocks + stats!
    let open = ConversationProjector::project_open(db.reader().as_pool(), conversation_id, 16)
        .await
        .expect("project_open on ReadPool");
    let message_rows: Vec<_> = open
        .timeline
        .rows
        .iter()
        .filter(|r| matches!(r.row, ConversationTimelineRow::MessageTurn { .. }))
        .collect();
    assert_eq!(message_rows.len(), 2);
    match &message_rows[1].row {
        ConversationTimelineRow::MessageTurn { turn, phase, .. } => {
            assert_eq!(phase, "settled");
            let text_blocks: Vec<_> = turn
                .blocks
                .iter()
                .filter(|b| matches!(b, ContentBlock::Text { .. }))
                .collect();
            assert_eq!(
                text_blocks.len(),
                1,
                "assistant text must not duplicate after tool call"
            );
            assert!(turn.blocks.iter().any(|b| {
                matches!(b, ContentBlock::Text { text } if text.contains("QuartzNebula99"))
            }));
            assert!(turn.blocks.iter().any(|b| {
                matches!(b, ContentBlock::ToolUse { tool_name, status, .. }
                    if tool_name == "Run cargo test" && status.as_deref() == Some("completed"))
            }));
        }
        other => panic!("expected assistant MessageTurn, got {other:?}"),
    }
    assert_eq!(open.session_stats.and_then(|s| s.total_tokens), Some(165));

    // Row-level trigram FTS5 search on ReadPool finds the backfilled assistant reply!
    let mut read_conn = db.reader().acquire().await.expect("acquire read conn");
    let hits = crate::search::search_conversations(&mut read_conn, "QuartzNebula99", None, 10)
        .await
        .expect("FTS search on ReadPool");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].conversation_id, conversation_id);

    // Second call short-circuits in Phase 1 (`Ok(false)`) without duplicating events.
    let second = ensure_legacy_jsonl_migrated(db.reader(), db.writer(), conversation_id)
        .await
        .expect("second backfill call");
    assert!(!second, "already-migrated session must short-circuit");
    let event_count_after_second: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_events WHERE conversation_id = ?")
            .bind(conversation_id)
            .fetch_one(db.reader().as_pool())
            .await
            .expect("count events after second call");
    assert_eq!(event_count_after_second, event_count_after_first);
}

#[tokio::test]
async fn backfill_next_legacy_batch_drains_unmigrated_sessions() {
    let db = db::DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory dual-pool db");
    let c1 = seed_legacy_session(&db, "Batch 1", "Prompt 1", "Reply Alpha777").await;
    let c2 = seed_legacy_session(&db, "Batch 2", "Prompt 2", "Reply Bravo888").await;

    let count = backfill_next_legacy_batch(db.reader(), db.writer(), 10)
        .await
        .expect("drain batch");
    assert_eq!(count, 2);

    for cid in [c1, c2] {
        assert_eq!(
            ConversationRecord::is_legacy_jsonl_migrated(db.reader().as_pool(), cid)
                .await
                .expect("flag"),
            Some(true)
        );
    }

    let next_count = backfill_next_legacy_batch(db.reader(), db.writer(), 10)
        .await
        .expect("empty batch");
    assert_eq!(next_count, 0);
}

async fn record_transcript_round(
    root: &std::path::Path,
    agent_dir: &str,
    session_id: &str,
    prompt: &str,
    reply: &str,
) {
    let _ = acp_transcript::record_entry_in(
        root,
        agent_dir,
        session_id,
        EntryKind::Prompt,
        serde_json::json!([{ "type": "text", "text": prompt }]),
    )
    .await;
    drop(acp_transcript::record_entry_in(
        root,
        agent_dir,
        session_id,
        EntryKind::Update,
        serde_json::json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": reply }
        }),
    ));
    let _ = acp_transcript::record_entry_in(
        root,
        agent_dir,
        session_id,
        EntryKind::TurnEnd,
        serde_json::json!({ "stopReason": "end_turn" }),
    )
    .await;
}

#[tokio::test]
async fn multi_binding_claude_to_codex_backfill_preserves_prior_claude_turns_without_duplicating_codex_turn()
 {
    let db = db::DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory dual-pool db");
    let writer = db.writer().as_pool();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(writer)
        .await
        .expect("disable fk for test seed");

    let conversation_id = Uuid::new_v4();
    let claude_sid = format!("claude-legacy-{}", Uuid::new_v4().simple());
    let codex_sid = format!("codex-next-{}", Uuid::new_v4().simple());

    ConversationRecord::create(
        writer,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Claude to Codex Switch"),
            initial_prompt: Some("Claude prompt one"),
            status: None,
            executor: Some("agent"),
        },
    )
    .await
    .expect("create conversation");

    // Record historical closed Claude binding + active ready Codex binding.
    let claude_binding_id = Uuid::new_v4();
    let codex_binding_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO conversation_agent_bindings
            (id, conversation_id, agent_id, agent_type, working_dir, acp_session_id, status, created_at, updated_at)
         VALUES (?, ?, 'claude_code', 'claude_code', '/workspace', ?, 'closed', '2026-01-01T00:00:01Z', '2026-01-01T00:00:02Z')",
    )
    .bind(claude_binding_id)
    .bind(conversation_id)
    .bind(&claude_sid)
    .execute(writer)
    .await
    .expect("insert claude binding");

    sqlx::query(
        "INSERT INTO conversation_agent_bindings
            (id, conversation_id, agent_id, agent_type, working_dir, acp_session_id, status, created_at, updated_at)
         VALUES (?, ?, 'codex', 'codex', '/workspace', ?, 'ready', '2026-01-01T00:01:00Z', '2026-01-01T00:01:00Z')",
    )
    .bind(codex_binding_id)
    .bind(conversation_id)
    .bind(&codex_sid)
    .execute(writer)
    .await
    .expect("insert codex binding");

    // Session now points at Codex after switching away from Claude.
    let codex_agent = AgentId::parse("codex").expect("codex agent id");
    Session::update_agent_metadata(
        writer,
        conversation_id,
        Some(&codex_sid),
        Some(&codex_agent),
    )
    .await
    .expect("set codex session metadata");

    // Legacy Claude turns exist as stub turn rows without assistant content events,
    // while the post-switch Codex turn already wrote full SQLite events.
    let claude_turn_1 = Uuid::new_v4();
    let claude_turn_2 = Uuid::new_v4();
    let codex_turn_3 = Uuid::new_v4();
    for (tid, prompt) in [
        (claude_turn_1, "Claude prompt one"),
        (claude_turn_2, "Claude prompt two"),
        (codex_turn_3, "Codex prompt three"),
    ] {
        ConversationTurnRecord::create_pending(
            writer,
            tid,
            CreateConversationTurn {
                conversation_id,
                prompt_id: None,
                text_preview: Some(prompt),
                input_blocks_json: "[]",
            },
        )
        .await
        .expect("create turn");
    }

    // Write full SQLite events for the post-switch Codex turn (simulating `has_content_events > 0`).
    let codex_events: [(&str, ConversationEvent); 3] = [
        (
            "user",
            ConversationEvent::UserTurnCreated {
                blocks: vec![ConversationInputBlock::Text {
                    text: "Codex prompt three".to_string(),
                }],
                workflow_refs: Vec::new(),
                visibility: agents::ConversationInputVisibility::User,
                internal_event_kind: None,
            },
        ),
        (
            "acp",
            ConversationEvent::AssistantTextDelta {
                text: "Codex reply Delta333.".to_string(),
                message_id: None,
            },
        ),
        (
            "acp",
            ConversationEvent::TurnCompleted {
                stop_reason: Some("end_turn".to_string()),
            },
        ),
    ];
    for (source, event) in codex_events {
        let value = serde_json::to_value(&event).expect("serialize event");
        let kind = value
            .get("kind")
            .and_then(|v| v.as_str())
            .expect("event kind");
        let json = serde_json::to_string(&event).expect("json");
        let mut conn = db.writer().acquire().await.expect("acquire writer");
        insert_conversation_event(
            &mut conn,
            AppendConversationEvent {
                id: Uuid::new_v4(),
                conversation_id,
                turn_id: Some(codex_turn_3),
                binding_id: Some(codex_binding_id),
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
        .expect("insert codex event");
    }

    sqlx::query("UPDATE sessions SET legacy_jsonl_migrated = 0 WHERE id = ?")
        .bind(conversation_id)
        .execute(writer)
        .await
        .expect("mark unmigrated");

    // Write Claude legacy JSONL under `claude_code/` and Codex JSONL under `codex/`.
    let _ = crate::jsonl_history::read_existing_transcript_turns(conversation_id);
    let root = dimo_acp_transcripts_root();
    let claude_header =
        TranscriptHeader::new("claude_code", &claude_sid, "/workspace", 1_700_000_000_000);
    let _ = acp_transcript::record_header_in(&root, "claude_code", &claude_header).await;
    record_transcript_round(
        &root,
        "claude_code",
        &claude_sid,
        "Claude prompt one",
        "Claude reply Amber111.",
    )
    .await;
    record_transcript_round(
        &root,
        "claude_code",
        &claude_sid,
        "Claude prompt two",
        "Claude reply Cobalt222.",
    )
    .await;

    let codex_header = TranscriptHeader::new("codex", &codex_sid, "/workspace", 1_700_000_060_000);
    let _ = acp_transcript::record_header_in(&root, "codex", &codex_header).await;
    record_transcript_round(
        &root,
        "codex",
        &codex_sid,
        "Codex prompt three",
        "Codex reply Delta333.",
    )
    .await;

    let migrated = ensure_legacy_jsonl_migrated(db.reader(), db.writer(), conversation_id)
        .await
        .expect("multi-binding backfill succeeds");
    assert!(migrated);

    let open = ConversationProjector::project_open(db.reader().as_pool(), conversation_id, 32)
        .await
        .expect("project_open");
    let turns: Vec<&MessageTurn> = open
        .timeline
        .rows
        .iter()
        .filter_map(|r| match &r.row {
            ConversationTimelineRow::MessageTurn { turn, .. } => Some(turn),
            _ => None,
        })
        .collect();

    // Expect 3 user + 3 assistant message turns = 6 total, with zero duplication.
    assert_eq!(
        turns.len(),
        6,
        "expected 2 Claude rounds + 1 Codex round (6 message turns), got {}",
        turns.len()
    );
    let texts: Vec<String> = turns
        .iter()
        .map(|t| {
            t.blocks
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("")
        })
        .collect();

    assert!(
        texts.iter().any(|t| t.contains("Amber111")),
        "missing first Claude reply: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("Cobalt222")),
        "missing second Claude reply: {texts:?}"
    );
    assert_eq!(
        texts.iter().filter(|t| t.contains("Delta333")).count(),
        1,
        "post-switch Codex reply must not be duplicated: {texts:?}"
    );

    // Verify FTS search finds the migrated Claude historical reply.
    let mut read_conn = db.reader().acquire().await.expect("acquire read conn");
    let hits = crate::search::search_conversations(&mut read_conn, "Amber111", None, 10)
        .await
        .expect("FTS search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].conversation_id, conversation_id);
}

#[tokio::test]
async fn confirm_engine_handoff_migrates_legacy_claude_history_before_overwriting_session() {
    let db = db::DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory dual-pool db");
    let writer = db.writer().as_pool();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(writer)
        .await
        .expect("disable fk for test seed");

    let conversation_id = Uuid::new_v4();
    let claude_sid = format!("claude-pre-handoff-{}", Uuid::new_v4().simple());
    let claude_agent = AgentId::parse("claude_code").expect("claude agent");
    let codex_agent = AgentId::parse("codex").expect("codex agent");

    ConversationRecord::create(
        writer,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Pre-handoff Claude Session"),
            initial_prompt: Some("Explain Rust ownership"),
            status: None,
            executor: Some("agent"),
        },
    )
    .await
    .expect("create conversation");

    Session::update_agent_metadata(
        writer,
        conversation_id,
        Some(&claude_sid),
        Some(&claude_agent),
    )
    .await
    .expect("bind claude session");

    sqlx::query("UPDATE sessions SET legacy_jsonl_migrated = 0 WHERE id = ?")
        .bind(conversation_id)
        .execute(writer)
        .await
        .expect("mark unmigrated");

    let _ = crate::jsonl_history::read_existing_transcript_turns(conversation_id);
    let root = dimo_acp_transcripts_root();
    let header = TranscriptHeader::new("claude_code", &claude_sid, "/workspace", 1_700_000_000_000);
    let _ = acp_transcript::record_header_in(&root, "claude_code", &header).await;
    record_transcript_round(
        &root,
        "claude_code",
        &claude_sid,
        "Explain Rust ownership",
        "PreHandoffToken789.",
    )
    .await;

    crate::handoff::DeterministicHandoffService::confirm_engine_handoff(
        writer,
        conversation_id,
        &codex_agent,
        None,
    )
    .await
    .expect("confirm_engine_handoff succeeds");

    assert_eq!(
        ConversationRecord::is_legacy_jsonl_migrated(db.reader().as_pool(), conversation_id)
            .await
            .expect("read migration flag"),
        Some(true)
    );
    let open = ConversationProjector::project_open(db.reader().as_pool(), conversation_id, 16)
        .await
        .expect("project_open");
    let has_claude_reply = open.timeline.rows.iter().any(|r| match &r.row {
        ConversationTimelineRow::MessageTurn { turn, .. } => turn.blocks.iter().any(
            |b| matches!(b, ContentBlock::Text { text } if text.contains("PreHandoffToken789")),
        ),
        _ => false,
    });
    assert!(
        has_claude_reply,
        "Claude legacy reply must survive confirm_engine_handoff"
    );
}
