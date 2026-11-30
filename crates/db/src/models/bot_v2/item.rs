//! SQLite CRUD and optimistic-lock updates for the `bot_items` table.

use std::str::FromStr;

use api_types::bot_v2::{BotItemPriority, BotItemRecord, BotItemSourceKind, BotItemStatus};
use sqlx::{FromRow, SqlitePool};

use super::{BotV2DbError, now_rfc3339};

#[derive(Debug, Clone)]
pub struct NewBotItemRow {
    pub id: String,
    pub bot_id: String,
    pub group_id: Option<String>,
    pub parent_item_id: Option<String>,
    pub title: String,
    pub summary: String,
    pub status: BotItemStatus,
    pub priority: BotItemPriority,
    pub source_kind: BotItemSourceKind,
    pub source_ref: Option<String>,
    pub needs_you_reason: Option<String>,
    pub needs_you_payload: Option<serde_json::Value>,
    pub waiting_until: Option<String>,
    pub waiting_event_topic: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateBotItemRow {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub status: Option<BotItemStatus>,
    pub priority: Option<BotItemPriority>,
    pub needs_you_reason: Option<Option<String>>,
    pub needs_you_payload: Option<Option<serde_json::Value>>,
    pub waiting_until: Option<Option<String>>,
    pub waiting_event_topic: Option<Option<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct BotItemListFilter {
    pub status: Option<BotItemStatus>,
    pub limit: Option<i64>,
}

#[derive(Debug, FromRow)]
struct BotItemSqlRow {
    id: String,
    bot_id: String,
    group_id: Option<String>,
    parent_item_id: Option<String>,
    title: String,
    summary: String,
    status: String,
    priority: String,
    source_kind: String,
    source_ref: Option<String>,
    needs_you_reason: Option<String>,
    needs_you_payload: Option<String>,
    waiting_until: Option<String>,
    waiting_event_topic: Option<String>,
    version: i64,
    created_at: String,
    updated_at: String,
}

impl TryFrom<BotItemSqlRow> for BotItemRecord {
    type Error = BotV2DbError;

    fn try_from(row: BotItemSqlRow) -> Result<Self, Self::Error> {
        let status = BotItemStatus::from_str(&row.status).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "bot_items.status",
                reason,
            }
        })?;
        let priority = BotItemPriority::from_str(&row.priority).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "bot_items.priority",
                reason,
            }
        })?;
        let source_kind = BotItemSourceKind::from_str(&row.source_kind).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "bot_items.source_kind",
                reason,
            }
        })?;
        let needs_you_payload = row
            .needs_you_payload
            .map(|raw| {
                serde_json::from_str(&raw).map_err(|error| BotV2DbError::InvalidRow {
                    column: "bot_items.needs_you_payload",
                    reason: error.to_string(),
                })
            })
            .transpose()?;

        Ok(Self {
            id: row.id,
            bot_id: row.bot_id,
            group_id: row.group_id,
            parent_item_id: row.parent_item_id,
            title: row.title,
            summary: row.summary,
            status,
            priority,
            source_kind,
            source_ref: row.source_ref,
            needs_you_reason: row.needs_you_reason,
            needs_you_payload,
            waiting_until: row.waiting_until,
            waiting_event_topic: row.waiting_event_topic,
            version: row.version,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

const SELECT_ITEM_COLS: &str = "id, bot_id, group_id, parent_item_id, title, summary, status, \
     priority, source_kind, source_ref, needs_you_reason, needs_you_payload, waiting_until, \
     waiting_event_topic, version, created_at, updated_at";

pub struct BotItemDb;

impl BotItemDb {
    pub async fn insert(
        pool: &SqlitePool,
        input: NewBotItemRow,
    ) -> Result<BotItemRecord, BotV2DbError> {
        let now = now_rfc3339();
        let payload_json = input
            .needs_you_payload
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| BotV2DbError::InvalidRow {
                column: "bot_items.needs_you_payload",
                reason: error.to_string(),
            })?;

        sqlx::query(
            "INSERT INTO bot_items (
                id, bot_id, group_id, parent_item_id, title, summary, status, priority,
                source_kind, source_ref, needs_you_reason, needs_you_payload,
                waiting_until, waiting_event_topic, version, created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
        )
        .bind(&input.id)
        .bind(&input.bot_id)
        .bind(&input.group_id)
        .bind(&input.parent_item_id)
        .bind(&input.title)
        .bind(&input.summary)
        .bind(input.status.as_str())
        .bind(input.priority.as_str())
        .bind(input.source_kind.as_str())
        .bind(&input.source_ref)
        .bind(&input.needs_you_reason)
        .bind(&payload_json)
        .bind(&input.waiting_until)
        .bind(&input.waiting_event_topic)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        Self::get_by_id(pool, &input.id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot_item `{}`", input.id)))
    }

    pub async fn get_by_id(
        pool: &SqlitePool,
        id: &str,
    ) -> Result<Option<BotItemRecord>, BotV2DbError> {
        let sql = format!("SELECT {SELECT_ITEM_COLS} FROM bot_items WHERE id = ?");
        let row = sqlx::query_as::<_, BotItemSqlRow>(&sql)
            .bind(id)
            .fetch_optional(pool)
            .await?;
        row.map(BotItemRecord::try_from).transpose()
    }

    pub async fn list_by_bot(
        pool: &SqlitePool,
        bot_id: &str,
        filter: BotItemListFilter,
    ) -> Result<Vec<BotItemRecord>, BotV2DbError> {
        let limit = filter.limit.unwrap_or(200).clamp(1, 1000);
        let rows = match filter.status {
            Some(status) => {
                let sql = format!(
                    "SELECT {SELECT_ITEM_COLS} FROM bot_items
                     WHERE bot_id = ? AND status = ?
                     ORDER BY updated_at DESC, id ASC LIMIT ?"
                );
                sqlx::query_as::<_, BotItemSqlRow>(&sql)
                    .bind(bot_id)
                    .bind(status.as_str())
                    .bind(limit)
                    .fetch_all(pool)
                    .await?
            }
            None => {
                let sql = format!(
                    "SELECT {SELECT_ITEM_COLS} FROM bot_items
                     WHERE bot_id = ?
                     ORDER BY updated_at DESC, id ASC LIMIT ?"
                );
                sqlx::query_as::<_, BotItemSqlRow>(&sql)
                    .bind(bot_id)
                    .bind(limit)
                    .fetch_all(pool)
                    .await?
            }
        };
        rows.into_iter().map(BotItemRecord::try_from).collect()
    }

    pub async fn list_by_group(
        pool: &SqlitePool,
        group_id: &str,
        status: Option<BotItemStatus>,
    ) -> Result<Vec<BotItemRecord>, BotV2DbError> {
        let rows = match status {
            Some(status) => {
                let sql = format!(
                    "SELECT {SELECT_ITEM_COLS} FROM bot_items
                     WHERE group_id = ? AND status = ?
                     ORDER BY updated_at DESC, id ASC"
                );
                sqlx::query_as::<_, BotItemSqlRow>(&sql)
                    .bind(group_id)
                    .bind(status.as_str())
                    .fetch_all(pool)
                    .await?
            }
            None => {
                let sql = format!(
                    "SELECT {SELECT_ITEM_COLS} FROM bot_items
                     WHERE group_id = ?
                     ORDER BY updated_at DESC, id ASC"
                );
                sqlx::query_as::<_, BotItemSqlRow>(&sql)
                    .bind(group_id)
                    .fetch_all(pool)
                    .await?
            }
        };
        rows.into_iter().map(BotItemRecord::try_from).collect()
    }

    pub async fn list_due_waiting(
        pool: &SqlitePool,
        now_iso: &str,
    ) -> Result<Vec<BotItemRecord>, BotV2DbError> {
        let sql = format!(
            "SELECT {SELECT_ITEM_COLS} FROM bot_items
             WHERE status = 'waiting' AND waiting_until IS NOT NULL AND waiting_until <= ?
             ORDER BY waiting_until ASC"
        );
        let rows = sqlx::query_as::<_, BotItemSqlRow>(&sql)
            .bind(now_iso)
            .fetch_all(pool)
            .await?;
        rows.into_iter().map(BotItemRecord::try_from).collect()
    }

    pub async fn update_optimistic(
        pool: &SqlitePool,
        id: &str,
        expected_version: i64,
        patch: UpdateBotItemRow,
    ) -> Result<BotItemRecord, BotV2DbError> {
        let existing = Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot_item `{id}`")))?;

        if existing.version != expected_version {
            return Err(BotV2DbError::OptimisticLockConflict {
                item_id: id.to_string(),
                expected_version,
            });
        }

        let title = patch.title.unwrap_or(existing.title);
        let summary = patch.summary.unwrap_or(existing.summary);
        let status = patch.status.unwrap_or(existing.status);
        let priority = patch.priority.unwrap_or(existing.priority);
        let needs_you_reason = patch.needs_you_reason.unwrap_or(existing.needs_you_reason);
        let needs_you_payload = patch
            .needs_you_payload
            .unwrap_or(existing.needs_you_payload);
        let waiting_until = patch.waiting_until.unwrap_or(existing.waiting_until);
        let waiting_event_topic = patch
            .waiting_event_topic
            .unwrap_or(existing.waiting_event_topic);
        let payload_json = needs_you_payload
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| BotV2DbError::InvalidRow {
                column: "bot_items.needs_you_payload",
                reason: error.to_string(),
            })?;
        let now = now_rfc3339();

        let result = sqlx::query(
            "UPDATE bot_items
             SET title = ?, summary = ?, status = ?, priority = ?,
                 needs_you_reason = ?, needs_you_payload = ?,
                 waiting_until = ?, waiting_event_topic = ?,
                 version = version + 1, updated_at = ?
             WHERE id = ? AND version = ?",
        )
        .bind(&title)
        .bind(&summary)
        .bind(status.as_str())
        .bind(priority.as_str())
        .bind(&needs_you_reason)
        .bind(&payload_json)
        .bind(&waiting_until)
        .bind(&waiting_event_topic)
        .bind(&now)
        .bind(id)
        .bind(expected_version)
        .execute(pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(BotV2DbError::OptimisticLockConflict {
                item_id: id.to_string(),
                expected_version,
            });
        }

        Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("bot_item `{id}`")))
    }

    pub async fn delete(pool: &SqlitePool, id: &str) -> Result<bool, BotV2DbError> {
        let result = sqlx::query("DELETE FROM bot_items WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }
}
