//! SQLite CRUD operations for the `bots` table.

use std::str::FromStr;

use api_types::bot_v2::{BotRecord, BotStatus};
use sqlx::{FromRow, SqlitePool};
use uuid::Uuid;

use super::{BotV2DbError, now_rfc3339};

const MAX_BOT_HOME_DIR_NAME_LEN: usize = 64;
const FALLBACK_DIR_PREFIX_LEN: usize = 32;

fn is_windows_reserved_device_name(name: &str) -> bool {
    matches!(
        name,
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

fn is_direct_safe_bot_dir_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_BOT_HOME_DIR_NAME_LEN {
        return false;
    }
    let bytes = id.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    if !(bytes[bytes.len() - 1].is_ascii_lowercase() || bytes[bytes.len() - 1].is_ascii_digit()) {
        return false;
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
    {
        return false;
    }
    !is_windows_reserved_device_name(id)
}

/// Derives a stable, unique, cross-platform filesystem directory name from `bot_id`.
///
/// Standard lowercase ASCII identifiers (including all UUIDv4 IDs and clean legacy IDs)
/// are returned unchanged so `<data_dir>/bots/<bot_id>/` maps 1:1 to `bots.id`.
/// Identifiers containing uppercase letters (which could collide on case-insensitive
/// filesystems), non-ASCII characters, path separators, Windows reserved device names,
/// or exceeding 64 bytes are normalized to `<safe_prefix>-<hash16>` using deterministic
/// UUIDv5 hashing so collisions and path-safety issues are impossible.
pub fn bot_home_dir_name(bot_id: &str) -> String {
    let trimmed = bot_id.trim();
    if is_direct_safe_bot_dir_id(trimmed) {
        return trimmed.to_string();
    }

    let mut prefix = String::new();
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            prefix.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !prefix.is_empty() {
            prefix.push('-');
            prev_dash = true;
        }
        if prefix.len() >= FALLBACK_DIR_PREFIX_LEN {
            break;
        }
    }
    let cleaned = prefix.trim_matches('-');
    let safe_prefix = if cleaned.is_empty() || is_windows_reserved_device_name(cleaned) {
        "bot"
    } else {
        cleaned
    };

    let hash_hex = Uuid::new_v5(&Uuid::NAMESPACE_OID, bot_id.as_bytes())
        .simple()
        .to_string();
    format!("{safe_prefix}-{}", &hash_hex[..16])
}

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
        sqlx::query("DELETE FROM group_memberships_v2 WHERE bot_id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        let result = sqlx::query("DELETE FROM bots WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::bot_home_dir_name;

    #[test]
    fn bot_home_dir_name_preserves_uuids_and_clean_lowercase_ids() {
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        assert_eq!(bot_home_dir_name(uuid), uuid);
        assert_eq!(bot_home_dir_name("bot-ops"), "bot-ops");
        assert_eq!(bot_home_dir_name("mem_master_1"), "mem_master_1");
    }

    #[test]
    fn bot_home_dir_name_normalizes_unsafe_utf8_case_and_reserved_ids_deterministically() {
        // Case-only difference must not collide on Windows/macOS.
        let lower = bot_home_dir_name("bot-alpha");
        let mixed = bot_home_dir_name("Bot-Alpha");
        assert_eq!(lower, "bot-alpha");
        assert_ne!(lower, mixed);
        assert!(mixed.starts_with("bot-alpha-"));
        assert_eq!(mixed, bot_home_dir_name("Bot-Alpha"));

        // Multi-byte UTF-8 IDs produce deterministic ASCII-safe directory names.
        let zh1 = bot_home_dir_name("中文成员甲乙丙丁戊");
        let zh2 = bot_home_dir_name("中文成员甲乙丙丁己");
        assert!(zh1.is_ascii());
        assert!(zh1.starts_with("bot-"));
        assert_ne!(zh1, zh2);
        assert_eq!(zh1, bot_home_dir_name("中文成员甲乙丙丁戊"));

        // Path traversal / separators are neutralized.
        let trav = bot_home_dir_name("../escape/dir");
        assert!(!trav.contains('/'));
        assert!(!trav.contains('\\'));
        assert!(!trav.contains(".."));

        // Windows reserved device names are never emitted bare.
        for reserved in ["con", "CON", "nul", "com1", "lpt9"] {
            let dir = bot_home_dir_name(reserved);
            assert_ne!(dir.to_ascii_lowercase(), reserved.to_ascii_lowercase());
            assert!(dir.starts_with("bot-"));
        }
    }
}

