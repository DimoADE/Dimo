//! SQLite CRUD operations for the `bots` table.

use std::str::FromStr;

use api_types::bot_v2::{BotRecord, BotStatus};
use sqlx::{FromRow, SqlitePool};

use super::{BotV2DbError, now_rfc3339};

#[derive(Debug, Clone)]
pub struct NewBotRow {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub home_path: String,
    pub default_agent_id: Option<String>,
    pub default_model: Option<String>,
    pub avatar_json: Option<String>,
    pub is_supervisor: bool,
    pub status: BotStatus,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateBotRow {
    pub name: Option<String>,
    pub default_agent_id: Option<Option<String>>,
    pub default_model: Option<Option<String>>,
    pub avatar_json: Option<Option<String>>,
    pub is_supervisor: Option<bool>,
    pub status: Option<BotStatus>,
}

#[derive(Debug, FromRow)]
struct BotSqlRow {
    id: String,
    slug: String,
    name: String,
    home_path: String,
    default_agent_id: Option<String>,
    default_model: Option<String>,
    avatar_json: Option<String>,
    is_supervisor: i64,
    status: String,
    created_at: String,
    updated_at: String,
}

impl TryFrom<BotSqlRow> for BotRecord {
    type Error = BotV2DbError;

    fn try_from(row: BotSqlRow) -> Result<Self, Self::Error> {
        let status = BotStatus::from_str(&row.status).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "bots.status",
                reason,
            }
        })?;
        Ok(Self {
            id: row.id,
            slug: row.slug,
            name: row.name,
            home_path: row.home_path,
            default_agent_id: row.default_agent_id,
            default_model: row.default_model,
            avatar_json: row.avatar_json,
            is_supervisor: Some(row.is_supervisor != 0),
            status,
            created_at: row.created_at,
            updated_at: row.updated_at,
            last_message_preview: None,
            last_message_at: None,
        })
    }
}

pub struct BotDb;

impl BotDb {
    pub async fn insert(pool: &SqlitePool, input: NewBotRow) -> Result<BotRecord, BotV2DbError> {
        let now = now_rfc3339();
        if input.is_supervisor {
            sqlx::query("UPDATE bots SET is_supervisor = 0 WHERE is_supervisor != 0")
                .execute(pool)
                .await?;
        }
        sqlx::query(
            "INSERT INTO bots (id, slug, name, home_path, default_agent_id, default_model, avatar_json, is_supervisor, status, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&input.id)
        .bind(&input.slug)
        .bind(&input.name)
        .bind(&input.home_path)
        .bind(&input.default_agent_id)
        .bind(&input.default_model)
        .bind(&input.avatar_json)
        .bind(if input.is_supervisor { 1i64 } else { 0i64 })
        .bind(input.status.as_str())
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        Self::get_by_id(pool, &input.id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot `{}`", input.id)))
    }

    pub async fn get_by_id(
        pool: &SqlitePool,
        id: &str,
    ) -> Result<Option<BotRecord>, BotV2DbError> {
        let row = sqlx::query_as::<_, BotSqlRow>(
            "SELECT id, slug, name, home_path, default_agent_id, default_model, avatar_json, is_supervisor, status, created_at, updated_at
             FROM bots WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        row.map(BotRecord::try_from).transpose()
    }

    pub async fn get_by_slug(
        pool: &SqlitePool,
        slug: &str,
    ) -> Result<Option<BotRecord>, BotV2DbError> {
        let row = sqlx::query_as::<_, BotSqlRow>(
            "SELECT id, slug, name, home_path, default_agent_id, default_model, avatar_json, is_supervisor, status, created_at, updated_at
             FROM bots WHERE slug = ?",
        )
        .bind(slug)
        .fetch_optional(pool)
        .await?;
        row.map(BotRecord::try_from).transpose()
    }

    pub async fn list(
        pool: &SqlitePool,
        status: Option<BotStatus>,
    ) -> Result<Vec<BotRecord>, BotV2DbError> {
        let rows = match status {
            Some(status) => {
                sqlx::query_as::<_, BotSqlRow>(
                    "SELECT id, slug, name, home_path, default_agent_id, default_model, avatar_json, is_supervisor, status, created_at, updated_at
                     FROM bots WHERE status = ? ORDER BY updated_at DESC, id ASC",
                )
                .bind(status.as_str())
                .fetch_all(pool)
                .await?
            }
            None => {
                sqlx::query_as::<_, BotSqlRow>(
                    "SELECT id, slug, name, home_path, default_agent_id, default_model, avatar_json, is_supervisor, status, created_at, updated_at
                     FROM bots ORDER BY updated_at DESC, id ASC",
                )
                .fetch_all(pool)
                .await?
            }
        };
        rows.into_iter().map(BotRecord::try_from).collect()
    }

    pub async fn update(
        pool: &SqlitePool,
        id: &str,
        patch: UpdateBotRow,
    ) -> Result<BotRecord, BotV2DbError> {
        let existing = Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot `{id}`")))?;
        let name = patch.name.unwrap_or(existing.name);
        let default_agent_id = patch
            .default_agent_id
            .unwrap_or(existing.default_agent_id);
        let default_model = patch.default_model.unwrap_or(existing.default_model);
        let avatar_json = patch.avatar_json.unwrap_or(existing.avatar_json);
        let is_supervisor = patch
            .is_supervisor
            .unwrap_or(existing.is_supervisor.unwrap_or(false));
        let status = patch.status.unwrap_or(existing.status);
        let now = now_rfc3339();

        if patch.is_supervisor == Some(true) {
            sqlx::query("UPDATE bots SET is_supervisor = 0 WHERE id != ? AND is_supervisor != 0")
                .bind(id)
                .execute(pool)
                .await?;
        }

        sqlx::query(
            "UPDATE bots
             SET name = ?, default_agent_id = ?, default_model = ?, avatar_json = ?, is_supervisor = ?, status = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(&name)
        .bind(&default_agent_id)
        .bind(&default_model)
        .bind(&avatar_json)
        .bind(if is_supervisor { 1i64 } else { 0i64 })
        .bind(status.as_str())
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;

        Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot `{id}`")))
    }

    pub async fn delete(pool: &SqlitePool, id: &str) -> Result<bool, BotV2DbError> {
        let result = sqlx::query("DELETE FROM bots WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }
}
