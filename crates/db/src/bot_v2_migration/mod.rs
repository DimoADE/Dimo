//! Idempotent SQLite snapshot scanner and migration from legacy workspace-scoped
//! collaboration entities (`collaboration_members`, `collaboration_spaces`,
//! `collaboration_space_members`, `collaboration_threads`, `collaboration_thread_members`)
//! into Bot v2 global `bots`, `group_spaces_v2`, and `group_memberships_v2` (ADR-0093).
//!
//! Legacy `sessions` and `conversation_events` rows are never deleted or mutated;
//! `primary_conversation_id` / `conversation_id` links are preserved in
//! `bot_v2_migration_state` for zero-loss conversation continuity.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

use api_types::bot_v2::{
    BotRecord, BotStatus, GroupGovernanceMode, GroupMemberRole, GroupMembershipV2Record,
    GroupSpaceV2Record,
};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, Row, SqlitePool};
use uuid::Uuid;

use crate::models::bot_v2::{
    BotDb, BotV2DbError, GroupMembershipV2Db, GroupSpaceV2Db, NewBotRow, NewGroupSpaceV2Row,
    UpdateBotRow, UpsertGroupMembershipV2Row, ensure_bot_v2_schema,
};

/// Well-known `legacy_id` key for the top-level Bot v2 migration completion marker.
pub const MIGRATION_RUN_MARKER_KEY: &str = "bot_v2_legacy_cutover";
/// Well-known `legacy_id` key recording that the user completed or skipped connector inheritance.
pub const CONNECTOR_INHERITANCE_RESOLVED_KEY: &str = "connector_inheritance_resolved";
/// Well-known `legacy_id` key recording that legacy seat/supervisor duplicates were reconciled.
pub const LEGACY_DEDUP_RECONCILED_KEY: &str = "bot_v2_legacy_dedup_v1";

/// Entity kind discriminator persisted in `bot_v2_migration_state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationEntityKind {
    Bot,
    Group,
    ConnectorAccount,
    Run,
}

impl MigrationEntityKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bot => "bot",
            Self::Group => "group",
            Self::ConnectorAccount => "connector_account",
            Self::Run => "run",
        }
    }
}

/// Persisted row in `bot_v2_migration_state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationStateRecord {
    pub entity_kind: String,
    pub legacy_id: String,
    pub v2_id: String,
    pub primary_conversation_id: Option<String>,
    pub metadata_json: Value,
    pub migrated_at: String,
}

/// Legacy direct Bot identity scanned from `collaboration_members` / `collaboration_space_members`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyBotSnapshot {
    pub legacy_member_id: String,
    pub name: String,
    pub slug_hint: String,
    pub agent_id: Option<String>,
    pub model: Option<String>,
    pub avatar_json: Option<String>,
    pub persona_prompt: Option<String>,
    pub is_supervisor: bool,
    pub primary_conversation_id: Option<String>,
    pub legacy_direct_space_ids: Vec<String>,
    #[serde(default)]
    pub collapsed_legacy_member_ids: Vec<String>,
    pub created_at: String,
}

/// Legacy member seat within a multi-member `collaboration_spaces` group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyGroupMemberSnapshot {
    pub legacy_member_id: String,
    pub conversation_id: Option<String>,
    pub role: GroupMemberRole,
}

/// Legacy multi-member group space scanned from `collaboration_spaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyGroupSnapshot {
    pub legacy_space_id: String,
    pub name: String,
    pub workspace_id: Option<String>,
    pub lead_member_id: Option<String>,
    pub primary_conversation_id: Option<String>,
    pub governance_mode: GroupGovernanceMode,
    pub members: Vec<LegacyGroupMemberSnapshot>,
    pub created_at: String,
}

/// Read-only snapshot of legacy collaboration data present in SQLite.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyDbSnapshot {
    pub bots: Vec<LegacyBotSnapshot>,
    pub groups: Vec<LegacyGroupSnapshot>,
    pub already_completed: bool,
    pub warnings: Vec<String>,
}

/// Per-Bot outcome emitted by [`migrate_legacy_db`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigratedBotRecord {
    pub legacy_member_id: String,
    pub bot: BotRecord,
    pub primary_conversation_id: Option<String>,
    pub persona_prompt: Option<String>,
    pub legacy_direct_space_ids: Vec<String>,
    pub newly_migrated: bool,
}

/// Per-GroupSpace outcome emitted by [`migrate_legacy_db`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigratedGroupRecord {
    pub legacy_space_id: String,
    pub group: GroupSpaceV2Record,
    pub primary_conversation_id: Option<String>,
    pub memberships: Vec<GroupMembershipV2Record>,
    pub newly_migrated: bool,
}

/// Structured summary returned by [`migrate_legacy_db`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbMigrationReport {
    pub dry_run: bool,
    pub already_migrated: bool,
    pub migrated_bots: usize,
    pub skipped_bots: usize,
    pub deduplicated_bots: usize,
    pub migrated_groups: usize,
    pub skipped_groups: usize,
    pub migrated_memberships: usize,
    #[serde(default)]
    pub migrated_group_chat_messages: usize,
    #[serde(default)]
    pub migrated_group_member_conversations: usize,
    pub preserved_conversation_links: usize,
    pub bot_mappings: Vec<MigratedBotRecord>,
    pub group_mappings: Vec<MigratedGroupRecord>,
    #[serde(default)]
    pub merged_bot_homes: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

#[derive(Debug, FromRow)]
struct MigrationStateSqlRow {
    entity_kind: String,
    legacy_id: String,
    v2_id: String,
    primary_conversation_id: Option<String>,
    metadata_json: String,
    migrated_at: String,
}

impl TryFrom<MigrationStateSqlRow> for MigrationStateRecord {
    type Error = BotV2DbError;

    fn try_from(row: MigrationStateSqlRow) -> Result<Self, Self::Error> {
        let metadata_json =
            serde_json::from_str(&row.metadata_json).map_err(|err| BotV2DbError::InvalidRow {
                column: "bot_v2_migration_state.metadata_json",
                reason: err.to_string(),
            })?;
        Ok(Self {
            entity_kind: row.entity_kind,
            legacy_id: row.legacy_id,
            v2_id: row.v2_id,
            primary_conversation_id: row.primary_conversation_id,
            metadata_json,
            migrated_at: row.migrated_at,
        })
    }
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

async fn table_exists(pool: &SqlitePool, table_name: &str) -> Result<bool, BotV2DbError> {
    let present: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ? LIMIT 1")
            .bind(table_name)
            .fetch_optional(pool)
            .await?;
    Ok(present.is_some())
}

async fn table_columns(
    pool: &SqlitePool,
    table_name: &'static str,
) -> Result<HashSet<String>, BotV2DbError> {
    let sql = format!("SELECT name FROM pragma_table_info('{table_name}')");
    let rows: Vec<String> = sqlx::query_scalar(&sql).fetch_all(pool).await?;
    Ok(rows.into_iter().collect())
}

/// Ensures the idempotent `bot_v2_migration_state` tracking table exists.
pub async fn ensure_migration_state_table(pool: &SqlitePool) -> Result<(), BotV2DbError> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS bot_v2_migration_state (
            entity_kind TEXT NOT NULL CHECK (entity_kind IN ('bot', 'group', 'connector_account', 'run')),
            legacy_id TEXT NOT NULL,
            v2_id TEXT NOT NULL,
            primary_conversation_id TEXT,
            metadata_json TEXT NOT NULL DEFAULT '{}',
            migrated_at TEXT NOT NULL,
            PRIMARY KEY (entity_kind, legacy_id)
        )",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_bot_v2_migration_state_v2
            ON bot_v2_migration_state (entity_kind, v2_id)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Fetches a persisted migration mapping by `(entity_kind, legacy_id)`.
pub async fn get_migration_mapping(
    pool: &SqlitePool,
    entity_kind: MigrationEntityKind,
    legacy_id: &str,
) -> Result<Option<MigrationStateRecord>, BotV2DbError> {
    if !table_exists(pool, "bot_v2_migration_state").await? {
        return Ok(None);
    }
    let row = sqlx::query_as::<_, MigrationStateSqlRow>(
        "SELECT entity_kind, legacy_id, v2_id, primary_conversation_id, metadata_json, migrated_at
         FROM bot_v2_migration_state
         WHERE entity_kind = ? AND legacy_id = ?",
    )
    .bind(entity_kind.as_str())
    .bind(legacy_id)
    .fetch_optional(pool)
    .await?;
    row.map(MigrationStateRecord::try_from).transpose()
}

/// Lists all persisted migration records for `entity_kind`.
pub async fn list_migration_mappings_by_kind(
    pool: &SqlitePool,
    entity_kind: MigrationEntityKind,
) -> Result<Vec<MigrationStateRecord>, BotV2DbError> {
    if !table_exists(pool, "bot_v2_migration_state").await? {
        return Ok(Vec::new());
    }
    let rows = sqlx::query_as::<_, MigrationStateSqlRow>(
        "SELECT entity_kind, legacy_id, v2_id, primary_conversation_id, metadata_json, migrated_at
         FROM bot_v2_migration_state
         WHERE entity_kind = ?
         ORDER BY migrated_at ASC, legacy_id ASC",
    )
    .bind(entity_kind.as_str())
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(MigrationStateRecord::try_from)
        .collect()
}

/// Idempotently upserts a row in `bot_v2_migration_state`.
pub async fn upsert_migration_mapping(
    pool: &SqlitePool,
    entity_kind: MigrationEntityKind,
    legacy_id: &str,
    v2_id: &str,
    primary_conversation_id: Option<&str>,
    metadata_json: &Value,
) -> Result<(), BotV2DbError> {
    ensure_migration_state_table(pool).await?;
    let serialized =
        serde_json::to_string(metadata_json).map_err(|err| BotV2DbError::InvalidRow {
            column: "bot_v2_migration_state.metadata_json",
            reason: err.to_string(),
        })?;
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO bot_v2_migration_state (
            entity_kind, legacy_id, v2_id, primary_conversation_id, metadata_json, migrated_at
         ) VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(entity_kind, legacy_id) DO UPDATE SET
            v2_id = excluded.v2_id,
            primary_conversation_id = COALESCE(excluded.primary_conversation_id, bot_v2_migration_state.primary_conversation_id),
            metadata_json = excluded.metadata_json",
    )
    .bind(entity_kind.as_str())
    .bind(legacy_id)
    .bind(v2_id)
    .bind(primary_conversation_id)
    .bind(&serialized)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes a persisted migration mapping row by `(entity_kind, legacy_id)`.
pub async fn delete_migration_mapping(
    pool: &SqlitePool,
    entity_kind: MigrationEntityKind,
    legacy_id: &str,
) -> Result<bool, BotV2DbError> {
    if !table_exists(pool, "bot_v2_migration_state").await? {
        return Ok(false);
    }
    let result =
        sqlx::query("DELETE FROM bot_v2_migration_state WHERE entity_kind = ? AND legacy_id = ?")
            .bind(entity_kind.as_str())
            .bind(legacy_id)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() > 0)
}

/// Records a collapsed legacy bot alias in `bot_v2_migration_state`, clearing any stale
/// `primary_conversation_id` so canonical bot conversation lookups never pick up a collapsed seat.
async fn upsert_collapsed_bot_migration_mapping(
    pool: &SqlitePool,
    legacy_id: &str,
    canonical_v2_id: &str,
    reason: &str,
) -> Result<(), BotV2DbError> {
    ensure_migration_state_table(pool).await?;
    let serialized = serde_json::to_string(&json!({
        "collapsedInto": canonical_v2_id,
        "reason": reason,
    }))
    .map_err(|err| BotV2DbError::InvalidRow {
        column: "bot_v2_migration_state.metadata_json",
        reason: err.to_string(),
    })?;
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO bot_v2_migration_state (
            entity_kind, legacy_id, v2_id, primary_conversation_id, metadata_json, migrated_at
         ) VALUES ('bot', ?, ?, NULL, ?, ?)
         ON CONFLICT(entity_kind, legacy_id) DO UPDATE SET
            v2_id = excluded.v2_id,
            primary_conversation_id = NULL,
            metadata_json = excluded.metadata_json",
    )
    .bind(legacy_id)
    .bind(canonical_v2_id)
    .bind(&serialized)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Looks up the preserved legacy `primary_conversation_id` for a migrated v2 Bot or GroupSpace.
pub async fn get_migrated_primary_conversation_id(
    pool: &SqlitePool,
    entity_kind: MigrationEntityKind,
    v2_id: &str,
) -> Result<Option<String>, BotV2DbError> {
    if !table_exists(pool, "bot_v2_migration_state").await? {
        return Ok(None);
    }
    let cid: Option<Option<String>> = sqlx::query_scalar(
        "SELECT primary_conversation_id
         FROM bot_v2_migration_state
         WHERE entity_kind = ?
           AND v2_id = ?
           AND primary_conversation_id IS NOT NULL
         ORDER BY (legacy_id = v2_id) DESC, migrated_at ASC
         LIMIT 1",
    )
    .bind(entity_kind.as_str())
    .bind(v2_id)
    .fetch_optional(pool)
    .await?;
    Ok(cid.flatten())
}

/// Returns the persisted top-level migration run completion marker, if present.
pub async fn get_migration_run_marker(
    pool: &SqlitePool,
) -> Result<Option<MigrationStateRecord>, BotV2DbError> {
    get_migration_mapping(pool, MigrationEntityKind::Run, MIGRATION_RUN_MARKER_KEY).await
}

/// Marks the first-run connector inheritance selection modal as completed or dismissed.
pub async fn mark_connector_inheritance_resolved(pool: &SqlitePool) -> Result<(), BotV2DbError> {
    upsert_migration_mapping(
        pool,
        MigrationEntityKind::Run,
        CONNECTOR_INHERITANCE_RESOLVED_KEY,
        "resolved",
        None,
        &json!({ "resolved": true }),
    )
    .await
}

/// Returns `true` once the user has completed or skipped the connector inheritance modal.
pub async fn is_connector_inheritance_resolved(pool: &SqlitePool) -> Result<bool, BotV2DbError> {
    Ok(get_migration_mapping(
        pool,
        MigrationEntityKind::Run,
        CONNECTOR_INHERITANCE_RESOLVED_KEY,
    )
    .await?
    .is_some())
}

fn is_direct_space_id(space_id: &str) -> bool {
    space_id.starts_with("direct:")
        || space_id.starts_with("direct_")
        || space_id.starts_with("unassigned:")
}

fn strip_direct_prefix(space_id: &str) -> Option<&str> {
    space_id
        .strip_prefix("direct:")
        .or_else(|| space_id.strip_prefix("direct_"))
        .filter(|rest| !rest.is_empty())
}

fn push_unique_non_empty(list: &mut Vec<String>, value: Option<&str>) {
    let Some(trimmed) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return;
    };
    if !list.iter().any(|existing| existing == trimmed) {
        list.push(trimmed.to_string());
    }
}

fn normalize_non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|raw| raw.trim().to_string())
        .filter(|trimmed| !trimmed.is_empty())
}

/// Derives a safe lowercase ASCII kebab-case slug from a human-readable legacy name.
pub fn derive_migration_slug(name: &str, fallback_prefix: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    let truncated: String = trimmed.chars().take(48).collect();
    let cleaned = truncated.trim_matches('-');
    if cleaned.is_empty() {
        fallback_prefix.to_string()
    } else {
        cleaned.to_string()
    }
}

fn allocate_unique_slug(
    base_name: &str,
    fallback_prefix: &str,
    used_slugs: &mut HashSet<String>,
) -> String {
    let base = derive_migration_slug(base_name, fallback_prefix);
    if used_slugs.insert(base.clone()) {
        return base;
    }
    for suffix in 2u32..=10_000 {
        let candidate = format!("{base}-{suffix}");
        if used_slugs.insert(candidate.clone()) {
            return candidate;
        }
    }
    let fallback = format!("{base}-{}", &Uuid::new_v4().simple().to_string()[..8]);
    used_slugs.insert(fallback.clone());
    fallback
}

/// Deterministic membership row ID for `(group_id, bot_id)`.
pub fn deterministic_membership_id(group_id: &str, bot_id: &str) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_OID,
        format!("bot-v2-group-membership:{group_id}:{bot_id}").as_bytes(),
    )
    .to_string()
}

struct LegacySpaceRow {
    id: String,
    workspace_id: Option<String>,
    name: String,
    created_by_conversation_id: Option<String>,
    lead_member_id: Option<String>,
    created_at: String,
}

struct LegacySpaceMemberRow {
    space_id: String,
    member_id: String,
    conversation_id: Option<String>,
    nickname: String,
    kind: String,
}

struct LegacyThreadMemberRow {
    thread_id: String,
    member_id: String,
    conversation_id: String,
    status: String,
}

/// Scans legacy collaboration tables in `pool` without modifying any rows.
///
/// Missing or empty legacy tables are handled cleanly via `sqlite_master` checks so fresh
/// databases return an empty snapshot without error.
pub async fn scan_legacy_snapshot(pool: &SqlitePool) -> Result<LegacyDbSnapshot, BotV2DbError> {
    let has_members = table_exists(pool, "collaboration_members").await?;
    let has_spaces = table_exists(pool, "collaboration_spaces").await?;
    let has_space_members = table_exists(pool, "collaboration_space_members").await?;
    let has_threads = table_exists(pool, "collaboration_threads").await?;
    let has_thread_members = table_exists(pool, "collaboration_thread_members").await?;
    let has_roles = table_exists(pool, "collaboration_roles").await?;
    let has_personas = table_exists(pool, "conversation_personas").await?;

    let already_completed = get_migration_run_marker(pool).await?.is_some();

    if !has_members && !has_spaces && !has_space_members {
        return Ok(LegacyDbSnapshot {
            bots: Vec::new(),
            groups: Vec::new(),
            already_completed,
            warnings: Vec::new(),
        });
    }

    let mut role_prompts: HashMap<String, String> = HashMap::new();
    if has_roles {
        let cols = table_columns(pool, "collaboration_roles").await?;
        if cols.contains("id") && cols.contains("system_prompt") {
            let rows = sqlx::query(
                "SELECT id, system_prompt FROM collaboration_roles WHERE system_prompt IS NOT NULL",
            )
            .fetch_all(pool)
            .await?;
            for row in rows {
                let id: String = row.try_get("id")?;
                let prompt: Option<String> = row.try_get("system_prompt")?;
                if let Some(prompt) = normalize_non_empty(prompt) {
                    role_prompts.insert(id, prompt);
                }
            }
        }
    }

    let mut persona_prompts: HashMap<String, String> = HashMap::new();
    if has_personas {
        let cols = table_columns(pool, "conversation_personas").await?;
        if cols.contains("conversation_id") && cols.contains("system_prompt") {
            let rows = sqlx::query(
                "SELECT conversation_id, system_prompt FROM conversation_personas WHERE system_prompt IS NOT NULL",
            )
            .fetch_all(pool)
            .await?;
            for row in rows {
                let cid: String = row.try_get("conversation_id")?;
                let prompt: Option<String> = row.try_get("system_prompt")?;
                if let Some(prompt) = normalize_non_empty(prompt) {
                    persona_prompts.insert(cid, prompt);
                }
            }
        }
    }

    let mut threads_by_id: HashMap<String, String> = HashMap::new();
    if has_threads {
        let rows = sqlx::query("SELECT id, kind FROM collaboration_threads")
            .fetch_all(pool)
            .await?;
        for row in rows {
            let id: String = row.try_get("id")?;
            let kind: String = row.try_get("kind")?;
            threads_by_id.insert(id, kind);
        }
    }

    let mut thread_members: Vec<LegacyThreadMemberRow> = Vec::new();
    if has_thread_members {
        let cols = table_columns(pool, "collaboration_thread_members").await?;
        let status_expr = if cols.contains("status") {
            "status"
        } else {
            "'active' AS status"
        };
        let order_clause = if cols.contains("joined_at") {
            "ORDER BY joined_at ASC, thread_id ASC, member_id ASC"
        } else {
            "ORDER BY thread_id ASC, member_id ASC"
        };
        let sql = format!(
            "SELECT thread_id, member_id, conversation_id, {status_expr}
             FROM collaboration_thread_members
             {order_clause}"
        );
        let rows = sqlx::query(&sql).fetch_all(pool).await?;
        for row in rows {
            thread_members.push(LegacyThreadMemberRow {
                thread_id: row.try_get("thread_id")?,
                member_id: row.try_get("member_id")?,
                conversation_id: row.try_get("conversation_id")?,
                status: row.try_get("status")?,
            });
        }
    }

    let mut space_members: Vec<LegacySpaceMemberRow> = Vec::new();
    if has_space_members {
        let rows = sqlx::query(
            "SELECT space_id, member_id, conversation_id, nickname, kind
             FROM collaboration_space_members
             ORDER BY space_id ASC, member_id ASC",
        )
        .fetch_all(pool)
        .await?;
        for row in rows {
            space_members.push(LegacySpaceMemberRow {
                space_id: row.try_get("space_id")?,
                member_id: row.try_get("member_id")?,
                conversation_id: normalize_non_empty(row.try_get("conversation_id")?),
                nickname: row.try_get("nickname")?,
                kind: row.try_get("kind")?,
            });
        }
    }

    let mut spaces: Vec<LegacySpaceRow> = Vec::new();
    if has_spaces {
        let cols = table_columns(pool, "collaboration_spaces").await?;
        let workspace_expr = if cols.contains("workspace_id") {
            "workspace_id"
        } else {
            "NULL AS workspace_id"
        };
        let created_by_expr = if cols.contains("created_by_conversation_id") {
            "created_by_conversation_id"
        } else {
            "NULL AS created_by_conversation_id"
        };
        let lead_expr = if cols.contains("lead_member_id") {
            "lead_member_id"
        } else {
            "NULL AS lead_member_id"
        };
        let created_at_expr = if cols.contains("created_at") {
            "created_at"
        } else {
            "'' AS created_at"
        };
        let sql = format!(
            "SELECT id, {workspace_expr}, name, {created_by_expr}, {lead_expr}, {created_at_expr}
             FROM collaboration_spaces
             ORDER BY created_at ASC, id ASC"
        );
        let rows = sqlx::query(&sql).fetch_all(pool).await?;
        for row in rows {
            spaces.push(LegacySpaceRow {
                id: row.try_get("id")?,
                workspace_id: normalize_non_empty(row.try_get("workspace_id")?),
                name: row.try_get("name")?,
                created_by_conversation_id: normalize_non_empty(
                    row.try_get("created_by_conversation_id")?,
                ),
                lead_member_id: normalize_non_empty(row.try_get("lead_member_id")?),
                created_at: row.try_get("created_at")?,
            });
        }
    }

    // Index space_members by space_id for classification.
    let mut agent_members_by_space: HashMap<String, Vec<&LegacySpaceMemberRow>> = HashMap::new();
    for seat in &space_members {
        if seat.kind == "agent" {
            agent_members_by_space
                .entry(seat.space_id.clone())
                .or_default()
                .push(seat);
        }
    }

    let mut direct_message_counts: HashMap<String, i64> = HashMap::new();
    if table_exists(pool, "collaboration_space_messages").await? {
        let rows = sqlx::query(
            "SELECT space_id, COUNT(*) AS msg_count
             FROM collaboration_space_messages
             WHERE space_id LIKE 'direct:%'
             GROUP BY space_id",
        )
        .fetch_all(pool)
        .await?;
        for row in rows {
            let space_id: String = row.try_get("space_id")?;
            let count: i64 = row.try_get("msg_count")?;
            direct_message_counts.insert(space_id, count);
        }
    }

    let mut bots_by_id: BTreeMap<String, LegacyBotSnapshot> = BTreeMap::new();

    if has_members {
        let cols = table_columns(pool, "collaboration_members").await?;
        let role_expr = if cols.contains("role_id") {
            "role_id"
        } else {
            "NULL AS role_id"
        };
        let agent_expr = if cols.contains("agent") {
            "agent"
        } else {
            "NULL AS agent"
        };
        let model_expr = if cols.contains("model") {
            "model"
        } else {
            "NULL AS model"
        };
        let avatar_expr = if cols.contains("avatar") {
            "avatar"
        } else {
            "NULL AS avatar"
        };
        let persona_expr = if cols.contains("persona_prompt") {
            "persona_prompt"
        } else {
            "NULL AS persona_prompt"
        };
        let supervisor_expr = if cols.contains("is_supervisor") {
            "is_supervisor"
        } else {
            "0 AS is_supervisor"
        };
        let created_at_expr = if cols.contains("created_at") {
            "created_at"
        } else {
            "'' AS created_at"
        };

        let sql = format!(
            "SELECT id, name, {role_expr}, {agent_expr}, {model_expr}, {avatar_expr},
                    {persona_expr}, {supervisor_expr}, {created_at_expr}
             FROM collaboration_members
             ORDER BY created_at ASC, id ASC"
        );
        let rows = sqlx::query(&sql).fetch_all(pool).await?;
        for row in rows {
            let member_id: String = row.try_get("id")?;
            let raw_name: String = row.try_get("name")?;
            let name = if raw_name.trim().is_empty() {
                format!("Bot {}", take_chars(&member_id, 8))
            } else {
                raw_name.trim().to_string()
            };
            let role_id = normalize_non_empty(row.try_get("role_id")?);
            let agent_id = normalize_non_empty(row.try_get("agent")?);
            let model = normalize_non_empty(row.try_get("model")?);
            let avatar_json = normalize_legacy_avatar_json(row.try_get("avatar")?);
            let direct_persona = normalize_non_empty(row.try_get("persona_prompt")?);
            let is_supervisor: i64 = row.try_get("is_supervisor")?;
            let created_at: String = row.try_get("created_at")?;

            let primary_conversation_id = resolve_member_primary_conversation_id(
                &member_id,
                &thread_members,
                &threads_by_id,
                &space_members,
                &agent_members_by_space,
            );

            let persona_prompt = direct_persona
                .or_else(|| {
                    role_id
                        .as_deref()
                        .and_then(|rid| role_prompts.get(rid).cloned())
                })
                .or_else(|| {
                    primary_conversation_id
                        .as_deref()
                        .and_then(|cid| persona_prompts.get(cid).cloned())
                });

            let mut legacy_direct_space_ids = Vec::new();
            push_unique_non_empty(&mut legacy_direct_space_ids, Some(&member_id));
            push_unique_non_empty(
                &mut legacy_direct_space_ids,
                primary_conversation_id.as_deref(),
            );
            for seat in space_members
                .iter()
                .filter(|s| s.kind == "agent" && s.member_id == member_id)
            {
                if let Some(stripped) = strip_direct_prefix(&seat.space_id) {
                    push_unique_non_empty(&mut legacy_direct_space_ids, Some(stripped));
                }
            }

            bots_by_id.insert(
                member_id.clone(),
                LegacyBotSnapshot {
                    legacy_member_id: member_id,
                    slug_hint: derive_migration_slug(&name, "bot"),
                    name,
                    agent_id,
                    model,
                    avatar_json,
                    persona_prompt,
                    is_supervisor: is_supervisor != 0,
                    primary_conversation_id,
                    legacy_direct_space_ids,
                    collapsed_legacy_member_ids: Vec::new(),
                    created_at,
                },
            );
        }
    }

    // Map every known legacy `conversation_id` to its canonical `collaboration_members.id`.
    // In v1 databases, `collaboration_space_members.member_id` was often a per-space seat UUID
    // distinct from `collaboration_members.id`, while sharing the exact same `conversation_id`
    // as `collaboration_thread_members`. Indexing by `conversation_id` prevents spawning a
    // duplicate ghost Bot for each legacy seat row.
    let mut conversation_to_canonical_member_id: HashMap<String, String> = HashMap::new();
    for tm in thread_members.iter().filter(|tm| tm.status == "active") {
        if bots_by_id.contains_key(&tm.member_id) && !tm.conversation_id.trim().is_empty() {
            conversation_to_canonical_member_id
                .entry(tm.conversation_id.trim().to_string())
                .or_insert_with(|| tm.member_id.clone());
        }
    }
    for tm in &thread_members {
        if bots_by_id.contains_key(&tm.member_id) && !tm.conversation_id.trim().is_empty() {
            conversation_to_canonical_member_id
                .entry(tm.conversation_id.trim().to_string())
                .or_insert_with(|| tm.member_id.clone());
        }
    }
    for bot in bots_by_id.values() {
        if let Some(cid) = bot.primary_conversation_id.as_deref() {
            conversation_to_canonical_member_id
                .entry(cid.to_string())
                .or_insert_with(|| bot.legacy_member_id.clone());
        }
    }

    let mut seat_to_canonical_member_id: HashMap<String, String> = HashMap::new();

    // Backfill agent members present only in `collaboration_space_members` (pre-identity schemas),
    // collapsing per-space seat aliases that already correspond to a canonical `collaboration_members` Bot.
    for seat in space_members.iter().filter(|s| s.kind == "agent") {
        let resolved_canonical_id = if bots_by_id.contains_key(&seat.member_id) {
            Some(seat.member_id.clone())
        } else {
            seat.conversation_id
                .as_deref()
                .and_then(|cid| conversation_to_canonical_member_id.get(cid))
                .cloned()
        };

        if let Some(canonical_id) = resolved_canonical_id {
            if seat.member_id != canonical_id {
                seat_to_canonical_member_id.insert(seat.member_id.clone(), canonical_id.clone());
            }
            if let Some(existing) = bots_by_id.get_mut(&canonical_id) {
                if seat.member_id != canonical_id {
                    push_unique_non_empty(
                        &mut existing.collapsed_legacy_member_ids,
                        Some(&seat.member_id),
                    );
                }
                if existing.primary_conversation_id.is_none()
                    && (is_direct_space_id(&seat.space_id)
                        || agent_members_by_space
                            .get(&seat.space_id)
                            .is_some_and(|list| list.len() == 1))
                {
                    existing.primary_conversation_id = seat.conversation_id.clone();
                    push_unique_non_empty(
                        &mut existing.legacy_direct_space_ids,
                        seat.conversation_id.as_deref(),
                    );
                }
                if let Some(stripped) = strip_direct_prefix(&seat.space_id) {
                    push_unique_non_empty(&mut existing.legacy_direct_space_ids, Some(stripped));
                }
            }
            continue;
        }

        let name = if seat.nickname.trim().is_empty() {
            format!("Bot {}", take_chars(&seat.member_id, 8))
        } else {
            seat.nickname.trim().to_string()
        };
        let persona_prompt = seat
            .conversation_id
            .as_deref()
            .and_then(|cid| persona_prompts.get(cid).cloned());
        let mut legacy_direct_space_ids = Vec::new();
        push_unique_non_empty(&mut legacy_direct_space_ids, Some(&seat.member_id));
        push_unique_non_empty(
            &mut legacy_direct_space_ids,
            seat.conversation_id.as_deref(),
        );
        if let Some(stripped) = strip_direct_prefix(&seat.space_id) {
            push_unique_non_empty(&mut legacy_direct_space_ids, Some(stripped));
        }

        if let Some(cid) = seat.conversation_id.as_deref() {
            conversation_to_canonical_member_id
                .entry(cid.to_string())
                .or_insert_with(|| seat.member_id.clone());
        }

        bots_by_id.insert(
            seat.member_id.clone(),
            LegacyBotSnapshot {
                legacy_member_id: seat.member_id.clone(),
                slug_hint: derive_migration_slug(&name, "bot"),
                name,
                agent_id: None,
                model: None,
                avatar_json: None,
                persona_prompt,
                is_supervisor: false,
                primary_conversation_id: seat.conversation_id.clone(),
                legacy_direct_space_ids,
                collapsed_legacy_member_ids: Vec::new(),
                created_at: String::new(),
            },
        );
    }

    // Legacy v1 seeded one `Master` supervisor (`is_supervisor = 1`) per workspace, whereas
    // Bot v2 has a single global supervisor. Collapse extra legacy supervisors into the single
    // canonical supervisor so upgrading from multi-workspace v1 never produces N Master bots.
    let supervisor_ids: Vec<String> = bots_by_id
        .values()
        .filter(|bot| bot.is_supervisor)
        .map(|bot| bot.legacy_member_id.clone())
        .collect();
    if supervisor_ids.len() > 1 {
        let mut group_member_ids: HashSet<String> = HashSet::new();
        for space in &spaces {
            if is_direct_space_id(&space.id)
                || threads_by_id.get(&space.id).map(String::as_str) == Some("direct")
            {
                continue;
            }
            if let Some(seats) = agent_members_by_space.get(&space.id) {
                for seat in seats {
                    let canonical = seat_to_canonical_member_id
                        .get(&seat.member_id)
                        .cloned()
                        .unwrap_or_else(|| seat.member_id.clone());
                    group_member_ids.insert(canonical);
                }
            }
            for tm in thread_members
                .iter()
                .filter(|tm| tm.thread_id == space.id && tm.status == "active")
            {
                group_member_ids.insert(tm.member_id.clone());
            }
        }

        let mut ranked = supervisor_ids;
        ranked.sort_by(|a, b| {
            let bot_a = &bots_by_id[a];
            let bot_b = &bots_by_id[b];
            let in_group_a = group_member_ids.contains(a);
            let in_group_b = group_member_ids.contains(b);
            let msg_a = direct_message_counts
                .get(&format!("direct:{a}"))
                .copied()
                .unwrap_or(0);
            let msg_b = direct_message_counts
                .get(&format!("direct:{b}"))
                .copied()
                .unwrap_or(0);
            in_group_b
                .cmp(&in_group_a)
                .then_with(|| msg_b.cmp(&msg_a))
                .then_with(|| bot_b.agent_id.is_some().cmp(&bot_a.agent_id.is_some()))
                .then_with(|| {
                    bot_b
                        .primary_conversation_id
                        .is_some()
                        .cmp(&bot_a.primary_conversation_id.is_some())
                })
                .then_with(|| {
                    (bot_a.created_at.is_empty(), bot_a.created_at.as_str())
                        .cmp(&(bot_b.created_at.is_empty(), bot_b.created_at.as_str()))
                })
                .then_with(|| a.cmp(b))
        });

        let canonical_supervisor_id = ranked[0].clone();
        for extra_id in ranked.into_iter().skip(1) {
            let Some(extra) = bots_by_id.remove(&extra_id) else {
                continue;
            };
            for target in seat_to_canonical_member_id.values_mut() {
                if *target == extra_id {
                    *target = canonical_supervisor_id.clone();
                }
            }
            seat_to_canonical_member_id.insert(extra_id.clone(), canonical_supervisor_id.clone());
            for target in conversation_to_canonical_member_id.values_mut() {
                if *target == extra_id {
                    *target = canonical_supervisor_id.clone();
                }
            }

            if let Some(canonical) = bots_by_id.get_mut(&canonical_supervisor_id) {
                push_unique_non_empty(&mut canonical.collapsed_legacy_member_ids, Some(&extra_id));
                for alias in extra.collapsed_legacy_member_ids {
                    push_unique_non_empty(&mut canonical.collapsed_legacy_member_ids, Some(&alias));
                }
                for dir_id in extra.legacy_direct_space_ids {
                    push_unique_non_empty(&mut canonical.legacy_direct_space_ids, Some(&dir_id));
                }
                if canonical.agent_id.is_none() {
                    canonical.agent_id = extra.agent_id;
                }
                if canonical.model.is_none() {
                    canonical.model = extra.model;
                }
                if canonical.avatar_json.is_none() {
                    canonical.avatar_json = extra.avatar_json;
                }
                if canonical.persona_prompt.is_none() {
                    canonical.persona_prompt = extra.persona_prompt;
                }
                if canonical.primary_conversation_id.is_none() {
                    canonical.primary_conversation_id = extra.primary_conversation_id;
                }
            }
        }
    }

    let canonical_bot_ids: HashSet<String> = bots_by_id.keys().cloned().collect();
    let resolve_canonical_member = |raw_id: &str, conv_id: Option<&str>| -> String {
        if canonical_bot_ids.contains(raw_id) {
            return raw_id.to_string();
        }
        if let Some(mapped) = seat_to_canonical_member_id.get(raw_id) {
            return mapped.clone();
        }
        if let Some(mapped) = conv_id.and_then(|cid| conversation_to_canonical_member_id.get(cid)) {
            return mapped.clone();
        }
        raw_id.to_string()
    };

    let mut groups = Vec::new();
    let mut warnings = Vec::new();

    for space in &spaces {
        if is_direct_space_id(&space.id) {
            continue;
        }
        let thread_kind = threads_by_id.get(&space.id).map(String::as_str);
        if thread_kind == Some("direct") {
            continue;
        }

        let mut member_conversations: BTreeMap<String, Option<String>> = BTreeMap::new();
        for tm in thread_members
            .iter()
            .filter(|tm| tm.thread_id == space.id && tm.status == "active")
        {
            let canonical_id =
                resolve_canonical_member(&tm.member_id, Some(tm.conversation_id.as_str()));
            member_conversations
                .entry(canonical_id)
                .or_insert_with(|| Some(tm.conversation_id.clone()));
        }
        if let Some(seats) = agent_members_by_space.get(&space.id) {
            for seat in seats {
                let canonical_id =
                    resolve_canonical_member(&seat.member_id, seat.conversation_id.as_deref());
                member_conversations
                    .entry(canonical_id)
                    .or_insert_with(|| seat.conversation_id.clone());
            }
        }

        let is_multi_member_group = member_conversations.len() >= 2
            || (thread_kind == Some("group") && !member_conversations.is_empty());

        if !is_multi_member_group {
            if member_conversations.len() == 1 {
                // Single-agent legacy space without explicit `group` thread: treat as direct Bot space.
                if let Some((only_member_id, cid)) = member_conversations.into_iter().next()
                    && let Some(bot) = bots_by_id.get_mut(&only_member_id)
                {
                    if bot.primary_conversation_id.is_none() {
                        bot.primary_conversation_id =
                            cid.or_else(|| space.created_by_conversation_id.clone());
                    }
                    push_unique_non_empty(&mut bot.legacy_direct_space_ids, Some(&space.id));
                    push_unique_non_empty(
                        &mut bot.legacy_direct_space_ids,
                        bot.primary_conversation_id.as_deref(),
                    );
                }
            } else {
                warnings.push(format!(
                    "skipped legacy collaboration space `{}` ({}) with no agent members",
                    space.id, space.name
                ));
            }
            continue;
        }

        let resolved_lead_member_id = space
            .lead_member_id
            .as_deref()
            .map(|lead_id| resolve_canonical_member(lead_id, None));

        let mut members = Vec::with_capacity(member_conversations.len());
        let mut has_supervisor = false;
        let mut has_lead = false;

        for (member_id, conversation_id) in member_conversations {
            let is_supervisor = bots_by_id
                .get(&member_id)
                .is_some_and(|bot| bot.is_supervisor);
            let role = if is_supervisor {
                has_supervisor = true;
                GroupMemberRole::Supervisor
            } else if resolved_lead_member_id.as_deref() == Some(member_id.as_str()) {
                has_lead = true;
                GroupMemberRole::Lead
            } else {
                GroupMemberRole::Member
            };
            members.push(LegacyGroupMemberSnapshot {
                legacy_member_id: member_id,
                conversation_id,
                role,
            });
        }

        let governance_mode = if has_supervisor {
            GroupGovernanceMode::SupervisorLed
        } else if has_lead {
            GroupGovernanceMode::LeadCoordinated
        } else {
            GroupGovernanceMode::PeerRoundRobin
        };

        let primary_conversation_id = space
            .created_by_conversation_id
            .clone()
            .or_else(|| members.iter().find_map(|m| m.conversation_id.clone()));

        let group_name = if space.name.trim().is_empty() {
            format!("Group {}", take_chars(&space.id, 8))
        } else {
            space.name.trim().to_string()
        };

        groups.push(LegacyGroupSnapshot {
            legacy_space_id: space.id.clone(),
            name: group_name,
            workspace_id: space.workspace_id.clone(),
            lead_member_id: resolved_lead_member_id,
            primary_conversation_id,
            governance_mode,
            members,
            created_at: space.created_at.clone(),
        });
    }

    Ok(LegacyDbSnapshot {
        bots: bots_by_id.into_values().collect(),
        groups,
        already_completed,
        warnings,
    })
}

mod group_chat;
pub use group_chat::LEGACY_GROUP_CHAT_MIGRATED_KEY;

mod helpers;
#[allow(unused_imports)]
use helpers::*;
#[allow(unused_imports)]
pub use helpers::*;

#[cfg(test)]
mod tests;
