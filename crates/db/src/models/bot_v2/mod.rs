//! SQLite persistence models for Dimo Bot v2 (`bots`, `bot_items`, `bot_worker_runs`,
//! `connector_accounts`, `bot_connector_bindings`, `memory_tidy_runs`,
//! `group_spaces_v2`, `group_memberships_v2`).

pub mod bot;
pub mod connector;
pub mod group;
pub mod item;
pub mod memory_tidy;
pub mod worker_run;

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{LazyLock, Mutex as StdMutex},
};

use chrono::Utc;
use sqlx::SqlitePool;

pub use bot::{BotDb, NewBotRow, UpdateBotRow, bot_home_dir_name};
pub use connector::{
    BotConnectorBindingDb, ConnectorAccountDb, UpsertBotConnectorBindingRow,
    UpsertConnectorAccountRow,
};
pub use group::{
    GroupChatMessageV2Db, GroupChatSessionV2Db, GroupChatSessionV2Record, GroupMembershipV2Db,
    GroupSpaceV2Db, NewGroupChatMessageV2Row, NewGroupChatSessionV2Row, NewGroupSpaceV2Row,
    UpdateGroupSpaceV2Row, UpsertGroupMembershipV2Row,
};
pub use item::{BotItemDb, BotItemListFilter, NewBotItemRow, UpdateBotItemRow};
pub use memory_tidy::{CompleteMemoryTidyRunRow, MemoryTidyRunDb, NewMemoryTidyRunRow};
pub use worker_run::{BotWorkerRunDb, NewBotWorkerRunRow, UpdateBotWorkerRunRow};

const BOT_V2_MIGRATION_SQL: &str =
    include_str!("../../../migrations/20261201000000_bot_v2_core.sql");
const BOT_V2_PHASE3_MIGRATION_SQL: &str =
    include_str!("../../../migrations/20261202000000_bot_v2_phase3_parity.sql");
const BOT_V2_GROUP_SESSIONS_MIGRATION_SQL: &str =
    include_str!("../../../migrations/20261202010000_group_chat_sessions_v2.sql");

static BOT_V2_SCHEMA_DDL_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));
static VERIFIED_BOT_V2_DB_PATHS: LazyLock<StdMutex<HashSet<PathBuf>>> =
    LazyLock::new(|| StdMutex::new(HashSet::new()));

fn persistent_bot_v2_db_path(pool: &SqlitePool) -> Option<PathBuf> {
    let filename = pool.connect_options().get_filename().to_path_buf();
    let lossy = filename.to_string_lossy();
    if filename.as_os_str().is_empty() || lossy == ":memory:" || lossy.starts_with("file::memory:")
    {
        None
    } else {
        Some(filename)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BotV2DbError {
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("invalid stored value in column `{column}`: {reason}")]
    InvalidRow {
        column: &'static str,
        reason: String,
    },
    #[error("optimistic lock conflict on bot_item `{item_id}` (expected version {expected_version})")]
    OptimisticLockConflict {
        item_id: String,
        expected_version: i64,
    },
    #[error("entity not found: {0}")]
    NotFound(String),
}

pub(crate) fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

async fn has_column(pool: &SqlitePool, table: &str, column: &str) -> Result<bool, sqlx::Error> {
    let found: Option<i64> = sqlx::query_scalar(&format!(
        "SELECT 1 FROM pragma_table_info('{table}') WHERE name = ? LIMIT 1"
    ))
    .bind(column)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

async fn bot_v2_schema_is_ready(pool: &SqlitePool) -> Result<bool, sqlx::Error> {
    let table_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master
         WHERE type = 'table'
           AND name IN ('bot_worker_runs', 'group_chat_messages_v2', 'group_chat_sessions_v2')",
    )
    .fetch_one(pool)
    .await?;
    if table_count < 3 {
        return Ok(false);
    }
    Ok(has_column(pool, "bots", "avatar_json").await?
        && has_column(pool, "bots", "is_supervisor").await?
        && has_column(pool, "group_spaces_v2", "tag_hue").await?
        && has_column(pool, "group_chat_messages_v2", "session_id").await?)
}

/// Ensures the Bot v2 core tables, Phase 3 parity schema, and Group chat sessions schema
/// exist on `pool`.
///
/// Production databases already receive these tables and columns from SQLite migrations
/// (`20261201000000_bot_v2_core.sql`, `20261202000000_bot_v2_phase3_parity.sql`, and
/// `20261202010000_group_chat_sessions_v2.sql`). Once verified once per persistent DB file
/// path in this process, subsequent calls return immediately without issuing SQL queries or DDL.
/// Isolated `sqlite::memory:` test pools bypass the path cache so each in-memory DB can still
/// bootstrap cleanly.
pub async fn ensure_bot_v2_schema(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let cache_key = persistent_bot_v2_db_path(pool);
    if let Some(ref path) = cache_key {
        let guard = VERIFIED_BOT_V2_DB_PATHS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.contains(path) {
            return Ok(());
        }
    }

    if bot_v2_schema_is_ready(pool).await? {
        if let Some(path) = cache_key {
            let mut guard = VERIFIED_BOT_V2_DB_PATHS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.len() >= 128 {
                guard.clear();
            }
            guard.insert(path);
        }
        return Ok(());
    }

    let _guard = BOT_V2_SCHEMA_DDL_LOCK.lock().await;
    if bot_v2_schema_is_ready(pool).await? {
        if let Some(path) = cache_key {
            let mut guard = VERIFIED_BOT_V2_DB_PATHS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.len() >= 128 {
                guard.clear();
            }
            guard.insert(path);
        }
        return Ok(());
    }

    let has_core: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'bot_worker_runs' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    if has_core.is_none() {
        sqlx::raw_sql(BOT_V2_MIGRATION_SQL).execute(pool).await?;
    }

    let has_phase3_table: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'group_chat_messages_v2' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    if has_phase3_table.is_none()
        && !has_column(pool, "bots", "avatar_json").await?
        && !has_column(pool, "bots", "is_supervisor").await?
        && !has_column(pool, "group_spaces_v2", "tag_hue").await?
    {
        sqlx::raw_sql(BOT_V2_PHASE3_MIGRATION_SQL)
            .execute(pool)
            .await?;
    } else {
        if !has_column(pool, "bots", "avatar_json").await? {
            sqlx::query("ALTER TABLE bots ADD COLUMN avatar_json TEXT")
                .execute(pool)
                .await?;
        }
        if !has_column(pool, "bots", "is_supervisor").await? {
            sqlx::query(
                "ALTER TABLE bots ADD COLUMN is_supervisor INTEGER NOT NULL DEFAULT 0 CHECK (is_supervisor IN (0, 1))",
            )
            .execute(pool)
            .await?;
        }
        if !has_column(pool, "group_spaces_v2", "tag_hue").await? {
            sqlx::query("ALTER TABLE group_spaces_v2 ADD COLUMN tag_hue TEXT")
                .execute(pool)
                .await?;
        }
        if has_phase3_table.is_none() {
            sqlx::raw_sql(
                "CREATE TABLE IF NOT EXISTS group_chat_messages_v2 (
                     id                    TEXT PRIMARY KEY NOT NULL,
                     group_id              TEXT NOT NULL REFERENCES group_spaces_v2(id) ON DELETE CASCADE,
                     session_id            TEXT,
                     sender_name           TEXT,
                     content               TEXT NOT NULL,
                     routed_bot_ids_json   TEXT NOT NULL DEFAULT '[]',
                     dispatched_turns_json TEXT NOT NULL DEFAULT '[]',
                     created_at            TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
                 );
                 CREATE INDEX IF NOT EXISTS idx_group_chat_messages_v2_group_created
                     ON group_chat_messages_v2 (group_id, created_at ASC, id ASC);",
            )
            .execute(pool)
            .await?;
        }
    }

    let has_group_sessions: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'group_chat_sessions_v2' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    let has_msg_session_col = has_column(pool, "group_chat_messages_v2", "session_id").await?;
    if has_group_sessions.is_none() && !has_msg_session_col {
        sqlx::raw_sql(BOT_V2_GROUP_SESSIONS_MIGRATION_SQL)
            .execute(pool)
            .await?;
    } else {
        if has_group_sessions.is_none() {
            sqlx::raw_sql(
                "CREATE TABLE IF NOT EXISTS group_chat_sessions_v2 (
                     id         TEXT PRIMARY KEY NOT NULL,
                     group_id   TEXT NOT NULL REFERENCES group_spaces_v2(id) ON DELETE CASCADE,
                     name       TEXT,
                     is_primary INTEGER NOT NULL DEFAULT 0 CHECK (is_primary IN (0, 1)),
                     created_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
                     updated_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
                 );
                 CREATE INDEX IF NOT EXISTS idx_group_chat_sessions_v2_group_updated
                     ON group_chat_sessions_v2 (group_id, updated_at DESC, id ASC);",
            )
            .execute(pool)
            .await?;
        }
        if !has_msg_session_col {
            sqlx::query("ALTER TABLE group_chat_messages_v2 ADD COLUMN session_id TEXT")
                .execute(pool)
                .await?;
            sqlx::query(
                "CREATE INDEX IF NOT EXISTS idx_group_chat_messages_v2_group_session_created
                 ON group_chat_messages_v2 (group_id, session_id, created_at ASC, id ASC)",
            )
            .execute(pool)
            .await?;
        }
    }

    if let Some(path) = cache_key {
        let mut guard = VERIFIED_BOT_V2_DB_PATHS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.len() >= 128 {
            guard.clear();
        }
        guard.insert(path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use api_types::bot_v2::{
        BotItemPriority, BotItemSourceKind, BotItemStatus, BotStatus, BotWorkerStatus,
        BotWorktreeStrategy, ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind,
        ConnectorOwnerKind, GroupChatDispatchedTurn, GroupGovernanceMode, GroupMemberRole,
        MemoryTidyDiffSummary, MemoryTidyRunStatus, WhoCanAskConfig, WhoCanAskPolicy,
    };
    use serde_json::json;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;

    async fn memory_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory sqlite pool");
        ensure_bot_v2_schema(&pool)
            .await
            .expect("bot_v2 migration sql");
        pool
    }

    #[tokio::test]
    async fn bot_v2_migration_and_crud_across_all_eight_tables() {
        let pool = memory_pool().await;

        // 1. bots
        let bot = BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-1".into(),
                slug: "ops-bot".into(),
                name: "Ops Bot".into(),
                home_path: "/tmp/dimo/bots/ops-bot".into(),
                default_agent_id: Some("claude_code".into()),
                default_model: Some("claude-sonnet-4-5".into()),
                avatar_json: Some(r##"{"shape":"diamond","color":"#6366f1"}"##.into()),
                is_supervisor: true,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");
        assert_eq!(bot.slug, "ops-bot");
        assert_eq!(bot.is_supervisor, Some(true));
        assert!(bot.avatar_json.is_some());
        assert_eq!(
            BotDb::get_by_slug(&pool, "ops-bot")
                .await
                .expect("get_by_slug")
                .expect("some")
                .id,
            "bot-1"
        );
        let updated_bot = BotDb::update(
            &pool,
            "bot-1",
            UpdateBotRow {
                name: Some("Ops Bot v2".into()),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: None,
                status: Some(BotStatus::Paused),
            },
        )
        .await
        .expect("update bot");
        assert_eq!(updated_bot.name, "Ops Bot v2");
        assert_eq!(updated_bot.status, BotStatus::Paused);
        assert_eq!(updated_bot.is_supervisor, Some(true));

        // 2. group_spaces_v2 & group_memberships_v2 & group_chat_messages_v2
        let group = GroupSpaceV2Db::insert(
            &pool,
            NewGroupSpaceV2Row {
                id: "grp-1".into(),
                slug: "release-squad".into(),
                name: "Release Squad".into(),
                home_path: "/tmp/dimo/groups/release-squad".into(),
                governance_mode: GroupGovernanceMode::SupervisorLed,
                tag_hue: Some("indigo".into()),
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert group");
        assert_eq!(group.governance_mode, GroupGovernanceMode::SupervisorLed);
        assert_eq!(group.tag_hue.as_deref(), Some("indigo"));

        let chat_msg = GroupChatMessageV2Db::insert(
            &pool,
            NewGroupChatMessageV2Row {
                id: "gmsg-1".into(),
                group_id: "grp-1".into(),
                session_id: None,
                sender_name: Some("Alice".into()),
                content: "Kick off release".into(),
                routed_bot_ids: vec!["bot-1".into()],
                dispatched_turns: vec![GroupChatDispatchedTurn {
                    bot_id: "bot-1".into(),
                    conversation_id: "conv-1".into(),
                    turn_id: "turn-1".into(),
                    fallback_content: None,
                    fallback_sender_name: None,
                }],
            },
        )
        .await
        .expect("insert group chat message");
        assert_eq!(chat_msg.dispatched_turns.len(), 1);
        let listed_msgs = GroupChatMessageV2Db::list_by_group(&pool, "grp-1", None)
            .await
            .expect("list group chat messages");
        assert_eq!(listed_msgs.len(), 1);
        assert_eq!(listed_msgs[0].id, "gmsg-1");

        let primary_gs = GroupChatSessionV2Db::insert(
            &pool,
            NewGroupChatSessionV2Row {
                id: "gsess-primary".into(),
                group_id: "grp-1".into(),
                name: None,
                is_primary: true,
            },
        )
        .await
        .expect("insert primary group session");
        assert!(primary_gs.is_primary);
        let secondary_gs = GroupChatSessionV2Db::insert(
            &pool,
            NewGroupChatSessionV2Row {
                id: "gsess-2".into(),
                group_id: "grp-1".into(),
                name: Some("Release Triage".into()),
                is_primary: false,
            },
        )
        .await
        .expect("insert secondary group session");
        assert!(!secondary_gs.is_primary);
        GroupChatMessageV2Db::insert(
            &pool,
            NewGroupChatMessageV2Row {
                id: "gmsg-2".into(),
                group_id: "grp-1".into(),
                session_id: Some("gsess-2".into()),
                sender_name: Some("Bob".into()),
                content: "Check staging".into(),
                routed_bot_ids: vec!["bot-1".into()],
                dispatched_turns: Vec::new(),
            },
        )
        .await
        .expect("insert secondary session msg");
        let primary_msgs = GroupChatMessageV2Db::list_by_group_session(
            &pool,
            "grp-1",
            "gsess-primary",
            true,
            None,
        )
        .await
        .expect("list primary session msgs");
        assert_eq!(primary_msgs.len(), 1);
        assert_eq!(primary_msgs[0].id, "gmsg-1");
        let secondary_msgs = GroupChatMessageV2Db::list_by_group_session(
            &pool,
            "grp-1",
            "gsess-2",
            false,
            None,
        )
        .await
        .expect("list secondary session msgs");
        assert_eq!(secondary_msgs.len(), 1);
        assert_eq!(secondary_msgs[0].id, "gmsg-2");

        let membership = GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: "mem-1".into(),
                group_id: "grp-1".into(),
                bot_id: "bot-1".into(),
                role: GroupMemberRole::Lead,
            },
        )
        .await
        .expect("upsert membership");
        assert_eq!(membership.role, GroupMemberRole::Lead);
        assert_eq!(
            GroupMembershipV2Db::list_by_group(&pool, "grp-1")
                .await
                .expect("list_by_group")
                .len(),
            1
        );

        // 3. bot_items with optimistic locking
        let item = BotItemDb::insert(
            &pool,
            NewBotItemRow {
                id: "item-1".into(),
                bot_id: "bot-1".into(),
                group_id: Some("grp-1".into()),
                parent_item_id: None,
                title: "Investigate flaky CI".into(),
                summary: "Check failing Rust tests".into(),
                status: BotItemStatus::Open,
                priority: BotItemPriority::High,
                source_kind: BotItemSourceKind::Pulse,
                source_ref: Some("gh:pr:42".into()),
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            },
        )
        .await
        .expect("insert item");
        assert_eq!(item.version, 1);

        let updated_item = BotItemDb::update_optimistic(
            &pool,
            "item-1",
            1,
            UpdateBotItemRow {
                title: None,
                summary: Some("Dispatched worker".into()),
                status: Some(BotItemStatus::Working),
                priority: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            },
        )
        .await
        .expect("optimistic update v1 -> v2");
        assert_eq!(updated_item.version, 2);
        assert_eq!(updated_item.status, BotItemStatus::Working);

        let conflict = BotItemDb::update_optimistic(
            &pool,
            "item-1",
            1, // stale version
            UpdateBotItemRow {
                status: Some(BotItemStatus::Done),
                ..Default::default()
            },
        )
        .await
        .expect_err("stale version must fail");
        assert!(matches!(
            conflict,
            BotV2DbError::OptimisticLockConflict {
                expected_version: 1,
                ..
            }
        ));

        let group_items = BotItemDb::list_by_group(&pool, "grp-1", None)
            .await
            .expect("list_by_group");
        assert_eq!(group_items.len(), 1);

        // 4. bot_worker_runs
        let worker = BotWorkerRunDb::insert(
            &pool,
            NewBotWorkerRunRow {
                id: "wrk-1".into(),
                item_id: "item-1".into(),
                bot_id: "bot-1".into(),
                delegation_run_id: Some("del-1".into()),
                conversation_id: Some("conv-1".into()),
                role_label: Some("debugger".into()),
                target_environment_id: Some("local".into()),
                target_project_id: Some("proj-1".into()),
                worktree_strategy: BotWorktreeStrategy::NewWorktree,
                worktree_path: Some("/tmp/wt/1".into()),
                git_branch: Some("bot/fix-ci".into()),
                agent_id: "claude_code".into(),
                model_id: Some("claude-sonnet-4-5".into()),
                status: BotWorkerStatus::Preparing,
                progress_phase: Some("creating worktree".into()),
            },
        )
        .await
        .expect("insert worker");
        assert_eq!(worker.status, BotWorkerStatus::Preparing);

        let running_worker = BotWorkerRunDb::update_status(
            &pool,
            "wrk-1",
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Running,
                progress_phase: Some(Some("running cargo test".into())),
                ..Default::default()
            },
        )
        .await
        .expect("update worker status");
        assert_eq!(running_worker.status, BotWorkerStatus::Running);

        let handed_over = BotWorkerRunDb::mark_handed_over(&pool, "wrk-1")
            .await
            .expect("hand over worker");
        assert_eq!(handed_over.status, BotWorkerStatus::HandedOver);
        assert!(handed_over.handed_over_at.is_some());

        // 5. connector_accounts & bot_connector_bindings
        let account = ConnectorAccountDb::upsert(
            &pool,
            UpsertConnectorAccountRow {
                id: "acc-1".into(),
                provider: "github".into(),
                label: "Work GitHub".into(),
                vault_key: "dimo:connector:acc-1".into(),
                auth_kind: ConnectorAuthKind::Oauth,
                status: ConnectorAccountStatus::Active,
            },
        )
        .await
        .expect("upsert account");
        assert_eq!(account.provider, "github");

        let binding = BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-1".into(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-1".into(),
                binding_id: "github-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some("acc-1".into()),
                config_json: json!({ "endpoint": "https://api.github.com/mcp" }),
                allowed_tools: vec!["list_issues".into(), "get_pr".into()],
                inheritable_by_workers: true,
                who_can_ask: Some(WhoCanAskConfig {
                    policy: WhoCanAskPolicy::AllowlistWithApproval,
                    allowlist: vec!["alice".into()],
                }),
                enabled: true,
            },
        )
        .await
        .expect("upsert binding");
        assert!(binding.inheritable_by_workers);
        assert_eq!(binding.allowed_tools.len(), 2);

        // 6. memory_tidy_runs
        let tidy = MemoryTidyRunDb::insert(
            &pool,
            NewMemoryTidyRunRow {
                id: "tidy-1".into(),
                bot_id: "bot-1".into(),
                pre_hash: "sha256:pre".into(),
                undo_snapshot_path: Some("memory/undo/tidy-1.json".into()),
            },
        )
        .await
        .expect("insert tidy run");
        assert_eq!(tidy.status, MemoryTidyRunStatus::Running);

        let committed = MemoryTidyRunDb::complete(
            &pool,
            "tidy-1",
            CompleteMemoryTidyRunRow {
                status: MemoryTidyRunStatus::Committed,
                post_hash: Some("sha256:post".into()),
                loss_ratio: Some(0.12),
                diff_summary: Some(MemoryTidyDiffSummary {
                    added_count: 2,
                    updated_count: 1,
                    archived_count: 1,
                    blocked_by_readd_guard_count: 0,
                    salvaged_decisions_count: 1,
                    line_count_before: 60,
                    line_count_after: 58,
                    notes: vec!["consolidated stale facts".into()],
                }),
                error_message: None,
            },
        )
        .await
        .expect("complete tidy run");
        assert_eq!(committed.status, MemoryTidyRunStatus::Committed);
        assert_eq!(committed.diff_summary.as_ref().unwrap().added_count, 2);

        let undone = MemoryTidyRunDb::mark_undone(&pool, "tidy-1")
            .await
            .expect("undo tidy run");
        assert_eq!(undone.status, MemoryTidyRunStatus::Undone);

        // 7. CHECK constraint enforcement sanity check
        let invalid_status = sqlx::query(
            "INSERT INTO bot_items (id, bot_id, title, status) VALUES ('bad', 'bot-1', 'x', 'invalid_status')",
        )
        .execute(&pool)
        .await;
        assert!(
            invalid_status.is_err(),
            "CHECK constraint on bot_items.status must reject invalid values"
        );

        let invalid_worker = sqlx::query(
            "INSERT INTO bot_worker_runs (id, item_id, bot_id, agent_id, worktree_strategy) \
             VALUES ('bad-w', 'item-1', 'bot-1', 'claude_code', 'invalid_strategy')",
        )
        .execute(&pool)
        .await;
        assert!(
            invalid_worker.is_err(),
            "CHECK constraint on bot_worker_runs.worktree_strategy must reject invalid values"
        );
    }

    #[tokio::test]
    async fn ensure_bot_v2_schema_caches_verified_persistent_db_path() {
        let db_path = std::env::temp_dir().join(format!(
            "dimo-bot-v2-schema-cache-{}.sqlite",
            uuid::Uuid::new_v4().simple()
        ));
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("file sqlite pool");

        ensure_bot_v2_schema(&pool)
            .await
            .expect("first ensure_bot_v2_schema");
        assert!(
            VERIFIED_BOT_V2_DB_PATHS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&db_path),
            "persistent DB path must be cached after first verification"
        );
        // Second call hits the fast in-memory cache with zero SQL queries or DDL.
        ensure_bot_v2_schema(&pool)
            .await
            .expect("cached ensure_bot_v2_schema");

        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
    }
}
