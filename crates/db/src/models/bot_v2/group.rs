//! SQLite CRUD operations for `group_spaces_v2` and `group_memberships_v2`.

use std::str::FromStr;

use api_types::bot_v2::{
    BotStatus, GroupChatDispatchedTurn, GroupChatMessageRecord, GroupGovernanceMode,
    GroupMemberRole, GroupMembershipV2Record, GroupSpaceV2Record,
};
use sqlx::{FromRow, SqlitePool};

use super::{BotV2DbError, now_rfc3339};

#[derive(Debug, Clone)]
pub struct NewGroupSpaceV2Row {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub home_path: String,
    pub governance_mode: GroupGovernanceMode,
    pub tag_hue: Option<String>,
    pub status: BotStatus,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateGroupSpaceV2Row {
    pub name: Option<String>,
    pub governance_mode: Option<GroupGovernanceMode>,
    pub tag_hue: Option<Option<String>>,
    pub status: Option<BotStatus>,
}

#[derive(Debug, FromRow)]
struct GroupSpaceV2SqlRow {
    id: String,
    slug: String,
    name: String,
    home_path: String,
    governance_mode: String,
    tag_hue: Option<String>,
    status: String,
    created_at: String,
    updated_at: String,
}

impl TryFrom<GroupSpaceV2SqlRow> for GroupSpaceV2Record {
    type Error = BotV2DbError;

    fn try_from(row: GroupSpaceV2SqlRow) -> Result<Self, Self::Error> {
        let governance_mode = GroupGovernanceMode::from_str(&row.governance_mode).map_err(
            |reason| BotV2DbError::InvalidRow {
                column: "group_spaces_v2.governance_mode",
                reason,
            },
        )?;
        let status = BotStatus::from_str(&row.status).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "group_spaces_v2.status",
                reason,
            }
        })?;
        Ok(Self {
            id: row.id,
            slug: row.slug,
            name: row.name,
            home_path: row.home_path,
            governance_mode,
            tag_hue: row.tag_hue,
            status,
            created_at: row.created_at,
            updated_at: row.updated_at,
            last_message_preview: None,
            last_message_at: None,
        })
    }
}

pub struct GroupSpaceV2Db;

impl GroupSpaceV2Db {
    pub async fn insert(
        pool: &SqlitePool,
        input: NewGroupSpaceV2Row,
    ) -> Result<GroupSpaceV2Record, BotV2DbError> {
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO group_spaces_v2 (id, slug, name, home_path, governance_mode, tag_hue, status, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&input.id)
        .bind(&input.slug)
        .bind(&input.name)
        .bind(&input.home_path)
        .bind(input.governance_mode.as_str())
        .bind(&input.tag_hue)
        .bind(input.status.as_str())
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        Self::get_by_id(pool, &input.id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("group_space_v2 `{}`", input.id)))
    }

    pub async fn get_by_id(
        pool: &SqlitePool,
        id: &str,
    ) -> Result<Option<GroupSpaceV2Record>, BotV2DbError> {
        let row = sqlx::query_as::<_, GroupSpaceV2SqlRow>(
            "SELECT id, slug, name, home_path, governance_mode, tag_hue, status, created_at, updated_at
             FROM group_spaces_v2 WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        row.map(GroupSpaceV2Record::try_from).transpose()
    }

    pub async fn get_by_slug(
        pool: &SqlitePool,
        slug: &str,
    ) -> Result<Option<GroupSpaceV2Record>, BotV2DbError> {
        let row = sqlx::query_as::<_, GroupSpaceV2SqlRow>(
            "SELECT id, slug, name, home_path, governance_mode, tag_hue, status, created_at, updated_at
             FROM group_spaces_v2 WHERE slug = ?",
        )
        .bind(slug)
        .fetch_optional(pool)
        .await?;
        row.map(GroupSpaceV2Record::try_from).transpose()
    }

    pub async fn list(
        pool: &SqlitePool,
        status: Option<BotStatus>,
    ) -> Result<Vec<GroupSpaceV2Record>, BotV2DbError> {
        let rows = match status {
            Some(status) => {
                sqlx::query_as::<_, GroupSpaceV2SqlRow>(
                    "SELECT id, slug, name, home_path, governance_mode, tag_hue, status, created_at, updated_at
                     FROM group_spaces_v2 WHERE status = ? ORDER BY updated_at DESC, id ASC",
                )
                .bind(status.as_str())
                .fetch_all(pool)
                .await?
            }
            None => {
                sqlx::query_as::<_, GroupSpaceV2SqlRow>(
                    "SELECT id, slug, name, home_path, governance_mode, tag_hue, status, created_at, updated_at
                     FROM group_spaces_v2 ORDER BY updated_at DESC, id ASC",
                )
                .fetch_all(pool)
                .await?
            }
        };
        rows.into_iter().map(GroupSpaceV2Record::try_from).collect()
    }

    pub async fn update(
        pool: &SqlitePool,
        id: &str,
        patch: UpdateGroupSpaceV2Row,
    ) -> Result<GroupSpaceV2Record, BotV2DbError> {
        let existing = Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("group_space_v2 `{id}`")))?;
        let name = patch.name.unwrap_or(existing.name);
        let governance_mode = patch.governance_mode.unwrap_or(existing.governance_mode);
        let tag_hue = patch.tag_hue.unwrap_or(existing.tag_hue);
        let status = patch.status.unwrap_or(existing.status);
        let now = now_rfc3339();

        sqlx::query(
            "UPDATE group_spaces_v2
             SET name = ?, governance_mode = ?, tag_hue = ?, status = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(&name)
        .bind(governance_mode.as_str())
        .bind(&tag_hue)
        .bind(status.as_str())
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;

        Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("group_space_v2 `{id}`")))
    }

    pub async fn delete(pool: &SqlitePool, id: &str) -> Result<bool, BotV2DbError> {
        let result = sqlx::query("DELETE FROM group_spaces_v2 WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }
}

#[derive(Debug, Clone)]
pub struct UpsertGroupMembershipV2Row {
    pub id: String,
    pub group_id: String,
    pub bot_id: String,
    pub role: GroupMemberRole,
}

#[derive(Debug, FromRow)]
struct GroupMembershipV2SqlRow {
    id: String,
    group_id: String,
    bot_id: String,
    role: String,
    created_at: String,
    updated_at: String,
}

impl TryFrom<GroupMembershipV2SqlRow> for GroupMembershipV2Record {
    type Error = BotV2DbError;

    fn try_from(row: GroupMembershipV2SqlRow) -> Result<Self, Self::Error> {
        let role = GroupMemberRole::from_str(&row.role).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "group_memberships_v2.role",
                reason,
            }
        })?;
        Ok(Self {
            id: row.id,
            group_id: row.group_id,
            bot_id: row.bot_id,
            role,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

pub struct GroupMembershipV2Db;

impl GroupMembershipV2Db {
    pub async fn upsert(
        pool: &SqlitePool,
        input: UpsertGroupMembershipV2Row,
    ) -> Result<GroupMembershipV2Record, BotV2DbError> {
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO group_memberships_v2 (id, group_id, bot_id, role, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(group_id, bot_id) DO UPDATE SET
                 role = excluded.role,
                 updated_at = excluded.updated_at",
        )
        .bind(&input.id)
        .bind(&input.group_id)
        .bind(&input.bot_id)
        .bind(input.role.as_str())
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        let row = sqlx::query_as::<_, GroupMembershipV2SqlRow>(
            "SELECT id, group_id, bot_id, role, created_at, updated_at
             FROM group_memberships_v2 WHERE group_id = ? AND bot_id = ?",
        )
        .bind(&input.group_id)
        .bind(&input.bot_id)
        .fetch_optional(pool)
        .await?;

        row.map(GroupMembershipV2Record::try_from)
            .transpose()?
            .ok_or_else(|| {
                BotV2DbError::NotFound(format!(
                    "group_membership_v2 `{}:{}`",
                    input.group_id, input.bot_id
                ))
            })
    }

    pub async fn list_by_group(
        pool: &SqlitePool,
        group_id: &str,
    ) -> Result<Vec<GroupMembershipV2Record>, BotV2DbError> {
        let rows = sqlx::query_as::<_, GroupMembershipV2SqlRow>(
            "SELECT id, group_id, bot_id, role, created_at, updated_at
             FROM group_memberships_v2 WHERE group_id = ? ORDER BY created_at ASC, id ASC",
        )
        .bind(group_id)
        .fetch_all(pool)
        .await?;
        rows.into_iter()
            .map(GroupMembershipV2Record::try_from)
            .collect()
    }

    pub async fn list_by_bot(
        pool: &SqlitePool,
        bot_id: &str,
    ) -> Result<Vec<GroupMembershipV2Record>, BotV2DbError> {
        let rows = sqlx::query_as::<_, GroupMembershipV2SqlRow>(
            "SELECT id, group_id, bot_id, role, created_at, updated_at
             FROM group_memberships_v2 WHERE bot_id = ? ORDER BY created_at ASC, id ASC",
        )
        .bind(bot_id)
        .fetch_all(pool)
        .await?;
        rows.into_iter()
            .map(GroupMembershipV2Record::try_from)
            .collect()
    }

    pub async fn delete(
        pool: &SqlitePool,
        group_id: &str,
        bot_id: &str,
    ) -> Result<bool, BotV2DbError> {
        let result = sqlx::query(
            "DELETE FROM group_memberships_v2 WHERE group_id = ? AND bot_id = ?",
        )
        .bind(group_id)
        .bind(bot_id)
        .execute(pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }
}

#[derive(Debug, Clone)]
pub struct NewGroupChatMessageV2Row {
    pub id: String,
    pub group_id: String,
    pub sender_name: Option<String>,
    pub content: String,
    pub routed_bot_ids: Vec<String>,
    pub dispatched_turns: Vec<GroupChatDispatchedTurn>,
}

#[derive(Debug, FromRow)]
struct GroupChatMessageV2SqlRow {
    id: String,
    group_id: String,
    sender_name: Option<String>,
    content: String,
    routed_bot_ids_json: String,
    dispatched_turns_json: String,
    created_at: String,
}

impl TryFrom<GroupChatMessageV2SqlRow> for GroupChatMessageRecord {
    type Error = BotV2DbError;

    fn try_from(row: GroupChatMessageV2SqlRow) -> Result<Self, Self::Error> {
        let routed_bot_ids: Vec<String> = serde_json::from_str(&row.routed_bot_ids_json)
            .map_err(|err| BotV2DbError::InvalidRow {
                column: "group_chat_messages_v2.routed_bot_ids_json",
                reason: err.to_string(),
            })?;
        let dispatched_turns: Vec<GroupChatDispatchedTurn> =
            serde_json::from_str(&row.dispatched_turns_json).map_err(|err| {
                BotV2DbError::InvalidRow {
                    column: "group_chat_messages_v2.dispatched_turns_json",
                    reason: err.to_string(),
                }
            })?;
        Ok(Self {
            id: row.id,
            group_id: row.group_id,
            sender_name: row.sender_name,
            content: row.content,
            routed_bot_ids,
            dispatched_turns,
            created_at: row.created_at,
        })
    }
}

pub struct GroupChatMessageV2Db;

impl GroupChatMessageV2Db {
    pub async fn insert(
        pool: &SqlitePool,
        input: NewGroupChatMessageV2Row,
    ) -> Result<GroupChatMessageRecord, BotV2DbError> {
        let now = now_rfc3339();
        let routed_json = serde_json::to_string(&input.routed_bot_ids).map_err(|err| {
            BotV2DbError::InvalidRow {
                column: "group_chat_messages_v2.routed_bot_ids_json",
                reason: err.to_string(),
            }
        })?;
        let turns_json = serde_json::to_string(&input.dispatched_turns).map_err(|err| {
            BotV2DbError::InvalidRow {
                column: "group_chat_messages_v2.dispatched_turns_json",
                reason: err.to_string(),
            }
        })?;

        sqlx::query(
            "INSERT INTO group_chat_messages_v2 (id, group_id, sender_name, content, routed_bot_ids_json, dispatched_turns_json, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&input.id)
        .bind(&input.group_id)
        .bind(&input.sender_name)
        .bind(&input.content)
        .bind(&routed_json)
        .bind(&turns_json)
        .bind(&now)
        .execute(pool)
        .await?;

        Ok(GroupChatMessageRecord {
            id: input.id,
            group_id: input.group_id,
            sender_name: input.sender_name,
            content: input.content,
            routed_bot_ids: input.routed_bot_ids,
            dispatched_turns: input.dispatched_turns,
            created_at: now,
        })
    }

    pub async fn list_by_group(
        pool: &SqlitePool,
        group_id: &str,
        limit: Option<usize>,
    ) -> Result<Vec<GroupChatMessageRecord>, BotV2DbError> {
        let rows = match limit {
            Some(limit) => {
                // Fetch newest N rows, then reverse into chronological ASC order.
                let mut latest = sqlx::query_as::<_, GroupChatMessageV2SqlRow>(
                    "SELECT id, group_id, sender_name, content, routed_bot_ids_json, dispatched_turns_json, created_at
                     FROM group_chat_messages_v2
                     WHERE group_id = ?
                     ORDER BY created_at DESC, id DESC
                     LIMIT ?",
                )
                .bind(group_id)
                .bind(limit as i64)
                .fetch_all(pool)
                .await?;
                latest.reverse();
                latest
            }
            None => {
                sqlx::query_as::<_, GroupChatMessageV2SqlRow>(
                    "SELECT id, group_id, sender_name, content, routed_bot_ids_json, dispatched_turns_json, created_at
                     FROM group_chat_messages_v2
                     WHERE group_id = ?
                     ORDER BY created_at ASC, id ASC",
                )
                .bind(group_id)
                .fetch_all(pool)
                .await?
            }
        };
        rows.into_iter()
            .map(GroupChatMessageRecord::try_from)
            .collect()
    }
}
