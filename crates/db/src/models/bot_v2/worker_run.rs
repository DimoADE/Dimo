//! SQLite CRUD operations for the `bot_worker_runs` table.

use std::str::FromStr;

use api_types::bot_v2::{BotWorkerRunRecord, BotWorkerStatus, BotWorktreeStrategy};
use sqlx::{FromRow, SqlitePool};

use super::{BotV2DbError, now_rfc3339};

#[derive(Debug, Clone)]
pub struct NewBotWorkerRunRow {
    pub id: String,
    pub item_id: String,
    pub bot_id: String,
    pub delegation_run_id: Option<String>,
    pub conversation_id: Option<String>,
    pub role_label: Option<String>,
    pub target_environment_id: Option<String>,
    pub target_project_id: Option<String>,
    pub worktree_strategy: BotWorktreeStrategy,
    pub worktree_path: Option<String>,
    pub git_branch: Option<String>,
    pub agent_id: String,
    pub model_id: Option<String>,
    pub status: BotWorkerStatus,
    pub progress_phase: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateBotWorkerRunRow {
    pub status: BotWorkerStatus,
    pub delegation_run_id: Option<Option<String>>,
    pub conversation_id: Option<Option<String>>,
    pub worktree_path: Option<Option<String>>,
    pub git_branch: Option<Option<String>>,
    pub progress_phase: Option<Option<String>>,
    pub result_summary: Option<Option<String>>,
    pub error_message: Option<Option<String>>,
}

#[derive(Debug, FromRow)]
struct BotWorkerRunSqlRow {
    id: String,
    item_id: String,
    bot_id: String,
    delegation_run_id: Option<String>,
    conversation_id: Option<String>,
    role_label: Option<String>,
    target_environment_id: Option<String>,
    target_project_id: Option<String>,
    worktree_strategy: String,
    worktree_path: Option<String>,
    git_branch: Option<String>,
    agent_id: String,
    model_id: Option<String>,
    status: String,
    progress_phase: Option<String>,
    result_summary: Option<String>,
    error_message: Option<String>,
    handed_over_at: Option<String>,
    created_at: String,
    updated_at: String,
    finished_at: Option<String>,
}

impl TryFrom<BotWorkerRunSqlRow> for BotWorkerRunRecord {
    type Error = BotV2DbError;

    fn try_from(row: BotWorkerRunSqlRow) -> Result<Self, Self::Error> {
        let worktree_strategy =
            BotWorktreeStrategy::from_str(&row.worktree_strategy).map_err(|reason| {
                BotV2DbError::InvalidRow {
                    column: "bot_worker_runs.worktree_strategy",
                    reason,
                }
            })?;
        let status = BotWorkerStatus::from_str(&row.status).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "bot_worker_runs.status",
                reason,
            }
        })?;
        Ok(Self {
            id: row.id,
            item_id: row.item_id,
            bot_id: row.bot_id,
            delegation_run_id: row.delegation_run_id,
            conversation_id: row.conversation_id,
            role_label: row.role_label,
            target_environment_id: row.target_environment_id,
            target_project_id: row.target_project_id,
            worktree_strategy,
            worktree_path: row.worktree_path,
            git_branch: row.git_branch,
            agent_id: row.agent_id,
            model_id: row.model_id,
            status,
            progress_phase: row.progress_phase,
            result_summary: row.result_summary,
            error_message: row.error_message,
            handed_over_at: row.handed_over_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
            finished_at: row.finished_at,
        })
    }
}

const SELECT_WORKER_COLS: &str = "id, item_id, bot_id, delegation_run_id, conversation_id, \
    role_label, target_environment_id, target_project_id, worktree_strategy, worktree_path, \
    git_branch, agent_id, model_id, status, progress_phase, result_summary, error_message, \
    handed_over_at, created_at, updated_at, finished_at";

pub struct BotWorkerRunDb;

impl BotWorkerRunDb {
    pub async fn insert(
        pool: &SqlitePool,
        input: NewBotWorkerRunRow,
    ) -> Result<BotWorkerRunRecord, BotV2DbError> {
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO bot_worker_runs (
                id, item_id, bot_id, delegation_run_id, conversation_id, role_label,
                target_environment_id, target_project_id, worktree_strategy, worktree_path,
                git_branch, agent_id, model_id, status, progress_phase, created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&input.id)
        .bind(&input.item_id)
        .bind(&input.bot_id)
        .bind(&input.delegation_run_id)
        .bind(&input.conversation_id)
        .bind(&input.role_label)
        .bind(&input.target_environment_id)
        .bind(&input.target_project_id)
        .bind(input.worktree_strategy.as_str())
        .bind(&input.worktree_path)
        .bind(&input.git_branch)
        .bind(&input.agent_id)
        .bind(&input.model_id)
        .bind(input.status.as_str())
        .bind(&input.progress_phase)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        Self::get_by_id(pool, &input.id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot_worker_run `{}`", input.id)))
    }

    pub async fn get_by_id(
        pool: &SqlitePool,
        id: &str,
    ) -> Result<Option<BotWorkerRunRecord>, BotV2DbError> {
        let sql = format!("SELECT {SELECT_WORKER_COLS} FROM bot_worker_runs WHERE id = ?");
        let row = sqlx::query_as::<_, BotWorkerRunSqlRow>(&sql)
            .bind(id)
            .fetch_optional(pool)
            .await?;
        row.map(BotWorkerRunRecord::try_from).transpose()
    }

    pub async fn get_by_conversation_id(
        pool: &SqlitePool,
        conversation_id: &str,
    ) -> Result<Option<BotWorkerRunRecord>, BotV2DbError> {
        let sql = format!(
            "SELECT {SELECT_WORKER_COLS} FROM bot_worker_runs WHERE conversation_id = ? LIMIT 1"
        );
        let row = sqlx::query_as::<_, BotWorkerRunSqlRow>(&sql)
            .bind(conversation_id)
            .fetch_optional(pool)
            .await?;
        row.map(BotWorkerRunRecord::try_from).transpose()
    }

    pub async fn get_by_delegation_run_id(
        pool: &SqlitePool,
        delegation_run_id: &str,
    ) -> Result<Option<BotWorkerRunRecord>, BotV2DbError> {
        let sql = format!(
            "SELECT {SELECT_WORKER_COLS} FROM bot_worker_runs WHERE delegation_run_id = ? LIMIT 1"
        );
        let row = sqlx::query_as::<_, BotWorkerRunSqlRow>(&sql)
            .bind(delegation_run_id)
            .fetch_optional(pool)
            .await?;
        row.map(BotWorkerRunRecord::try_from).transpose()
    }

    pub async fn list_by_item(
        pool: &SqlitePool,
        item_id: &str,
    ) -> Result<Vec<BotWorkerRunRecord>, BotV2DbError> {
        let sql = format!(
            "SELECT {SELECT_WORKER_COLS} FROM bot_worker_runs
             WHERE item_id = ? ORDER BY created_at DESC, id ASC"
        );
        let rows = sqlx::query_as::<_, BotWorkerRunSqlRow>(&sql)
            .bind(item_id)
            .fetch_all(pool)
            .await?;
        rows.into_iter().map(BotWorkerRunRecord::try_from).collect()
    }

    pub async fn list_by_bot(
        pool: &SqlitePool,
        bot_id: &str,
        status: Option<BotWorkerStatus>,
    ) -> Result<Vec<BotWorkerRunRecord>, BotV2DbError> {
        let rows = match status {
            Some(status) => {
                let sql = format!(
                    "SELECT {SELECT_WORKER_COLS} FROM bot_worker_runs
                     WHERE bot_id = ? AND status = ? ORDER BY updated_at DESC, id ASC"
                );
                sqlx::query_as::<_, BotWorkerRunSqlRow>(&sql)
                    .bind(bot_id)
                    .bind(status.as_str())
                    .fetch_all(pool)
                    .await?
            }
            None => {
                let sql = format!(
                    "SELECT {SELECT_WORKER_COLS} FROM bot_worker_runs
                     WHERE bot_id = ? ORDER BY updated_at DESC, id ASC"
                );
                sqlx::query_as::<_, BotWorkerRunSqlRow>(&sql)
                    .bind(bot_id)
                    .fetch_all(pool)
                    .await?
            }
        };
        rows.into_iter().map(BotWorkerRunRecord::try_from).collect()
    }

    pub async fn update_status(
        pool: &SqlitePool,
        id: &str,
        patch: UpdateBotWorkerRunRow,
    ) -> Result<BotWorkerRunRecord, BotV2DbError> {
        let existing = Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot_worker_run `{id}`")))?;
        let now = now_rfc3339();
        let finished_at = if patch.status.is_terminal() {
            existing.finished_at.or_else(|| Some(now.clone()))
        } else {
            existing.finished_at
        };
        let delegation_run_id = patch
            .delegation_run_id
            .unwrap_or(existing.delegation_run_id);
        let conversation_id = patch.conversation_id.unwrap_or(existing.conversation_id);
        let worktree_path = patch.worktree_path.unwrap_or(existing.worktree_path);
        let git_branch = patch.git_branch.unwrap_or(existing.git_branch);
        let progress_phase = patch.progress_phase.unwrap_or(existing.progress_phase);
        let result_summary = patch.result_summary.unwrap_or(existing.result_summary);
        let error_message = patch.error_message.unwrap_or(existing.error_message);

        sqlx::query(
            "UPDATE bot_worker_runs
             SET delegation_run_id = ?, conversation_id = ?, worktree_path = ?, git_branch = ?,
                 status = ?, progress_phase = ?, result_summary = ?, error_message = ?,
                 updated_at = ?, finished_at = ?
             WHERE id = ?",
        )
        .bind(&delegation_run_id)
        .bind(&conversation_id)
        .bind(&worktree_path)
        .bind(&git_branch)
        .bind(patch.status.as_str())
        .bind(&progress_phase)
        .bind(&result_summary)
        .bind(&error_message)
        .bind(&now)
        .bind(&finished_at)
        .bind(id)
        .execute(pool)
        .await?;

        Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot_worker_run `{id}`")))
    }

    pub async fn mark_handed_over(
        pool: &SqlitePool,
        id: &str,
    ) -> Result<BotWorkerRunRecord, BotV2DbError> {
        let now = now_rfc3339();
        let result = sqlx::query(
            "UPDATE bot_worker_runs
             SET status = 'handed_over', handed_over_at = ?, finished_at = COALESCE(finished_at, ?), updated_at = ?
             WHERE id = ?",
        )
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(BotV2DbError::NotFound(format!("bot_worker_run `{id}`")));
        }
        Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot_worker_run `{id}`")))
    }

    /// Reassigns a Worker run to another Bot and parent Item (`bot_v2.worker_transfer`),
    /// updating its status and clearing terminal timestamps so the receiving Bot can steer or continue it.
    pub async fn transfer_to_bot(
        pool: &SqlitePool,
        id: &str,
        target_bot_id: &str,
        target_item_id: &str,
        next_status: BotWorkerStatus,
        progress_phase: Option<&str>,
    ) -> Result<BotWorkerRunRecord, BotV2DbError> {
        let now = now_rfc3339();
        let result = sqlx::query(
            "UPDATE bot_worker_runs
             SET bot_id = ?, item_id = ?, status = ?, progress_phase = ?,
                 handed_over_at = NULL, finished_at = NULL, updated_at = ?
             WHERE id = ?",
        )
        .bind(target_bot_id)
        .bind(target_item_id)
        .bind(next_status.as_str())
        .bind(progress_phase)
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(BotV2DbError::NotFound(format!("bot_worker_run `{id}`")));
        }
        Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot_worker_run `{id}`")))
    }
}
