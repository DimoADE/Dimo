use std::sync::Arc;

use agents::conversation::{
    ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole,
};
use db::{
    DBService,
    models::{
        conversation::DbConversationSummary,
        conversation_timeline_row::ConversationTimelineRowRecord,
    },
};
use uuid::Uuid;

use super::*;

async fn seed_workspace_and_session(
    db: &DBService,
    temp_dir: &std::path::Path,
    project_name: &str,
    session_title: &str,
) -> (Uuid, Uuid) {
    let project_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let ws_id = Uuid::new_v4();
    let conv_id = Uuid::new_v4();
    sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?1, ?2, ?3, 0)")
        .bind(project_id)
        .bind(project_name)
        .bind(
            temp_dir
                .join(project_name)
                .to_string_lossy()
                .to_string(),
        )
        .execute(db.write_pool())
        .await
        .expect("insert project");
    sqlx::query("INSERT INTO tasks (id, project_id, title, status) VALUES (?1, ?2, 'Task', 'todo')")
        .bind(task_id)
        .bind(project_id)
        .execute(db.write_pool())
        .await
        .expect("insert task");
    sqlx::query(
        "INSERT INTO workspaces (id, project_id, task_id, branch, use_worktree)
         VALUES (?1, ?2, ?3, 'main', 0)",
    )
    .bind(ws_id)
    .bind(project_id)
    .bind(task_id)
    .execute(db.write_pool())
    .await
    .expect("insert workspace");
    sqlx::query(
        "INSERT INTO sessions (id, workspace_id, name, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'todo', datetime('now'), datetime('now'))",
    )
    .bind(conv_id)
    .bind(ws_id)
    .bind(session_title)
    .execute(db.write_pool())
    .await
    .expect("insert session");
    (ws_id, conv_id)
}

async fn add_session_in_workspace(db: &DBService, ws_id: Uuid, session_title: &str) -> Uuid {
    let conv_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO sessions (id, workspace_id, name, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'todo', datetime('now'), datetime('now'))",
    )
    .bind(conv_id)
    .bind(ws_id)
    .bind(session_title)
    .execute(db.write_pool())
    .await
    .expect("insert session");
    conv_id
}

fn make_timeline_row(row_id: &str, text: &str) -> TimelineRow {
    TimelineRow {
        row_id: row_id.to_string(),
        revision: 1,
        row: ConversationTimelineRow::MessageTurn {
            turn: MessageTurn {
                id: row_id.to_string(),
                role: TurnRole::Assistant,
                timestamp: chrono::Utc::now(),
                blocks: vec![ContentBlock::Text {
                    text: text.to_string(),
                }],
                usage: None,
                duration_ms: None,
                model: None,
                completed_at: None,
                agent_message_id: None,
            },
            phase: "completed".to_string(),
            fork_point_status: None,
        },
    }
}

async fn wait_for_idle_sidecar(sidecar: &Arc<SearchSidecar>) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while sidecar.is_rebuilding() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    sidecar.flush().await;
}

#[tokio::test]
async fn concurrent_sidecar_for_main_db_returns_single_shared_instance() {
    let temp = tempfile::tempdir().expect("tempdir");
    let db = DBService::new_at(temp.path())
        .await
        .expect("open disk DBService");
    let main_db_path = temp.path().join("db.sqlite");

    let mut handles = Vec::new();
    for _ in 0..16 {
        let path = main_db_path.clone();
        handles.push(tokio::spawn(async move { sidecar_for_main_db(&path).await }));
    }

    let mut results = Vec::new();
    for handle in handles {
        results.push(
            handle
                .await
                .expect("join sidecar open")
                .expect("sidecar opened"),
        );
    }

    let first = &results[0];
    for other in &results[1..] {
        assert!(
            Arc::ptr_eq(first, other),
            "concurrent sidecar_for_main_db opens must return the exact same Arc<SearchSidecar>"
        );
    }

    wait_for_idle_sidecar(first).await;
    close_sidecar_for_dir(temp.path()).await;
    db.close_reader().await;
    db.write_pool().close().await;
}

#[tokio::test]
async fn unready_sidecar_with_partial_rows_falls_back_to_main_db_for_historical_hits() {
    let temp = tempfile::tempdir().expect("tempdir");
    let db = DBService::new_at(temp.path())
        .await
        .expect("open disk DBService");
    let main_db_path = temp.path().join("db.sqlite");

    let (ws_id, historical_conv) =
        seed_workspace_and_session(&db, temp.path(), "ProjHist", "Historical Session").await;
    let recent_conv = add_session_in_workspace(&db, ws_id, "Recent Session").await;

    let hist_row = make_timeline_row("turn-1:assistant", "SharedMarkerXYZ historical hit");
    let recent_row = make_timeline_row("turn-1:assistant", "SharedMarkerXYZ recent hit");
    {
        let mut wconn = db.writer().acquire().await.expect("writer");
        ConversationTimelineRowRecord::upsert_row_on_conn(
            &mut wconn,
            historical_conv,
            Some(1),
            &hist_row.row_id,
            1,
            &serde_json::to_string(&hist_row).unwrap(),
        )
        .await
        .expect("insert hist timeline");
        ConversationTimelineRowRecord::upsert_row_on_conn(
            &mut wconn,
            recent_conv,
            Some(1),
            &recent_row.row_id,
            1,
            &serde_json::to_string(&recent_row).unwrap(),
        )
        .await
        .expect("insert recent timeline");
    }

    // Open sidecar, wait for initial rebuild, then simulate an unready sidecar that has
    // only 1 newly enqueued row (META_READY_KEY != '1').
    let sidecar = sidecar_for_main_db(&main_db_path)
        .await
        .expect("sidecar opened");
    wait_for_idle_sidecar(&sidecar).await;

    // Clear ready flag and delete historical row from sidecar while keeping recent row.
    {
        let sidecar_path = sidecar.sidecar_path().to_path_buf();
        let direct_pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&sidecar_path))
            .await
            .expect("open direct sidecar");
        sqlx::query("DELETE FROM search_index_meta")
            .execute(&direct_pool)
            .await
            .expect("clear ready key");
        direct_pool.close().await;
    }
    sidecar.enqueue_delete_conversation(historical_conv);
    sidecar.flush().await;

    assert!(
        !sidecar.is_populated().await,
        "sidecar without META_READY_KEY == '1' must NOT report populated even when conversation_fts_rowids is non-empty"
    );

    // Search must fall back to main DB and return BOTH historical and recent hits!
    {
        let mut rconn = db.reader().acquire().await.expect("reader");
        let hits = search_conversations(&mut rconn, "SharedMarkerXYZ", Some(ws_id), 10)
            .await
            .expect("search fallback");
        let ids: std::collections::HashSet<Uuid> =
            hits.into_iter().map(|h| h.conversation_id).collect();
        assert!(
            ids.contains(&historical_conv),
            "historical hit must not be hidden while sidecar is unready"
        );
        assert!(ids.contains(&recent_conv));
    }

    wait_for_idle_sidecar(&sidecar).await;
    close_sidecar_for_dir(temp.path()).await;
    db.close_reader().await;
    db.write_pool().close().await;
}

#[tokio::test]
async fn sidecar_deduplicates_noisy_conversations_preserves_workspace_hits_and_prunes_soft_deletes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let db = DBService::new_at(temp.path())
        .await
        .expect("open disk DBService");
    let main_db_path = temp.path().join("db.sqlite");

    let (ws_other, noisy_conv) =
        seed_workspace_and_session(&db, temp.path(), "ProjNoisy", "Noisy Conversation").await;
    let (ws_active, active_conv) =
        seed_workspace_and_session(&db, temp.path(), "ProjActive", "Active Conversation").await;

    // Seed 35 matching rows in one noisy conversation + 25 extra matching conversations in ws_other
    // (also tests batched rebuild across > 25 conversations!).
    let mut other_convs = Vec::with_capacity(25);
    for idx in 0..25 {
        other_convs.push(add_session_in_workspace(&db, ws_other, &format!("Other {idx}")).await);
    }

    let mut wconn = db.writer().acquire().await.expect("writer");
    for idx in 0..35 {
        let row = make_timeline_row(
            &format!("noisy-turn-{idx}:assistant"),
            &format!("OmegaParityNeedle77 noisy occurrence {idx}"),
        );
        ConversationTimelineRowRecord::upsert_row_on_conn(
            &mut wconn,
            noisy_conv,
            Some(idx + 1),
            &row.row_id,
            1,
            &serde_json::to_string(&row).unwrap(),
        )
        .await
        .expect("insert noisy row");
    }
    for (idx, other_conv) in other_convs.into_iter().enumerate() {
        let row = make_timeline_row(
            "turn-1:assistant",
            &format!("OmegaParityNeedle77 other workspace conv {idx}"),
        );
        ConversationTimelineRowRecord::upsert_row_on_conn(
            &mut wconn,
            other_conv,
            Some(1),
            &row.row_id,
            1,
            &serde_json::to_string(&row).unwrap(),
        )
        .await
        .expect("insert other row");
    }
    let active_row = make_timeline_row("turn-1:assistant", "OmegaParityNeedle77 active target");
    ConversationTimelineRowRecord::upsert_row_on_conn(
        &mut wconn,
        active_conv,
        Some(1),
        &active_row.row_id,
        1,
        &serde_json::to_string(&active_row).unwrap(),
    )
    .await
    .expect("insert active row");
    drop(wconn);

    // Open sidecar and run batched rebuild from main ReadPool.
    let sidecar = sidecar_for_main_db(&main_db_path)
        .await
        .expect("sidecar opened");
    wait_for_idle_sidecar(&sidecar).await;
    let rebuilt = sidecar
        .rebuild_from_main_pool(db.read_pool())
        .await
        .expect("batched rebuild");
    assert_eq!(rebuilt, 27);
    assert!(sidecar.is_populated().await);

    // Active workspace search must NOT be crowded out by the 35 noisy rows or 25 other-workspace convs.
    {
        let mut rconn = db.reader().acquire().await.expect("reader");
        let hits = search_conversations(&mut rconn, "OmegaParityNeedle77", Some(ws_active), 5)
            .await
            .expect("workspace-filtered sidecar search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].conversation_id, active_conv);
        assert!(hits[0].snippet.contains("[OmegaParityNeedle77]"));
    }

    // Soft-deleting `active_conv` via DbConversationSummary must enqueue DeleteConversation on the sidecar!
    DbConversationSummary::soft_delete(db.write_pool(), active_conv)
        .await
        .expect("soft delete active_conv");
    sidecar.flush().await;

    let remaining_ids = sidecar::sidecar_indexed_conversation_ids(&sidecar).await;
    assert!(
        !remaining_ids.contains(&active_conv.simple().to_string()),
        "soft-deleting a conversation must prune it from conversation-search.sqlite"
    );

    // Cached write-path inside BEGIN IMMEDIATE transaction must enqueue cleanly without touching main FTS.
    let tx_conv = add_session_in_workspace(&db, ws_active, "Inside Begin Immediate").await;
    {
        let mut tx = db::begin_immediate_tx(db.write_pool())
            .await
            .expect("begin immediate");
        upsert_fts_row_on_conn(
            &mut tx,
            tx_conv,
            "turn-1:assistant",
            "assistant",
            "CachedTxWriteNeedle88 first row",
        )
        .await
        .expect("first cached upsert inside tx");
        upsert_fts_row_on_conn(
            &mut tx,
            tx_conv,
            "turn-2:assistant",
            "assistant",
            "CachedTxWriteNeedle88 second row",
        )
        .await
        .expect("second cached upsert inside tx");
        tx.commit().await.expect("commit tx");
    }
    sidecar.flush().await;

    {
        let mut rconn = db.reader().acquire().await.expect("reader");
        let tx_hits = search_conversations(&mut rconn, "CachedTxWriteNeedle88", Some(ws_active), 5)
            .await
            .expect("search cached tx write");
        assert_eq!(tx_hits.len(), 1);
        assert_eq!(tx_hits[0].conversation_id, tx_conv);
    }

    close_sidecar_for_dir(temp.path()).await;
    db.close_reader().await;
    db.write_pool().close().await;
}

mod integration_tests {
    use std::str::FromStr;

    use db::models::conversation::{
        ConversationRecord, CreateConversationRecord, DbConversationSummary,
    };
    use sqlx::{
        SqlitePool,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    };

    use super::*;

    async fn pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    async fn seed(pool: &SqlitePool, workspace_id: Uuid, title: Option<&str>) -> Uuid {
        let id = Uuid::new_v4();
        ConversationRecord::create(
            pool,
            id,
            CreateConversationRecord {
                workspace_id,
                task_id: None,
                title,
                initial_prompt: None,
                status: None,
                executor: Some("agent"),
            },
        )
        .await
        .unwrap();
        id
    }

    #[tokio::test]
    async fn title_and_row_level_fts_search_with_soft_delete_cleanup() {
        let pool = pool().await;
        let ws = Uuid::new_v4();
        let conv = seed(&pool, ws, Some("修复登录页面")).await;
        let other = seed(&pool, ws, Some("其他事项")).await;
        let mut conn = pool.acquire().await.unwrap();

        upsert_fts_row_on_conn(
            &mut conn,
            other,
            "turn-1:assistant",
            "assistant",
            "定位到空指针异常原因",
        )
        .await
        .unwrap();

        let hits = search_conversations(&mut conn, "修复登录", None, 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].conversation_id, conv);
        assert_eq!(hits[0].title.as_deref(), Some("修复登录页面"));
        assert!(!hits[0].snippet.is_empty());

        assert!(
            search_conversations(&mut conn, "修复登录", Some(Uuid::new_v4()), 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            search_conversations(&mut conn, "修复登录", Some(ws), 10)
                .await
                .unwrap()
                .len(),
            1
        );

        // Row-level trigram FTS hit (>= 3 chars)
        let body_hits = search_conversations(&mut conn, "空指针", None, 10)
            .await
            .unwrap();
        assert_eq!(body_hits.len(), 1);
        assert_eq!(body_hits[0].conversation_id, other);
        assert!(body_hits[0].snippet.contains("[空指针]"));

        // Short CJK query (< 3 chars) fallback hit
        let short_hits = search_conversations(&mut conn, "定位", None, 10)
            .await
            .unwrap();
        assert_eq!(short_hits.len(), 1);
        assert_eq!(short_hits[0].conversation_id, other);

        // Soft-deleting the timeline row deletes its FTS entry in O(1)
        delete_fts_row_on_conn(&mut conn, other, "turn-1:assistant")
            .await
            .unwrap();
        assert!(
            search_conversations(&mut conn, "空指针", None, 10)
                .await
                .unwrap()
                .is_empty()
        );

        assert!(
            search_conversations(&mut conn, "不存在词组xyz", None, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn title_search_is_one_row_and_hides_deleted() {
        let pool = pool().await;
        let conv = seed(&pool, Uuid::new_v4(), Some("hello world")).await;
        let mut conn = pool.acquire().await.unwrap();
        let hits = search_conversations(&mut conn, "hello", None, 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        drop(conn);

        DbConversationSummary::set_title(&pool, conv, "hello brave world")
            .await
            .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        let hits = search_conversations(&mut conn, "hello", None, 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        drop(conn);

        DbConversationSummary::soft_delete(&pool, conv)
            .await
            .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        assert!(
            search_conversations(&mut conn, "hello", None, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn highlight_short_excerpt_handles_case_expansion_without_panic() {
        let excerpt = highlight_short_excerpt("İstanbul Ⱥbc ẞ K xy", "xy");
        assert!(excerpt.contains("[xy]"));

        let turkish = highlight_short_excerpt("İstanbul test", "i");
        assert!(turkish.contains("[İ]"));
    }

    #[test]
    fn tool_output_noise_filter_skips_oversized_base64_and_binary_while_keeping_summaries() {
        use agents::conversation::{
            ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole,
        };

        let oversized_stdout = "x".repeat(MAX_INDEXED_TOOL_OUTPUT_BYTES + 128);
        let base64_blob = format!("data:image/png;base64,{}", "A".repeat(512));
        let binary_blob = "hdr\0\x01\x02\x03\x04\x05\x06\x07binary".to_string();

        assert!(is_noisy_tool_blob(&oversized_stdout));
        assert!(is_noisy_tool_blob(&base64_blob));
        assert!(is_noisy_tool_blob(&binary_blob));
        assert!(!is_noisy_tool_blob("cargo test passed: 42 ok"));

        let row = TimelineRow {
            row_id: "turn-1:assistant".to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: "turn-1:assistant".to_string(),
                    role: TurnRole::Assistant,
                    timestamp: chrono::Utc::now(),
                    blocks: vec![
                        ContentBlock::Text {
                            text: format!(
                                "Assistant summary with inline image {base64_blob} preserved."
                            ),
                        },
                        ContentBlock::ToolUse {
                            tool_use_id: Some("call-1".to_string()),
                            tool_name: "run_shell_command".to_string(),
                            status: Some("completed".to_string()),
                            kind: Some("execute".to_string()),
                            input_preview: Some("cargo test -p conversations".to_string()),
                            meta: None,
                            images: Vec::new(),
                            started_at: None,
                            ended_at: None,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: Some("call-1".to_string()),
                            output_preview: Some(oversized_stdout.clone()),
                            is_error: false,
                            agent_stats: None,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: Some("call-2".to_string()),
                            output_preview: Some("compact summary: 12 tests passed".to_string()),
                            is_error: false,
                            agent_stats: None,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: Some("call-3".to_string()),
                            output_preview: Some(binary_blob),
                            is_error: false,
                            agent_stats: None,
                        },
                    ],
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: None,
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };

        let (role, extracted) =
            extract_row_searchable_text(&row).expect("searchable text extracted");
        assert_eq!(role, "assistant");
        assert!(extracted.contains("Assistant summary"));
        assert!(extracted.contains("run_shell_command"));
        assert!(extracted.contains("cargo test -p conversations"));
        assert!(extracted.contains("compact summary: 12 tests passed"));
        assert!(!extracted.contains(";base64,"));
        assert!(!extracted.contains(&oversized_stdout));
        assert!(!extracted.contains("binary"));
    }

    #[tokio::test]
    async fn conversation_search_sqlite_corruption_auto_heals_and_rebuilds_from_main_db() {
        use agents::conversation::{
            ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole,
        };
        use db::{
            DBService, models::conversation_timeline_row::ConversationTimelineRowRecord,
        };

        let temp = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(temp.path())
            .await
            .expect("open disk DBService");

        let project_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let ws_id = Uuid::new_v4();
        let conv_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO projects (id, name, root_path, hidden) VALUES (?1, 'SearchProj', ?2, 0)",
        )
        .bind(project_id)
        .bind(temp.path().to_string_lossy().to_string())
        .execute(db.write_pool())
        .await
        .expect("insert project");
        sqlx::query(
            "INSERT INTO tasks (id, project_id, title, status) VALUES (?1, ?2, 'SearchTask', 'todo')",
        )
        .bind(task_id)
        .bind(project_id)
        .execute(db.write_pool())
        .await
        .expect("insert task");
        sqlx::query(
            "INSERT INTO workspaces (id, project_id, task_id, branch, use_worktree) VALUES (?1, ?2, ?3, 'main', 0)",
        )
        .bind(ws_id)
        .bind(project_id)
        .bind(task_id)
        .execute(db.write_pool())
        .await
        .expect("insert workspace");
        sqlx::query(
            "INSERT INTO sessions (id, workspace_id, name, status, created_at, updated_at)
             VALUES (?1, ?2, 'Sidecar Recovery Session', 'todo', datetime('now'), datetime('now'))",
        )
        .bind(conv_id)
        .bind(ws_id)
        .execute(db.write_pool())
        .await
        .expect("insert session");

        let timeline_row = TimelineRow {
            row_id: "turn-1:assistant".to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: "turn-1:assistant".to_string(),
                    role: TurnRole::Assistant,
                    timestamp: chrono::Utc::now(),
                    blocks: vec![ContentBlock::Text {
                        text: "Unique recovery needle: HeliosNebula99 verified".to_string(),
                    }],
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: None,
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        let row_json = serde_json::to_string(&timeline_row).expect("serialize timeline row");
        {
            let mut wconn = db.writer().acquire().await.expect("writer conn");
            ConversationTimelineRowRecord::upsert_row_on_conn(
                &mut wconn,
                conv_id,
                Some(1),
                &timeline_row.row_id,
                1,
                &row_json,
            )
            .await
            .expect("insert timeline row");
            upsert_fts_from_timeline_row_on_conn(&mut wconn, conv_id, &timeline_row)
                .await
                .expect("enqueue sidecar index");
        }

        // Verify sidecar file exists beside db.sqlite and returns accurate hits.
        let sidecar_path = temp.path().join(SEARCH_SIDECAR_FILENAME);
        let main_db_path = temp.path().join("db.sqlite");
        let sidecar = sidecar_for_main_db(&main_db_path)
            .await
            .expect("sidecar opened");
        sidecar.flush().await;
        assert!(
            sidecar_path.exists(),
            "conversation-search.sqlite must be created beside db.sqlite"
        );

        // Confirm main db.sqlite's `conversation_fts` was NOT written during the transaction.
        let main_fts_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM conversation_fts")
                .fetch_one(db.read_pool())
                .await
                .expect("count main fts");
        assert_eq!(
            main_fts_count, 0,
            "file-backed FTS writes must bypass main db.sqlite write transaction"
        );

        {
            let mut rconn = db.reader().acquire().await.expect("reader conn");
            let initial_hits = search_conversations(&mut rconn, "HeliosNebula99", None, 10)
                .await
                .expect("initial sidecar search");
            assert_eq!(initial_hits.len(), 1);
            assert_eq!(initial_hits[0].conversation_id, conv_id);
            assert!(
                initial_hits[0].snippet.contains("[HeliosNebula99]"),
                "expected highlighted snippet, got: {}",
                initial_hits[0].snippet
            );
        }

        // Wait briefly if initial startup rebuild is in flight, then record its count.
        let init_wait = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while sidecar.is_rebuilding() && tokio::time::Instant::now() < init_wait {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let rebuilds_before_corrupt = sidecar.rebuild_count();

        // Release Windows handles on the sidecar pool, then corrupt conversation-search.sqlite header bytes!
        sidecar.close_pool().await;
        std::fs::write(
            &sidecar_path,
            b"CORRUPT_HEADER_BYTES_NOT_A_SQLITE_DATABASE_FILE_0123456789",
        )
        .expect("corrupt conversation-search.sqlite header");

        // Main conversation writes must continue succeeding without error even while sidecar is corrupt.
        let extra_conv = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO sessions (id, workspace_id, name, status, created_at, updated_at)
             VALUES (?1, ?2, 'Post-Corrupt Write Session', 'todo', datetime('now'), datetime('now'))",
        )
        .bind(extra_conv)
        .bind(ws_id)
        .execute(db.write_pool())
        .await
        .expect("main DB writes must never fail when search sidecar is corrupt");

        // Searching triggers automatic corruption detection + self-healing rebuild from main db.sqlite
        // AND still returns the accurate hit immediately via main DB fallback.
        {
            let mut rconn = db.reader().acquire().await.expect("reader conn");
            let immediate_hits = search_conversations(&mut rconn, "HeliosNebula99", None, 10)
                .await
                .expect("search must succeed while recovering corrupt sidecar");
            assert_eq!(immediate_hits.len(), 1);
            assert_eq!(immediate_hits[0].conversation_id, conv_id);
        }

        // Wait for background rebuild from main db.sqlite to complete.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while sidecar.rebuild_count() <= rebuilds_before_corrupt {
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected background rebuild of conversation-search.sqlite to finish"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        // Subsequent search hits come straight from the healed, rebuilt conversation-search.sqlite!
        {
            let mut rconn = db.reader().acquire().await.expect("reader conn");
            let healed_hits = search_conversations(&mut rconn, "HeliosNebula99", None, 10)
                .await
                .expect("search on healed sidecar");
            assert_eq!(healed_hits.len(), 1);
            assert_eq!(healed_hits[0].conversation_id, conv_id);
            assert!(
                healed_hits[0].snippet.contains("[HeliosNebula99]"),
                "healed sidecar must serve FTS5 highlighted snippet, got: {}",
                healed_hits[0].snippet
            );
        }

        close_sidecar_for_dir(temp.path()).await;
        db.close_reader().await;
        db.write_pool().close().await;
    }

    #[tokio::test]
    async fn project_scope_searches_all_workspaces_in_project_and_excludes_other_projects() {
        let temp = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(temp.path())
            .await
            .expect("open db");

        let project_a = Uuid::new_v4();
        let project_b = Uuid::new_v4();
        for (pid, name) in [(project_a, "alpha"), (project_b, "beta")] {
            sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?1, ?2, ?3, 0)")
                .bind(pid)
                .bind(name)
                .bind(temp.path().join(name).to_string_lossy().to_string())
                .execute(db.write_pool())
                .await
                .expect("insert project");
        }

        let ws_a1 = Uuid::new_v4();
        let ws_a2 = Uuid::new_v4();
        let ws_b1 = Uuid::new_v4();
        for (ws_id, pid, branch) in [
            (ws_a1, project_a, "main"),
            (ws_a2, project_a, "feat/cli"),
            (ws_b1, project_b, "main"),
        ] {
            let task_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO tasks (id, project_id, title, status) VALUES (?1, ?2, 'Task', 'todo')",
            )
            .bind(task_id)
            .bind(pid)
            .execute(db.write_pool())
            .await
            .expect("insert task");
            sqlx::query(
                "INSERT INTO workspaces (id, project_id, task_id, branch, use_worktree)
                 VALUES (?1, ?2, ?3, ?4, 0)",
            )
            .bind(ws_id)
            .bind(pid)
            .bind(task_id)
            .bind(branch)
            .execute(db.write_pool())
            .await
            .expect("insert workspace");
        }

        let conv_a1 = add_session_in_workspace(&db, ws_a1, "host_bin title match").await;
        let conv_a2 = add_session_in_workspace(&db, ws_a2, "Other title").await;
        let conv_b1 = add_session_in_workspace(&db, ws_b1, "host_bin in beta").await;

        let row_a2 = make_timeline_row("r1", "Investigating host_bin resolution in second worktree");
        let row_b1 = make_timeline_row("r2", "host_bin mention in project beta");
        let mut wconn = db.write_pool().acquire().await.expect("write conn");
        ConversationTimelineRowRecord::upsert_row_on_conn(
            &mut wconn,
            conv_a2,
            Some(1),
            &row_a2.row_id,
            1,
            &serde_json::to_string(&row_a2).unwrap(),
        )
        .await
        .expect("insert timeline row_a2");
        ConversationTimelineRowRecord::upsert_row_on_conn(
            &mut wconn,
            conv_b1,
            Some(1),
            &row_b1.row_id,
            1,
            &serde_json::to_string(&row_b1).unwrap(),
        )
        .await
        .expect("insert timeline row_b1");
        upsert_fts_from_timeline_row_on_conn(&mut wconn, conv_a2, &row_a2)
            .await
            .expect("index conv_a2");
        upsert_fts_from_timeline_row_on_conn(&mut wconn, conv_b1, &row_b1)
            .await
            .expect("index conv_b1");
        drop(wconn);

        let sidecar = sidecar_for_main_db(&temp.path().join("db.sqlite"))
            .await
            .expect("sidecar");
        sidecar.flush().await;
        sidecar.mark_ready().await;

        let mut rconn = db.reader().acquire().await.expect("reader conn");
        let project_a_hits = search_conversations_scoped_with_offset(
            &mut rconn,
            "host_bin",
            SearchScope::Project(project_a),
            20,
            0,
        )
        .await
        .expect("search project_a");
        let ids: HashSet<Uuid> = project_a_hits.iter().map(|h| h.conversation_id).collect();
        assert!(ids.contains(&conv_a1), "expected title hit in ws_a1");
        assert!(ids.contains(&conv_a2), "expected body hit in ws_a2");
        assert!(!ids.contains(&conv_b1), "must exclude project_b hits");
        assert_eq!(ids.len(), 2);

        let ws_a2_hits = search_conversations_scoped_with_offset(
            &mut rconn,
            "host_bin",
            SearchScope::Workspace(ws_a2),
            20,
            0,
        )
        .await
        .expect("search ws_a2");
        assert_eq!(ws_a2_hits.len(), 1);
        assert_eq!(ws_a2_hits[0].conversation_id, conv_a2);
        drop(rconn);

        close_sidecar_for_dir(temp.path()).await;
        db.close_reader().await;
        db.write_pool().close().await;
    }
}
