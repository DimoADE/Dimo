//! SQLite CRUD operations for the `memory_tidy_runs` audit & undo ledger.

use std::str::FromStr;

use api_types::bot_v2::{MemoryTidyDiffSummary, MemoryTidyRunRecord, MemoryTidyRunStatus};
use sqlx::{FromRow, SqlitePool};

use super::{BotV2DbError, now_rfc3339};

#[derive(Debug, Clone)]
pub struct NewMemoryTidyRunRow {
    pub id: String,
    pub bot_id: String,
    pub pre_hash: String,
    pub undo_snapshot_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CompleteMemoryTidyRunRow {
    pub status: MemoryTidyRunStatus,
    pub post_hash: Option<String>,
    pub loss_ratio: Option<f64>,
    pub diff_summary: Option<MemoryTidyDiffSummary>,
    pub error_message: Option<String>,
}

#[derive(Debug, FromRow)]
struct MemoryTidyRunSqlRow {
    id: String,
    bot_id: String,
    status: String,
    pre_hash: String,
    post_hash: Option<String>,
    loss_ratio: Option<f64>,
    diff_summary_json: Option<String>,
    undo_snapshot_path: Option<String>,
    error_message: Option<String>,
    created_at: String,
    finished_at: Option<String>,
}

impl TryFrom<MemoryTidyRunSqlRow> for MemoryTidyRunRecord {
    type Error = BotV2DbError;

    fn try_from(row: MemoryTidyRunSqlRow) -> Result<Self, Self::Error> {
        let status = MemoryTidyRunStatus::from_str(&row.status).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "memory_tidy_runs.status",
                reason,
            }
        })?;
        let diff_summary = row
            .diff_summary_json
            .map(|raw| {
                serde_json::from_str(&raw).map_err(|error| BotV2DbError::InvalidRow {
                    column: "memory_tidy_runs.diff_summary_json",
                    reason: error.to_string(),
                })
            })
            .transpose()?;

        Ok(Self {
            id: row.id,
            bot_id: row.bot_id,
            status,
            pre_hash: row.pre_hash,
            post_hash: row.post_hash,
            loss_ratio: row.loss_ratio,
            diff_summary,
            undo_snapshot_path: row.undo_snapshot_path,
            error_message: row.error_message,
            created_at: row.created_at,
            finished_at: row.finished_at,
        })
    }
}

const SELECT_TIDY_COLS: &str = "id, bot_id, status, pre_hash, post_hash, loss_ratio, \
    diff_summary_json, undo_snapshot_path, error_message, created_at, finished_at";

pub struct MemoryTidyRunDb;

impl MemoryTidyRunDb {
    pub async fn insert(
        pool: &SqlitePool,
        input: NewMemoryTidyRunRow,
    ) -> Result<MemoryTidyRunRecord, BotV2DbError> {
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO memory_tidy_runs (id, bot_id, status, pre_hash, undo_snapshot_path, created_at)
             VALUES (?, ?, 'running', ?, ?, ?)",
        )
        .bind(&input.id)
        .bind(&input.bot_id)
        .bind(&input.pre_hash)
        .bind(&input.undo_snapshot_path)
        .bind(&now)
        .execute(pool)
        .await?;

        Self::get_by_id(pool, &input.id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("memory_tidy_run `{}`", input.id)))
    }

    pub async fn get_by_id(
        pool: &SqlitePool,
        id: &str,
    ) -> Result<Option<MemoryTidyRunRecord>, BotV2DbError> {
        let sql = format!("SELECT {SELECT_TIDY_COLS} FROM memory_tidy_runs WHERE id = ?");
        let row = sqlx::query_as::<_, MemoryTidyRunSqlRow>(&sql)
            .bind(id)
            .fetch_optional(pool)
            .await?;
        row.map(MemoryTidyRunRecord::try_from).transpose()
    }

    pub async fn list_by_bot(
        pool: &SqlitePool,
        bot_id: &str,
        limit: i64,
    ) -> Result<Vec<MemoryTidyRunRecord>, BotV2DbError> {
        let limit = limit.clamp(1, 200);
        let sql = format!(
            "SELECT {SELECT_TIDY_COLS} FROM memory_tidy_runs
             WHERE bot_id = ? ORDER BY created_at DESC, id ASC LIMIT ?"
        );
        let rows = sqlx::query_as::<_, MemoryTidyRunSqlRow>(&sql)
            .bind(bot_id)
            .bind(limit)
            .fetch_all(pool)
            .await?;
        rows.into_iter()
            .map(MemoryTidyRunRecord::try_from)
            .collect()
    }

    pub async fn complete(
        pool: &SqlitePool,
        id: &str,
        update: CompleteMemoryTidyRunRow,
    ) -> Result<MemoryTidyRunRecord, BotV2DbError> {
        let now = now_rfc3339();
        let diff_summary_json = update
            .diff_summary
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| BotV2DbError::InvalidRow {
                column: "memory_tidy_runs.diff_summary_json",
                reason: error.to_string(),
            })?;

        let result = sqlx::query(
            "UPDATE memory_tidy_runs
             SET status = ?, post_hash = ?, loss_ratio = ?, diff_summary_json = ?,
                 error_message = ?, finished_at = ?
             WHERE id = ?",
        )
        .bind(update.status.as_str())
        .bind(&update.post_hash)
        .bind(update.loss_ratio)
        .bind(&diff_summary_json)
        .bind(&update.error_message)
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(BotV2DbError::NotFound(format!("memory_tidy_run `{id}`")));
        }

        Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("memory_tidy_run `{id}`")))
    }

    pub async fn mark_undone(
        pool: &SqlitePool,
        id: &str,
    ) -> Result<MemoryTidyRunRecord, BotV2DbError> {
        let now = now_rfc3339();
        let result = sqlx::query(
            "UPDATE memory_tidy_runs
             SET status = 'undone', finished_at = COALESCE(finished_at, ?)
             WHERE id = ?",
        )
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(BotV2DbError::NotFound(format!("memory_tidy_run `{id}`")));
        }
        Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("memory_tidy_run `{id}`")))
    }
}
