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
    let result = sqlx::query(
        "DELETE FROM bot_v2_migration_state WHERE entity_kind = ? AND legacy_id = ?",
    )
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

fn resolve_member_primary_conversation_id(
    member_id: &str,
    thread_members: &[LegacyThreadMemberRow],
    threads_by_id: &HashMap<String, String>,
    space_members: &[LegacySpaceMemberRow],
    agent_members_by_space: &HashMap<String, Vec<&LegacySpaceMemberRow>>,
) -> Option<String> {
    let direct_thread_id = format!("direct:{member_id}");

    // 1. Prefer active direct thread membership.
    if let Some(tm) = thread_members.iter().find(|tm| {
        tm.member_id == member_id
            && tm.status == "active"
            && (tm.thread_id == direct_thread_id
                || threads_by_id
                    .get(&tm.thread_id)
                    .is_some_and(|kind| kind == "direct"))
    }) {
        return Some(tm.conversation_id.clone());
    }

    // 2. Fallback to any direct thread membership regardless of status.
    if let Some(tm) = thread_members.iter().find(|tm| {
        tm.member_id == member_id
            && (tm.thread_id == direct_thread_id
                || threads_by_id
                    .get(&tm.thread_id)
                    .is_some_and(|kind| kind == "direct"))
    }) {
        return Some(tm.conversation_id.clone());
    }

    // 3. Direct / unassigned space seat in collaboration_space_members.
    if let Some(cid) = space_members
        .iter()
        .filter(|s| {
            s.kind == "agent" && s.member_id == member_id && is_direct_space_id(&s.space_id)
        })
        .find_map(|s| s.conversation_id.clone())
    {
        return Some(cid);
    }

    // 4. Single-agent non-group space seat.
    if let Some(cid) = space_members
        .iter()
        .filter(|s| {
            s.kind == "agent"
                && s.member_id == member_id
                && agent_members_by_space
                    .get(&s.space_id)
                    .is_some_and(|list| list.len() == 1)
        })
        .find_map(|s| s.conversation_id.clone())
    {
        return Some(cid);
    }

    // 5. Any conversation attached to this member.
    thread_members
        .iter()
        .find(|tm| tm.member_id == member_id)
        .map(|tm| tm.conversation_id.clone())
        .or_else(|| {
            space_members
                .iter()
                .filter(|s| s.kind == "agent" && s.member_id == member_id)
                .find_map(|s| s.conversation_id.clone())
        })
}

fn take_chars(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

fn normalize_legacy_avatar_json(raw: Option<String>) -> Option<String> {
    let trimmed = normalize_non_empty(raw)?;
    let parsed: Value = serde_json::from_str(&trimmed).ok()?;
    let obj = parsed.as_object()?;
    let has_color = obj.get("color").and_then(Value::as_str).is_some();
    let has_shape = obj.get("shape").and_then(Value::as_str).is_some();
    let has_expression = obj.get("expression").and_then(Value::as_str).is_some();
    if has_color && has_shape && has_expression {
        Some(trimmed)
    } else {
        None
    }
}

fn group_role_rank(role: GroupMemberRole) -> u8 {
    match role {
        GroupMemberRole::Supervisor => 3,
        GroupMemberRole::Lead => 2,
        GroupMemberRole::Member => 1,
    }
}

async fn transfer_bot_references_before_delete(
    pool: &SqlitePool,
    dup_bot_id: &str,
    canonical_bot_id: &str,
) -> Result<(), BotV2DbError> {
    if table_exists(pool, "group_memberships_v2").await? {
        let dup_memberships = GroupMembershipV2Db::list_by_bot(pool, dup_bot_id).await?;
        for mem in dup_memberships {
            let existing_canonical = GroupMembershipV2Db::list_by_group(pool, &mem.group_id)
                .await?
                .into_iter()
                .find(|m| m.bot_id == canonical_bot_id);
            if let Some(existing) = existing_canonical {
                if group_role_rank(mem.role) > group_role_rank(existing.role) {
                    let _ = GroupMembershipV2Db::upsert(
                        pool,
                        UpsertGroupMembershipV2Row {
                            id: existing.id,
                            group_id: existing.group_id,
                            bot_id: existing.bot_id,
                            role: mem.role,
                        },
                    )
                    .await?;
                }
                let _ = GroupMembershipV2Db::delete(pool, &mem.group_id, dup_bot_id).await?;
            } else {
                sqlx::query("UPDATE group_memberships_v2 SET bot_id = ? WHERE id = ?")
                    .bind(canonical_bot_id)
                    .bind(&mem.id)
                    .execute(pool)
                    .await?;
            }
        }
    }

    if table_exists(pool, "bot_items").await? {
        sqlx::query("UPDATE bot_items SET bot_id = ? WHERE bot_id = ?")
            .bind(canonical_bot_id)
            .bind(dup_bot_id)
            .execute(pool)
            .await?;
    }

    if table_exists(pool, "bot_worker_runs").await? {
        sqlx::query("UPDATE bot_worker_runs SET bot_id = ? WHERE bot_id = ?")
            .bind(canonical_bot_id)
            .bind(dup_bot_id)
            .execute(pool)
            .await?;
    }

    if table_exists(pool, "memory_tidy_runs").await? {
        sqlx::query("UPDATE memory_tidy_runs SET bot_id = ? WHERE bot_id = ?")
            .bind(canonical_bot_id)
            .bind(dup_bot_id)
            .execute(pool)
            .await?;
    }

    if table_exists(pool, "bot_connector_bindings").await? {
        let rows = sqlx::query(
            "SELECT id, binding_id FROM bot_connector_bindings
             WHERE owner_kind = 'bot' AND owner_id = ?",
        )
        .bind(dup_bot_id)
        .fetch_all(pool)
        .await?;
        for row in rows {
            let id: String = row.try_get("id")?;
            let binding_id: String = row.try_get("binding_id")?;
            let conflict: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM bot_connector_bindings
                 WHERE owner_kind = 'bot' AND owner_id = ? AND binding_id = ?
                 LIMIT 1",
            )
            .bind(canonical_bot_id)
            .bind(&binding_id)
            .fetch_optional(pool)
            .await?;
            if conflict.is_some() {
                sqlx::query("DELETE FROM bot_connector_bindings WHERE id = ?")
                    .bind(&id)
                    .execute(pool)
                    .await?;
            } else {
                sqlx::query("UPDATE bot_connector_bindings SET owner_id = ? WHERE id = ?")
                    .bind(canonical_bot_id)
                    .bind(&id)
                    .execute(pool)
                    .await?;
            }
        }
    }

    // Re-point single-bot runtime keys in `bot_v2_migration_state` (`entity_kind = 'run'`).
    for prefix in [
        "coordinator_chat:",
        "coordinator_primary_chat:",
        "worker_wake:",
        "connector_offers:",
    ] {
        let dup_key = format!("{prefix}{dup_bot_id}");
        let canonical_key = format!("{prefix}{canonical_bot_id}");
        if get_migration_mapping(pool, MigrationEntityKind::Run, &dup_key)
            .await?
            .is_some()
        {
            if get_migration_mapping(pool, MigrationEntityKind::Run, &canonical_key)
                .await?
                .is_none()
            {
                sqlx::query(
                    "UPDATE bot_v2_migration_state
                     SET legacy_id = ?, v2_id = ?
                     WHERE entity_kind = 'run' AND legacy_id = ?",
                )
                .bind(&canonical_key)
                .bind(canonical_bot_id)
                .bind(&dup_key)
                .execute(pool)
                .await?;
            } else {
                let _ = delete_migration_mapping(pool, MigrationEntityKind::Run, &dup_key).await?;
            }
        }
    }

    // Re-point group chat conversation keys `group_chat_conv:{group_id}:{dup_bot_id}`.
    let dup_group_suffix = format!(":{dup_bot_id}");
    let run_rows = sqlx::query(
        "SELECT legacy_id FROM bot_v2_migration_state
         WHERE entity_kind = 'run' AND legacy_id LIKE 'group_chat_conv:%'",
    )
    .fetch_all(pool)
    .await?;
    for row in run_rows {
        let legacy_id: String = row.try_get("legacy_id")?;
        if let Some(group_prefix) = legacy_id.strip_suffix(&dup_group_suffix) {
            let canonical_key = format!("{group_prefix}:{canonical_bot_id}");
            if get_migration_mapping(pool, MigrationEntityKind::Run, &canonical_key)
                .await?
                .is_none()
            {
                sqlx::query(
                    "UPDATE bot_v2_migration_state
                     SET legacy_id = ?, v2_id = ?
                     WHERE entity_kind = 'run' AND legacy_id = ?",
                )
                .bind(&canonical_key)
                .bind(canonical_bot_id)
                .bind(&legacy_id)
                .execute(pool)
                .await?;
            } else {
                let _ =
                    delete_migration_mapping(pool, MigrationEntityKind::Run, &legacy_id).await?;
            }
        }
    }

    Ok(())
}

/// One-time idempotent repair pass for databases previously migrated before legacy seat and
/// multi-workspace supervisor deduplication landed. Merges duplicate ghost/supervisor bots into
/// their canonical Bot without losing items, worker runs, memberships, connectors, or sessions.
async fn reconcile_legacy_bot_duplicates(
    pool: &SqlitePool,
    snapshot: &LegacyDbSnapshot,
    report: &mut DbMigrationReport,
) -> Result<(), BotV2DbError> {
    if get_migration_mapping(pool, MigrationEntityKind::Run, LEGACY_DEDUP_RECONCILED_KEY)
        .await?
        .is_some()
    {
        return Ok(());
    }

    if !table_exists(pool, "bots").await? {
        return Ok(());
    }

    for bot_snap in &snapshot.bots {
        let canonical_mapping =
            get_migration_mapping(pool, MigrationEntityKind::Bot, &bot_snap.legacy_member_id)
                .await?;
        let canonical_bot = if let Some(mapping) = &canonical_mapping {
            BotDb::get_by_id(pool, &mapping.v2_id).await?
        } else {
            BotDb::get_by_id(pool, &bot_snap.legacy_member_id).await?
        };
        let Some(canonical) = canonical_bot else {
            continue;
        };

        let mut merged_agent = canonical.default_agent_id.clone();
        let mut merged_model = canonical.default_model.clone();
        let mut merged_avatar = canonical.avatar_json.clone();
        let mut promote_supervisor = false;

        for dup_legacy_id in &bot_snap.collapsed_legacy_member_ids {
            let dup_mapping =
                get_migration_mapping(pool, MigrationEntityKind::Bot, dup_legacy_id).await?;
            let dup_v2_id = dup_mapping
                .as_ref()
                .map(|m| m.v2_id.clone())
                .unwrap_or_else(|| dup_legacy_id.clone());

            if dup_v2_id != canonical.id
                && let Some(dup_bot) = BotDb::get_by_id(pool, &dup_v2_id).await?
            {
                transfer_bot_references_before_delete(pool, &dup_bot.id, &canonical.id).await?;

                if dup_bot.is_supervisor == Some(true) {
                    promote_supervisor = true;
                }
                if merged_agent.is_none() {
                    merged_agent = dup_bot.default_agent_id.clone();
                }
                if merged_model.is_none() {
                    merged_model = dup_bot.default_model.clone();
                }
                if merged_avatar.is_none() {
                    merged_avatar = dup_bot.avatar_json.clone();
                }

                // Rewrite any migration rows previously pointing at the deleted duplicate bot.
                let collapsed_meta = json!({
                    "collapsedInto": canonical.id,
                    "reason": "legacy_dedup_v1",
                })
                .to_string();
                sqlx::query(
                    "UPDATE bot_v2_migration_state
                     SET v2_id = ?, primary_conversation_id = NULL, metadata_json = ?
                     WHERE entity_kind = 'bot' AND v2_id = ?",
                )
                .bind(&canonical.id)
                .bind(&collapsed_meta)
                .bind(&dup_bot.id)
                .execute(pool)
                .await?;

                if dup_bot.home_path != canonical.home_path {
                    report
                        .merged_bot_homes
                        .push((dup_bot.home_path.clone(), canonical.home_path.clone()));
                }

                let _ = BotDb::delete(pool, &dup_bot.id).await?;
                report.deduplicated_bots += 1;
            }

            upsert_collapsed_bot_migration_mapping(
                pool,
                dup_legacy_id,
                &canonical.id,
                "legacy_dedup_v1",
            )
            .await?;
        }

        if merged_agent.is_none() {
            merged_agent = bot_snap.agent_id.clone();
        }
        if merged_model.is_none() {
            merged_model = bot_snap.model.clone();
        }
        if merged_avatar.is_none() {
            merged_avatar = bot_snap.avatar_json.clone();
        }
        if bot_snap.is_supervisor && canonical.is_supervisor != Some(true) {
            let another_supervisor_exists: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM bots WHERE is_supervisor = 1 AND id != ? LIMIT 1",
            )
            .bind(&canonical.id)
            .fetch_optional(pool)
            .await?;
            if another_supervisor_exists.is_none() {
                promote_supervisor = true;
            }
        }

        let agent_changed = merged_agent != canonical.default_agent_id;
        let model_changed = merged_model != canonical.default_model;
        let avatar_changed = merged_avatar != canonical.avatar_json;
        let supervisor_changed = promote_supervisor && canonical.is_supervisor != Some(true);

        if agent_changed || model_changed || avatar_changed || supervisor_changed {
            let _ = BotDb::update(
                pool,
                &canonical.id,
                UpdateBotRow {
                    name: None,
                    default_agent_id: agent_changed.then_some(merged_agent),
                    default_model: model_changed.then_some(merged_model),
                    avatar_json: avatar_changed.then_some(merged_avatar),
                    is_supervisor: supervisor_changed.then_some(true),
                    status: None,
                },
            )
            .await?;
        }
    }

    upsert_migration_mapping(
        pool,
        MigrationEntityKind::Run,
        LEGACY_DEDUP_RECONCILED_KEY,
        "completed",
        None,
        &json!({
            "deduplicatedBots": report.deduplicated_bots,
            "mergedBotHomes": report.merged_bot_homes.len(),
        }),
    )
    .await?;

    Ok(())
}

/// Persists the `MIGRATION_RUN_MARKER_KEY = "completed"` marker in `bot_v2_migration_state`.
///
/// Callers performing multi-phase migration (DB + filesystem + Vault) should invoke this only
/// after all phases complete so failed runs are never falsely marked completed.
pub async fn mark_migration_run_completed(
    pool: &SqlitePool,
    metadata: &Value,
) -> Result<(), BotV2DbError> {
    ensure_migration_state_table(pool).await?;
    upsert_migration_mapping(
        pool,
        MigrationEntityKind::Run,
        MIGRATION_RUN_MARKER_KEY,
        "completed",
        None,
        metadata,
    )
    .await
}

/// Idempotently migrates legacy direct Bots and multi-member GroupSpaces in SQLite into
/// `bots`, `group_spaces_v2`, and `group_memberships_v2` without mutating `conversation_events`.
///
/// When `dry_run` is `true`, no tables or rows are created or modified.
pub async fn migrate_legacy_db(
    pool: &SqlitePool,
    bots_root: &Path,
    groups_root: &Path,
    dry_run: bool,
) -> Result<DbMigrationReport, BotV2DbError> {
    migrate_legacy_db_with_options(pool, bots_root, groups_root, dry_run, !dry_run).await
}

/// Same as [`migrate_legacy_db`], allowing multi-phase callers to defer writing the
/// `MIGRATION_RUN_MARKER_KEY = "completed"` marker until filesystem and Vault migration succeed.
pub async fn migrate_legacy_db_with_options(
    pool: &SqlitePool,
    bots_root: &Path,
    groups_root: &Path,
    dry_run: bool,
    write_completion_marker: bool,
) -> Result<DbMigrationReport, BotV2DbError> {
    if !dry_run {
        ensure_bot_v2_schema(pool).await?;
        ensure_migration_state_table(pool).await?;
    }

    let snapshot = scan_legacy_snapshot(pool).await?;
    let has_bots_table = table_exists(pool, "bots").await?;
    let has_groups_table = table_exists(pool, "group_spaces_v2").await?;
    let has_memberships_table = table_exists(pool, "group_memberships_v2").await?;

    let mut report = DbMigrationReport {
        dry_run,
        warnings: snapshot.warnings.clone(),
        ..Default::default()
    };

    if !dry_run && has_bots_table {
        reconcile_legacy_bot_duplicates(pool, &snapshot, &mut report).await?;
    }

    let mut used_bot_slugs: HashSet<String> = if has_bots_table {
        sqlx::query_scalar::<_, String>("SELECT slug FROM bots")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let mut has_existing_supervisor = if has_bots_table {
        sqlx::query_scalar::<_, i64>("SELECT 1 FROM bots WHERE is_supervisor = 1 LIMIT 1")
            .fetch_optional(pool)
            .await?
            .is_some()
    } else {
        false
    };

    let mut used_group_slugs: HashSet<String> = if has_groups_table {
        sqlx::query_scalar::<_, String>("SELECT slug FROM group_spaces_v2")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let mut legacy_to_v2_bot_id: HashMap<String, String> = HashMap::new();

    for bot_snap in &snapshot.bots {
        let existing_mapping =
            get_migration_mapping(pool, MigrationEntityKind::Bot, &bot_snap.legacy_member_id)
                .await?;

        let existing_bot = if let Some(mapping) = &existing_mapping {
            if has_bots_table {
                BotDb::get_by_id(pool, &mapping.v2_id).await?
            } else {
                None
            }
        } else if has_bots_table {
            BotDb::get_by_id(pool, &bot_snap.legacy_member_id).await?
        } else {
            None
        };

        if let Some(existing) = existing_bot {
            if !dry_run && existing_mapping.is_none() {
                upsert_migration_mapping(
                    pool,
                    MigrationEntityKind::Bot,
                    &bot_snap.legacy_member_id,
                    &existing.id,
                    bot_snap.primary_conversation_id.as_deref(),
                    &json!({ "legacyDirectSpaceIds": bot_snap.legacy_direct_space_ids }),
                )
                .await?;
            }
            if !dry_run {
                for alias_id in &bot_snap.collapsed_legacy_member_ids {
                    upsert_collapsed_bot_migration_mapping(
                        pool,
                        alias_id,
                        &existing.id,
                        "legacy_alias",
                    )
                    .await?;
                }
            }
            let preserved_cid = existing_mapping
                .and_then(|m| m.primary_conversation_id)
                .or_else(|| bot_snap.primary_conversation_id.clone());
            if preserved_cid.is_some() {
                report.preserved_conversation_links += 1;
            }
            legacy_to_v2_bot_id.insert(bot_snap.legacy_member_id.clone(), existing.id.clone());
            for alias_id in &bot_snap.collapsed_legacy_member_ids {
                legacy_to_v2_bot_id.insert(alias_id.clone(), existing.id.clone());
            }
            report.skipped_bots += 1;
            report.bot_mappings.push(MigratedBotRecord {
                legacy_member_id: bot_snap.legacy_member_id.clone(),
                bot: existing,
                primary_conversation_id: preserved_cid,
                persona_prompt: bot_snap.persona_prompt.clone(),
                legacy_direct_space_ids: bot_snap.legacy_direct_space_ids.clone(),
                newly_migrated: false,
            });
            continue;
        }

        // If a migration mapping already exists for this legacy bot but the v2 bot row
        // is gone, the user intentionally deleted it after migration — never resurrect it.
        if existing_mapping.is_some() {
            report.skipped_bots += 1;
            continue;
        }

        let slug = allocate_unique_slug(&bot_snap.name, "bot", &mut used_bot_slugs);
        let v2_id = bot_snap.legacy_member_id.clone();
        let home_path = bots_root
            .join(crate::models::bot_v2::bot_home_dir_name(&v2_id))
            .to_string_lossy()
            .into_owned();
        let should_mark_supervisor = bot_snap.is_supervisor && !has_existing_supervisor;

        let bot_record = if dry_run {
            let now = now_rfc3339();
            BotRecord {
                id: v2_id.clone(),
                slug,
                name: bot_snap.name.clone(),
                home_path,
                default_agent_id: bot_snap.agent_id.clone(),
                default_model: bot_snap.model.clone(),
                avatar_json: bot_snap.avatar_json.clone(),
                is_supervisor: Some(should_mark_supervisor),
                status: BotStatus::Active,
                created_at: now.clone(),
                updated_at: now,
                last_message_preview: None,
                last_message_at: None,
            }
        } else {
            let inserted = BotDb::insert(
                pool,
                NewBotRow {
                    id: v2_id.clone(),
                    slug,
                    name: bot_snap.name.clone(),
                    home_path,
                    default_agent_id: bot_snap.agent_id.clone(),
                    default_model: bot_snap.model.clone(),
                    avatar_json: bot_snap.avatar_json.clone(),
                    is_supervisor: should_mark_supervisor,
                    status: BotStatus::Active,
                },
            )
            .await?;
            if should_mark_supervisor {
                has_existing_supervisor = true;
            }
            upsert_migration_mapping(
                pool,
                MigrationEntityKind::Bot,
                &bot_snap.legacy_member_id,
                &inserted.id,
                bot_snap.primary_conversation_id.as_deref(),
                &json!({ "legacyDirectSpaceIds": bot_snap.legacy_direct_space_ids }),
            )
            .await?;
            for alias_id in &bot_snap.collapsed_legacy_member_ids {
                upsert_collapsed_bot_migration_mapping(pool, alias_id, &inserted.id, "legacy_alias")
                    .await?;
            }
            inserted
        };

        if bot_snap.primary_conversation_id.is_some() {
            report.preserved_conversation_links += 1;
        }
        legacy_to_v2_bot_id.insert(bot_snap.legacy_member_id.clone(), bot_record.id.clone());
        for alias_id in &bot_snap.collapsed_legacy_member_ids {
            legacy_to_v2_bot_id.insert(alias_id.clone(), bot_record.id.clone());
        }
        report.migrated_bots += 1;
        report.bot_mappings.push(MigratedBotRecord {
            legacy_member_id: bot_snap.legacy_member_id.clone(),
            bot: bot_record,
            primary_conversation_id: bot_snap.primary_conversation_id.clone(),
            persona_prompt: bot_snap.persona_prompt.clone(),
            legacy_direct_space_ids: bot_snap.legacy_direct_space_ids.clone(),
            newly_migrated: true,
        });
    }

    for group_snap in &snapshot.groups {
        let existing_mapping = get_migration_mapping(
            pool,
            MigrationEntityKind::Group,
            &group_snap.legacy_space_id,
        )
        .await?;

        let existing_group = if let Some(mapping) = &existing_mapping {
            if has_groups_table {
                GroupSpaceV2Db::get_by_id(pool, &mapping.v2_id).await?
            } else {
                None
            }
        } else if has_groups_table {
            GroupSpaceV2Db::get_by_id(pool, &group_snap.legacy_space_id).await?
        } else {
            None
        };

        // If a migration mapping already exists for this legacy group but the v2 group row
        // is gone, the user intentionally deleted it after migration — never resurrect it.
        if existing_group.is_none() && existing_mapping.is_some() {
            report.skipped_groups += 1;
            continue;
        }

        let member_conversations_meta: HashMap<String, String> = group_snap
            .members
            .iter()
            .filter_map(|m| {
                let bot_id = legacy_to_v2_bot_id.get(&m.legacy_member_id)?;
                let cid = m.conversation_id.as_ref()?;
                Some((bot_id.clone(), cid.clone()))
            })
            .collect();

        let (group_record, newly_migrated) = if let Some(existing) = existing_group {
            if !dry_run && existing_mapping.is_none() {
                upsert_migration_mapping(
                    pool,
                    MigrationEntityKind::Group,
                    &group_snap.legacy_space_id,
                    &existing.id,
                    group_snap.primary_conversation_id.as_deref(),
                    &json!({
                        "legacyWorkspaceId": group_snap.workspace_id,
                        "memberConversationIds": member_conversations_meta,
                    }),
                )
                .await?;
            }
            report.skipped_groups += 1;
            (existing, false)
        } else {
            let slug = allocate_unique_slug(&group_snap.name, "group", &mut used_group_slugs);
            let home_path = groups_root.join(&slug).to_string_lossy().into_owned();
            let v2_id = group_snap.legacy_space_id.clone();

            let created = if dry_run {
                let now = now_rfc3339();
                GroupSpaceV2Record {
                    id: v2_id,
                    slug,
                    name: group_snap.name.clone(),
                    home_path,
                    governance_mode: group_snap.governance_mode,
                    tag_hue: None,
                    status: BotStatus::Active,
                    created_at: now.clone(),
                    updated_at: now,
                    last_message_preview: None,
                    last_message_at: None,
                }
            } else {
                let inserted = GroupSpaceV2Db::insert(
                    pool,
                    NewGroupSpaceV2Row {
                        id: v2_id,
                        slug,
                        name: group_snap.name.clone(),
                        home_path,
                        governance_mode: group_snap.governance_mode,
                        tag_hue: None,
                        status: BotStatus::Active,
                    },
                )
                .await?;
                upsert_migration_mapping(
                    pool,
                    MigrationEntityKind::Group,
                    &group_snap.legacy_space_id,
                    &inserted.id,
                    group_snap.primary_conversation_id.as_deref(),
                    &json!({
                        "legacyWorkspaceId": group_snap.workspace_id,
                        "memberConversationIds": member_conversations_meta,
                    }),
                )
                .await?;
                inserted
            };
            report.migrated_groups += 1;
            (created, true)
        };

        let existing_memberships_vec = if has_memberships_table {
            GroupMembershipV2Db::list_by_group(pool, &group_record.id).await?
        } else {
            Vec::new()
        };
        let existing_memberships: HashMap<String, GroupMembershipV2Record> =
            existing_memberships_vec
                .iter()
                .map(|m| (m.bot_id.clone(), m.clone()))
                .collect();

        let should_backfill_memberships =
            newly_migrated || (existing_mapping.is_none() && !snapshot.already_completed);

        let memberships = if should_backfill_memberships {
            let mut migrated = Vec::with_capacity(group_snap.members.len());
            for member in &group_snap.members {
                let Some(v2_bot_id) = legacy_to_v2_bot_id.get(&member.legacy_member_id) else {
                    report.warnings.push(format!(
                        "group `{}` member `{}` could not be resolved to a v2 bot",
                        group_snap.legacy_space_id, member.legacy_member_id
                    ));
                    continue;
                };

                if let Some(existing_mem) = existing_memberships.get(v2_bot_id) {
                    migrated.push(existing_mem.clone());
                    continue;
                }

                let membership_id = deterministic_membership_id(&group_record.id, v2_bot_id);
                let record = if dry_run {
                    let now = now_rfc3339();
                    GroupMembershipV2Record {
                        id: membership_id,
                        group_id: group_record.id.clone(),
                        bot_id: v2_bot_id.clone(),
                        role: member.role,
                        created_at: now.clone(),
                        updated_at: now,
                    }
                } else {
                    GroupMembershipV2Db::upsert(
                        pool,
                        UpsertGroupMembershipV2Row {
                            id: membership_id,
                            group_id: group_record.id.clone(),
                            bot_id: v2_bot_id.clone(),
                            role: member.role,
                        },
                    )
                    .await?
                };
                report.migrated_memberships += 1;
                migrated.push(record);
            }
            migrated
        } else {
            existing_memberships_vec
        };

        let preserved_cid = existing_mapping
            .and_then(|m| m.primary_conversation_id)
            .or_else(|| group_snap.primary_conversation_id.clone());
        if preserved_cid.is_some() {
            report.preserved_conversation_links += 1;
        }

        report.group_mappings.push(MigratedGroupRecord {
            legacy_space_id: group_snap.legacy_space_id.clone(),
            group: group_record,
            primary_conversation_id: preserved_cid,
            memberships,
            newly_migrated,
        });
    }

    report.already_migrated = snapshot.already_completed
        && report.migrated_bots == 0
        && report.migrated_groups == 0
        && report.migrated_memberships == 0
        && report.deduplicated_bots == 0;

    if !dry_run && write_completion_marker {
        mark_migration_run_completed(
            pool,
            &json!({
                "totalBots": report.bot_mappings.len(),
                "totalGroups": report.group_mappings.len(),
                "lastRunMigratedBots": report.migrated_bots,
                "lastRunDeduplicatedBots": report.deduplicated_bots,
                "lastRunMigratedGroups": report.migrated_groups,
                "preservedConversationLinks": report.preserved_conversation_links,
            }),
        )
        .await?;
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use uuid::Uuid;

    use super::*;

    async fn memory_pool(run_full_migrations: bool) -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory sqlite pool");
        if run_full_migrations {
            crate::run_migrations(&pool)
                .await
                .expect("run full migrations");
        } else {
            ensure_bot_v2_schema(&pool)
                .await
                .expect("ensure bot v2 schema");
        }
        pool
    }

    async fn seed_session_with_events(pool: &SqlitePool, session_id: Uuid, message: &str) {
        let workspace_id = Uuid::new_v4();
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(pool)
            .await
            .expect("disable fk for mock session seed");
        sqlx::query(
            "INSERT INTO sessions (id, workspace_id, created_at, updated_at)
             VALUES (?, ?, '2026-10-01 00:00:00', '2026-10-01 00:00:00')",
        )
        .bind(session_id)
        .bind(workspace_id)
        .execute(pool)
        .await
        .expect("insert session");
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(pool)
            .await
            .expect("re-enable fk");

        sqlx::query(
            "INSERT INTO conversation_events
                (id, conversation_id, sequence, source, event_kind, normalized_json, created_at)
             VALUES (?, ?, 1, 'user', 'user_message', ?, '2026-10-01 00:00:01')",
        )
        .bind(Uuid::new_v4())
        .bind(session_id)
        .bind(json!({ "text": message }).to_string())
        .execute(pool)
        .await
        .expect("insert conversation event");
    }

    #[tokio::test]
    async fn fresh_db_without_legacy_tables_is_clean_noop() {
        let pool = memory_pool(false).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let bots_root = tmp.path().join("bots");
        let groups_root = tmp.path().join("groups");

        let dry = migrate_legacy_db(&pool, &bots_root, &groups_root, true)
            .await
            .expect("dry run");
        assert!(dry.dry_run);
        assert_eq!(dry.migrated_bots, 0);
        assert_eq!(dry.migrated_groups, 0);
        assert!(!dry.already_migrated);

        let first = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("first live run");
        assert!(!first.dry_run);
        assert_eq!(first.migrated_bots, 0);
        assert_eq!(first.migrated_groups, 0);
        assert!(!first.already_migrated);

        let second = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("second live run");
        assert!(second.already_migrated);
        assert_eq!(second.migrated_bots, 0);
        assert_eq!(second.migrated_groups, 0);
    }

    #[tokio::test]
    async fn migrates_legacy_bots_groups_and_preserves_conversation_events_idempotently() {
        let pool = memory_pool(true).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let bots_root = tmp.path().join("bots");
        let groups_root = tmp.path().join("groups");

        let conv_master = Uuid::new_v4();
        let conv_reviewer = Uuid::new_v4();
        let conv_group_master = Uuid::new_v4();
        let conv_group_reviewer = Uuid::new_v4();

        seed_session_with_events(&pool, conv_master, "Hello Master Bot").await;
        seed_session_with_events(&pool, conv_reviewer, "Review PR #42").await;
        seed_session_with_events(&pool, conv_group_master, "Release kickoff").await;
        seed_session_with_events(&pool, conv_group_reviewer, "Checklist verified").await;

        // Legacy collaboration_members
        sqlx::query(
            "INSERT INTO collaboration_members
                (id, name, avatar, role_id, agent, model, mode_id, config_values, persona_prompt, is_supervisor, created_at)
             VALUES
                ('mem-master', 'Master Ops', NULL, NULL, 'claude_code', 'claude-sonnet-4-5', NULL, NULL, 'Coordinate releases safely.', 1, '2026-10-01T00:00:00Z'),
                ('mem-reviewer', 'Code Reviewer', NULL, NULL, 'codex', 'gpt-5', NULL, NULL, 'Audit diffs for regressions.', 0, '2026-10-02T00:00:00Z')",
        )
        .execute(&pool)
        .await
        .expect("insert legacy members");

        // Direct threads preserving primary conversation IDs
        sqlx::query(
            "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at)
             VALUES
                ('direct:mem-master', 'direct', 'Master Ops', 'ws-1', '2026-10-01T00:00:00Z'),
                ('direct:mem-reviewer', 'direct', 'Code Reviewer', 'ws-1', '2026-10-02T00:00:00Z'),
                ('space-release-squad', 'group', 'Release Squad', 'ws-1', '2026-10-03T00:00:00Z')",
        )
        .execute(&pool)
        .await
        .expect("insert legacy threads");

        sqlx::query(
            "INSERT INTO collaboration_thread_members
                (thread_id, member_id, conversation_id, status, joined_at)
             VALUES
                ('direct:mem-master', 'mem-master', ?, 'active', '2026-10-01T00:00:00Z'),
                ('direct:mem-reviewer', 'mem-reviewer', ?, 'active', '2026-10-02T00:00:00Z'),
                ('space-release-squad', 'mem-master', ?, 'active', '2026-10-03T00:00:00Z'),
                ('space-release-squad', 'mem-reviewer', ?, 'active', '2026-10-03T00:00:00Z')",
        )
        .bind(conv_master.to_string())
        .bind(conv_reviewer.to_string())
        .bind(conv_group_master.to_string())
        .bind(conv_group_reviewer.to_string())
        .execute(&pool)
        .await
        .expect("insert thread members");

        // Legacy spaces: one direct/unassigned space + one multi-member group space
        sqlx::query(
            "INSERT INTO collaboration_spaces
                (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
             VALUES
                ('unassigned:ws-1', 'ws-1', 'Direct', ?, NULL, '2026-10-01T00:00:00Z'),
                ('space-release-squad', 'ws-1', 'Release Squad', ?, 'mem-reviewer', '2026-10-03T00:00:00Z')",
        )
        .bind(conv_master.to_string())
        .bind(conv_group_master.to_string())
        .execute(&pool)
        .await
        .expect("insert legacy spaces");

        sqlx::query(
            "INSERT INTO collaboration_space_members
                (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
             VALUES
                ('unassigned:ws-1', 'mem-master', ?, 'Master Ops', 'agent', 1),
                ('space-release-squad', 'mem-master', ?, 'Master Ops', 'agent', 1),
                ('space-release-squad', 'mem-reviewer', ?, 'Code Reviewer', 'agent', 1),
                ('space-release-squad', 'user-1', NULL, 'Owner', 'user', 1)",
        )
        .bind(conv_master.to_string())
        .bind(conv_group_master.to_string())
        .bind(conv_group_reviewer.to_string())
        .execute(&pool)
        .await
        .expect("insert space members");

        // 1. Dry-run must preview exact counts without mutating DB tables.
        let dry = migrate_legacy_db(&pool, &bots_root, &groups_root, true)
            .await
            .expect("dry run");
        assert!(dry.dry_run);
        assert_eq!(dry.migrated_bots, 2);
        assert_eq!(dry.migrated_groups, 1);
        assert_eq!(dry.migrated_memberships, 2);
        assert!(
            BotDb::list(&pool, None)
                .await
                .expect("list bots")
                .is_empty()
        );
        assert!(
            GroupSpaceV2Db::list(&pool, None)
                .await
                .expect("list groups")
                .is_empty()
        );

        // 2. First live migration.
        let first = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("first migration");
        assert!(!first.dry_run);
        assert!(!first.already_migrated);
        assert_eq!(first.migrated_bots, 2);
        assert_eq!(first.skipped_bots, 0);
        assert_eq!(first.migrated_groups, 1);
        assert_eq!(first.skipped_groups, 0);
        assert_eq!(first.migrated_memberships, 2);
        assert_eq!(first.preserved_conversation_links, 3);

        let bots = BotDb::list(&pool, None).await.expect("list bots");
        assert_eq!(bots.len(), 2);
        let master = BotDb::get_by_id(&pool, "mem-master")
            .await
            .expect("get master")
            .expect("master exists");
        assert_eq!(master.slug, "master-ops");
        assert_eq!(master.default_agent_id.as_deref(), Some("claude_code"));
        assert_eq!(master.default_model.as_deref(), Some("claude-sonnet-4-5"));

        let groups = GroupSpaceV2Db::list(&pool, None)
            .await
            .expect("list groups");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, "space-release-squad");
        assert_eq!(groups[0].slug, "release-squad");
        assert_eq!(
            groups[0].governance_mode,
            GroupGovernanceMode::SupervisorLed
        );

        let memberships = GroupMembershipV2Db::list_by_group(&pool, "space-release-squad")
            .await
            .expect("memberships");
        assert_eq!(memberships.len(), 2);
        let master_role = memberships
            .iter()
            .find(|m| m.bot_id == "mem-master")
            .expect("master member")
            .role;
        let reviewer_role = memberships
            .iter()
            .find(|m| m.bot_id == "mem-reviewer")
            .expect("reviewer member")
            .role;
        assert_eq!(master_role, GroupMemberRole::Supervisor);
        assert_eq!(reviewer_role, GroupMemberRole::Lead);

        // Preserved primary conversation links + zero loss of conversation_events.
        assert_eq!(
            get_migrated_primary_conversation_id(&pool, MigrationEntityKind::Bot, "mem-master")
                .await
                .expect("master cid")
                .as_deref(),
            Some(conv_master.to_string().as_str())
        );
        assert_eq!(
            get_migrated_primary_conversation_id(&pool, MigrationEntityKind::Bot, "mem-reviewer")
                .await
                .expect("reviewer cid")
                .as_deref(),
            Some(conv_reviewer.to_string().as_str())
        );
        assert_eq!(
            get_migrated_primary_conversation_id(
                &pool,
                MigrationEntityKind::Group,
                "space-release-squad"
            )
            .await
            .expect("group cid")
            .as_deref(),
            Some(conv_group_master.to_string().as_str())
        );

        let event_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_events")
            .fetch_one(&pool)
            .await
            .expect("event count");
        assert_eq!(event_count, 4, "zero conversation_events may be lost");

        // 3. Repeated runs must be strictly idempotent with zero duplicates.
        for _ in 0..3 {
            let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
                .await
                .expect("idempotent rerun");
            assert!(rerun.already_migrated);
            assert_eq!(rerun.migrated_bots, 0);
            assert_eq!(rerun.skipped_bots, 2);
            assert_eq!(rerun.migrated_groups, 0);
            assert_eq!(rerun.skipped_groups, 1);
            assert_eq!(rerun.migrated_memberships, 0);
        }

        assert_eq!(BotDb::list(&pool, None).await.expect("bots").len(), 2);
        assert_eq!(
            GroupSpaceV2Db::list(&pool, None)
                .await
                .expect("groups")
                .len(),
            1
        );
        assert_eq!(
            GroupMembershipV2Db::list_by_group(&pool, "space-release-squad")
                .await
                .expect("memberships")
                .len(),
            2
        );
        let event_count_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_events")
            .fetch_one(&pool)
            .await
            .expect("event count after reruns");
        assert_eq!(event_count_after, 4);
    }

    #[tokio::test]
    async fn legacy_space_members_only_without_members_table_still_migrates_cleanly() {
        let pool = memory_pool(false).await;
        let tmp = tempfile::tempdir().expect("tempdir");

        // Minimal pre-identity legacy schema without collaboration_members / collaboration_threads.
        sqlx::query(
            "CREATE TABLE collaboration_spaces (
                id TEXT PRIMARY KEY NOT NULL,
                workspace_id TEXT NOT NULL,
                name TEXT NOT NULL,
                created_by_conversation_id TEXT,
                created_at TEXT NOT NULL
            );
            CREATE TABLE collaboration_space_members (
                space_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                conversation_id TEXT,
                nickname TEXT NOT NULL,
                kind TEXT NOT NULL,
                visible_to_agents INTEGER NOT NULL
            );",
        )
        .execute(&pool)
        .await
        .expect("create minimal legacy tables");

        sqlx::query(
            "INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, created_at)
             VALUES ('direct_alpha', 'ws-1', 'Alpha Direct', 'conv-alpha', '2026-09-01T00:00:00Z'),
                    ('space-team', 'ws-1', 'Team Room', 'conv-team', '2026-09-02T00:00:00Z');
             INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
             VALUES ('direct_alpha', 'alpha', 'conv-alpha', 'Alpha', 'agent', 1),
                    ('space-team', 'alpha', 'conv-alpha-team', 'Alpha', 'agent', 1),
                    ('space-team', 'beta', 'conv-beta-team', 'Beta', 'agent', 1);",
        )
        .execute(&pool)
        .await
        .expect("seed minimal legacy rows");

        let report = migrate_legacy_db(
            &pool,
            &tmp.path().join("bots"),
            &tmp.path().join("groups"),
            false,
        )
        .await
        .expect("migrate minimal legacy schema");
        assert_eq!(report.migrated_bots, 2);
        assert_eq!(report.migrated_groups, 1);
        assert_eq!(report.migrated_memberships, 2);

        let rerun = migrate_legacy_db(
            &pool,
            &tmp.path().join("bots"),
            &tmp.path().join("groups"),
            false,
        )
        .await
        .expect("rerun minimal legacy schema");
        assert!(rerun.already_migrated);
        assert_eq!(rerun.migrated_bots, 0);
        assert_eq!(rerun.migrated_groups, 0);
        assert_eq!(rerun.skipped_bots, 2);
        assert_eq!(rerun.skipped_groups, 1);
    }

    #[tokio::test]
    async fn handles_multibyte_utf8_ids_without_panicking() {
        let pool = memory_pool(false).await;
        let tmp = tempfile::tempdir().expect("tempdir");

        sqlx::query(
            "CREATE TABLE collaboration_members (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL
            );
            CREATE TABLE collaboration_spaces (
                id TEXT PRIMARY KEY NOT NULL,
                workspace_id TEXT NOT NULL,
                name TEXT NOT NULL,
                created_by_conversation_id TEXT,
                created_at TEXT NOT NULL
            );
            CREATE TABLE collaboration_space_members (
                space_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                conversation_id TEXT,
                nickname TEXT NOT NULL,
                kind TEXT NOT NULL,
                visible_to_agents INTEGER NOT NULL DEFAULT 1
            );
            INSERT INTO collaboration_members (id, name) VALUES ('中文成员甲乙丙丁戊', '');
            INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, created_at)
            VALUES ('中文空间甲乙丙丁戊', 'ws-utf8', '', 'conv-utf8', '2026-09-01T00:00:00Z');
            INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
            VALUES ('中文空间甲乙丙丁戊', '中文成员甲乙丙丁戊', 'conv-m1', '', 'agent', 1),
                   ('中文空间甲乙丙丁戊', '日本語メンバー一二三四', 'conv-m2', '', 'agent', 1);",
        )
        .execute(&pool)
        .await
        .expect("seed utf8 legacy rows");

        let report = migrate_legacy_db(
            &pool,
            &tmp.path().join("bots"),
            &tmp.path().join("groups"),
            false,
        )
        .await
        .expect("migrate multibyte utf8 ids without panic");
        assert_eq!(report.migrated_bots, 2);
        assert_eq!(report.migrated_groups, 1);
        assert!(
            report
                .bot_mappings
                .iter()
                .any(|b| b.bot.name == "Bot 中文成员甲乙丙丁")
        );
        assert_eq!(
            report.group_mappings[0].group.name,
            "Group 中文空间甲乙丙丁"
        );
    }

    #[tokio::test]
    async fn deleted_migrated_bot_and_removed_membership_are_not_resurrected_on_rerun() {
        let pool = memory_pool(false).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let bots_root = tmp.path().join("bots");
        let groups_root = tmp.path().join("groups");

        sqlx::query(
            "CREATE TABLE collaboration_spaces (
                id TEXT PRIMARY KEY NOT NULL,
                workspace_id TEXT NOT NULL,
                name TEXT NOT NULL,
                created_by_conversation_id TEXT,
                created_at TEXT NOT NULL
            );
            CREATE TABLE collaboration_space_members (
                space_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                conversation_id TEXT,
                nickname TEXT NOT NULL,
                kind TEXT NOT NULL,
                visible_to_agents INTEGER NOT NULL
            );
            INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, created_at)
            VALUES ('direct_alpha', 'ws-1', 'Alpha Direct', 'conv-alpha', '2026-09-01T00:00:00Z'),
                   ('space-team', 'ws-1', 'Team Room', 'conv-team', '2026-09-02T00:00:00Z');
            INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
            VALUES ('direct_alpha', 'alpha', 'conv-alpha', 'Alpha', 'agent', 1),
                   ('space-team', 'alpha', 'conv-alpha-team', 'Alpha', 'agent', 1),
                   ('space-team', 'beta', 'conv-beta-team', 'Beta', 'agent', 1);",
        )
        .execute(&pool)
        .await
        .expect("seed legacy rows");

        let first = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("initial migration");
        assert_eq!(first.migrated_bots, 2);
        assert_eq!(first.migrated_groups, 1);
        assert_eq!(first.migrated_memberships, 2);

        // User deletes migrated bot `alpha` (which also cleans its group_memberships_v2 rows).
        assert!(BotDb::delete(&pool, "alpha").await.expect("delete alpha"));
        assert!(BotDb::get_by_id(&pool, "alpha").await.expect("get alpha").is_none());
        let memberships_after_delete = GroupMembershipV2Db::list_by_group(&pool, "space-team")
            .await
            .expect("memberships after delete");
        assert_eq!(memberships_after_delete.len(), 1);
        assert_eq!(memberships_after_delete[0].bot_id, "beta");

        // User also removes `beta` from `space-team` (without deleting `beta`).
        assert!(
            GroupMembershipV2Db::delete(&pool, "space-team", "beta")
                .await
                .expect("remove beta membership")
        );

        // Subsequent server startup runs migrate_legacy_db again: neither the deleted bot
        // nor the removed membership may be resurrected.
        let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("rerun migration after deletion");
        assert!(rerun.already_migrated);
        assert_eq!(rerun.migrated_bots, 0);
        assert_eq!(rerun.migrated_groups, 0);
        assert_eq!(rerun.migrated_memberships, 0);
        assert!(
            BotDb::get_by_id(&pool, "alpha")
                .await
                .expect("alpha still deleted")
                .is_none(),
            "deleted migrated bot must not be resurrected by startup migration"
        );
        assert!(
            GroupMembershipV2Db::list_by_group(&pool, "space-team")
                .await
                .expect("memberships after rerun")
                .is_empty(),
            "removed memberships must not be re-added by startup migration"
        );
    }

    #[tokio::test]
    async fn deduplicates_space_member_seat_uuids_and_collapses_multi_workspace_masters() {
        let pool = memory_pool(true).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let bots_root = tmp.path().join("bots");
        let groups_root = tmp.path().join("groups");

        let conv_master_1 = Uuid::new_v4().to_string();
        let conv_master_2 = Uuid::new_v4().to_string();
        let conv_push = Uuid::new_v4().to_string();
        let conv_ui = Uuid::new_v4().to_string();
        let conv_group_master = Uuid::new_v4().to_string();
        let conv_group_push = Uuid::new_v4().to_string();

        // Two per-workspace Master supervisors + two regular Bots in `collaboration_members`.
        sqlx::query(
            "INSERT INTO collaboration_members
                (id, name, avatar, agent, model, persona_prompt, is_supervisor, created_at)
             VALUES
                ('mem-master-ws1', 'Master', '{\"color\":\"#000000\",\"shape\":\"circle\",\"expression\":\"neutral\"}', 'claude_code', NULL, 'Main supervisor', 1, '2026-11-17T08:00:00Z'),
                ('mem-master-ws2', 'Master', '{\"color\":\"#000000\",\"shape\":\"circle\",\"expression\":\"neutral\"}', 'antigravity', NULL, 'Secondary workspace supervisor', 1, '2026-11-27T03:00:00Z'),
                ('mem-push', '推送专家', '{\"color\":\"#8c8c8c\",\"shape\":\"triangle\",\"expression\":\"neutral\"}', 'antigravity', NULL, 'Daily digest', 0, '2026-11-19T13:00:00Z'),
                ('mem-ui', 'UI大师', '{\"color\":\"#0db49b\",\"shape\":\"droplet\",\"expression\":\"neutral\"}', 'antigravity', NULL, 'UI design', 0, '2026-11-30T10:00:00Z')",
        )
        .execute(&pool)
        .await
        .expect("insert collaboration_members");

        sqlx::query(
            "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at)
             VALUES
                ('direct:mem-master-ws1', 'direct', 'Master', 'ws-1', '2026-11-17T08:00:00Z'),
                ('direct:mem-master-ws2', 'direct', 'Master', 'ws-2', '2026-11-27T03:00:00Z'),
                ('direct:mem-push', 'direct', '推送专家', 'ws-1', '2026-11-19T13:00:00Z'),
                ('direct:mem-ui', 'direct', 'UI大师', 'ws-1', '2026-11-30T10:00:00Z'),
                ('group-research', 'group', '调研与复刻组', 'ws-1', '2026-11-27T13:00:00Z')",
        )
        .execute(&pool)
        .await
        .expect("insert collaboration_threads");

        sqlx::query(
            "INSERT INTO collaboration_thread_members (thread_id, member_id, conversation_id, status, joined_at)
             VALUES
                ('direct:mem-master-ws1', 'mem-master-ws1', ?, 'active', '2026-11-17T08:00:00Z'),
                ('direct:mem-master-ws2', 'mem-master-ws2', ?, 'active', '2026-11-27T03:00:00Z'),
                ('direct:mem-push', 'mem-push', ?, 'active', '2026-11-19T13:00:00Z'),
                ('direct:mem-ui', 'mem-ui', ?, 'active', '2026-11-30T10:00:00Z'),
                ('group-research', 'mem-master-ws1', ?, 'active', '2026-11-27T13:00:00Z'),
                ('group-research', 'mem-push', ?, 'active', '2026-11-27T13:00:00Z')",
        )
        .bind(&conv_master_1)
        .bind(&conv_master_2)
        .bind(&conv_push)
        .bind(&conv_ui)
        .bind(&conv_group_master)
        .bind(&conv_group_push)
        .execute(&pool)
        .await
        .expect("insert collaboration_thread_members");

        sqlx::query(
            "INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
             VALUES ('group-research', 'ws-1', '调研与复刻组', NULL, 'seat-group-master', '2026-11-27T13:00:00Z')",
        )
        .execute(&pool)
        .await
        .expect("insert collaboration_spaces");

        // Legacy per-space seat UUIDs in `collaboration_space_members` (distinct from `collaboration_members.id`,
        // sharing the exact same `conversation_id`s as `collaboration_thread_members`).
        sqlx::query(
            "INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
             VALUES
                ('unassigned:ws-1', 'seat-master-ws1', ?, 'Master', 'agent', 1),
                ('unassigned:ws-2', 'seat-master-ws2', ?, 'Master', 'agent', 1),
                ('unassigned:ws-1', 'seat-push-dm', ?, '推送专家', 'agent', 1),
                ('unassigned:ws-1', 'seat-ui-dm', ?, 'UI大师', 'agent', 1),
                ('group-research', 'seat-group-master', ?, 'Master', 'agent', 1),
                ('group-research', 'seat-group-push', ?, '推送专家', 'agent', 1)",
        )
        .bind(&conv_master_1)
        .bind(&conv_master_2)
        .bind(&conv_push)
        .bind(&conv_ui)
        .bind(&conv_group_master)
        .bind(&conv_group_push)
        .execute(&pool)
        .await
        .expect("insert collaboration_space_members");

        let report = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("fresh migration");
        assert_eq!(report.migrated_bots, 3);
        assert_eq!(report.migrated_groups, 1);
        assert_eq!(report.migrated_memberships, 2);

        let bots = BotDb::list(&pool, None).await.expect("list bots");
        assert_eq!(bots.len(), 3, "must have exactly 1 Master + 2 user bots");

        let master = BotDb::get_by_id(&pool, "mem-master-ws1")
            .await
            .expect("get master")
            .expect("canonical ws1 master chosen");
        assert_eq!(master.is_supervisor, Some(true));
        assert_eq!(master.default_agent_id.as_deref(), Some("claude_code"));
        assert!(master.avatar_json.is_some());

        let push = BotDb::get_by_id(&pool, "mem-push")
            .await
            .expect("get push")
            .expect("push exists");
        assert_eq!(push.is_supervisor, Some(false));
        assert_eq!(push.default_agent_id.as_deref(), Some("antigravity"));
        assert!(push.avatar_json.is_some());

        // Primary conversation lookup must return the DM conversation, never the group seat conversation.
        assert_eq!(
            get_migrated_primary_conversation_id(&pool, MigrationEntityKind::Bot, "mem-push")
                .await
                .expect("push primary conv")
                .as_deref(),
            Some(conv_push.as_str())
        );

        let memberships = GroupMembershipV2Db::list_by_group(&pool, "group-research")
            .await
            .expect("group memberships");
        assert_eq!(memberships.len(), 2, "group must have 2 canonical members, not 4");
        assert!(memberships.iter().any(|m| m.bot_id == "mem-master-ws1" && m.role == GroupMemberRole::Supervisor));
        assert!(memberships.iter().any(|m| m.bot_id == "mem-push" && m.role == GroupMemberRole::Member));

        let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("idempotent rerun");
        assert!(rerun.already_migrated);
        assert_eq!(rerun.migrated_bots, 0);
        assert_eq!(rerun.deduplicated_bots, 0);
        assert_eq!(BotDb::list(&pool, None).await.expect("bots after rerun").len(), 3);
    }

    #[tokio::test]
    async fn reconciles_already_migrated_duplicate_bots_without_losing_references() {
        let pool = memory_pool(true).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let bots_root = tmp.path().join("bots");
        let groups_root = tmp.path().join("groups");

        let conv_master_1 = Uuid::new_v4().to_string();
        let conv_master_2 = Uuid::new_v4().to_string();
        let conv_push = Uuid::new_v4().to_string();
        let conv_group_master = Uuid::new_v4().to_string();
        let conv_group_push = Uuid::new_v4().to_string();
        let conv_v2_coord = Uuid::new_v4().to_string();

        // Seed legacy tables matching a real v1 multi-workspace DB.
        sqlx::query(
            "INSERT INTO collaboration_members (id, name, avatar, agent, is_supervisor, created_at)
             VALUES
                ('mem-master-ws1', 'Master', '{\"color\":\"#000000\",\"shape\":\"circle\",\"expression\":\"neutral\"}', 'claude_code', 1, '2026-11-17T08:00:00Z'),
                ('mem-master-ws2', 'Master', '{\"color\":\"#000000\",\"shape\":\"circle\",\"expression\":\"neutral\"}', 'antigravity', 1, '2026-11-27T03:00:00Z'),
                ('mem-push', '推送专家', '{\"color\":\"#8c8c8c\",\"shape\":\"triangle\",\"expression\":\"neutral\"}', 'antigravity', 0, '2026-11-19T13:00:00Z')",
        )
        .execute(&pool)
        .await
        .expect("seed members");

        sqlx::query(
            "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at)
             VALUES
                ('direct:mem-master-ws1', 'direct', 'Master', 'ws-1', '2026-11-17T08:00:00Z'),
                ('direct:mem-master-ws2', 'direct', 'Master', 'ws-2', '2026-11-27T03:00:00Z'),
                ('direct:mem-push', 'direct', '推送专家', 'ws-1', '2026-11-19T13:00:00Z'),
                ('group-research', 'group', '调研与复刻组', 'ws-1', '2026-11-27T13:00:00Z')",
        )
        .execute(&pool)
        .await
        .expect("seed threads");

        sqlx::query(
            "INSERT INTO collaboration_thread_members (thread_id, member_id, conversation_id, status, joined_at)
             VALUES
                ('direct:mem-master-ws1', 'mem-master-ws1', ?, 'active', '2026-11-17T08:00:00Z'),
                ('direct:mem-master-ws2', 'mem-master-ws2', ?, 'active', '2026-11-27T03:00:00Z'),
                ('direct:mem-push', 'mem-push', ?, 'active', '2026-11-19T13:00:00Z'),
                ('group-research', 'mem-master-ws1', ?, 'active', '2026-11-27T13:00:00Z'),
                ('group-research', 'mem-push', ?, 'active', '2026-11-27T13:00:00Z')",
        )
        .bind(&conv_master_1)
        .bind(&conv_master_2)
        .bind(&conv_push)
        .bind(&conv_group_master)
        .bind(&conv_group_push)
        .execute(&pool)
        .await
        .expect("seed thread members");

        sqlx::query(
            "INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
             VALUES ('group-research', 'ws-1', '调研与复刻组', NULL, 'seat-group-master', '2026-11-27T13:00:00Z')",
        )
        .execute(&pool)
        .await
        .expect("seed spaces");

        sqlx::query(
            "INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
             VALUES
                ('unassigned:ws-2', 'seat-master-ws2', ?, 'Master', 'agent', 1),
                ('unassigned:ws-1', 'seat-push-dm', ?, '推送专家', 'agent', 1),
                ('group-research', 'seat-group-master', ?, 'Master', 'agent', 1),
                ('group-research', 'seat-group-push', ?, '推送专家', 'agent', 1)",
        )
        .bind(&conv_master_2)
        .bind(&conv_push)
        .bind(&conv_group_master)
        .bind(&conv_group_push)
        .execute(&pool)
        .await
        .expect("seed space members");

        // Simulate the buggy pre-fix migration output: 6 duplicate rows in `bots`, ghost seat
        // `seat-master-ws2` marked as supervisor, 4 duplicate rows in `group_memberships_v2`,
        // plus user data (bot_items + coordinator_chat) attached to a duplicate ghost bot.
        ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");
        ensure_migration_state_table(&pool)
            .await
            .expect("migration state");

        for (id, slug, name, agent, is_sup) in [
            ("mem-master-ws1", "master", "Master", Some("claude_code"), false),
            ("mem-master-ws2", "master-2", "Master", Some("antigravity"), false),
            ("seat-master-ws2", "master-3", "Master", None, true),
            ("seat-group-master", "master-4", "Master", None, false),
            ("mem-push", "bot", "推送专家", Some("antigravity"), false),
            ("seat-push-dm", "bot-2", "推送专家", None, false),
            ("seat-group-push", "bot-3", "推送专家", None, false),
        ] {
            BotDb::insert(
                &pool,
                NewBotRow {
                    id: id.to_string(),
                    slug: slug.to_string(),
                    name: name.to_string(),
                    home_path: bots_root.join(id).to_string_lossy().into_owned(),
                    default_agent_id: agent.map(str::to_string),
                    default_model: None,
                    avatar_json: None,
                    is_supervisor: is_sup,
                    status: BotStatus::Active,
                },
            )
            .await
            .expect("insert pre-existing bot");
        }

        for (legacy_id, cid) in [
            ("mem-master-ws1", &conv_master_1),
            ("mem-master-ws2", &conv_master_2),
            ("seat-master-ws2", &conv_master_2),
            ("seat-group-master", &conv_group_master),
            ("mem-push", &conv_push),
            ("seat-push-dm", &conv_push),
            ("seat-group-push", &conv_group_push),
        ] {
            upsert_migration_mapping(
                &pool,
                MigrationEntityKind::Bot,
                legacy_id,
                legacy_id,
                Some(cid),
                &json!({}),
            )
            .await
            .expect("seed bot mapping");
        }

        // Attach a V2 item & coordinator chat to the duplicate ghost bot `seat-push-dm`.
        sqlx::query(
            "INSERT INTO bot_items (id, bot_id, title, summary)
             VALUES ('item-from-dup', 'seat-push-dm', 'Follow up', 'Saved on ghost bot')",
        )
        .execute(&pool)
        .await
        .expect("seed bot_items on dup");
        upsert_migration_mapping(
            &pool,
            MigrationEntityKind::Run,
            "coordinator_chat:seat-push-dm",
            "seat-push-dm",
            Some(&conv_v2_coord),
            &json!({}),
        )
        .await
        .expect("seed coordinator_chat on dup");

        GroupSpaceV2Db::insert(
            &pool,
            NewGroupSpaceV2Row {
                id: "group-research".to_string(),
                slug: "group".to_string(),
                name: "调研与复刻组".to_string(),
                home_path: groups_root.join("group").to_string_lossy().into_owned(),
                governance_mode: GroupGovernanceMode::SupervisorLed,
                tag_hue: None,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("seed group");
        for (bot_id, role) in [
            ("mem-master-ws1", GroupMemberRole::Supervisor),
            ("seat-group-master", GroupMemberRole::Lead),
            ("mem-push", GroupMemberRole::Member),
            ("seat-group-push", GroupMemberRole::Member),
        ] {
            GroupMembershipV2Db::upsert(
                &pool,
                UpsertGroupMembershipV2Row {
                    id: deterministic_membership_id("group-research", bot_id),
                    group_id: "group-research".to_string(),
                    bot_id: bot_id.to_string(),
                    role,
                },
            )
            .await
            .expect("seed group membership");
        }
        mark_migration_run_completed(&pool, &json!({"totalBots": 7}))
            .await
            .expect("mark legacy cutover already done");

        // Running migration on the already-upgraded DB must self-heal cleanly.
        let repaired = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("reconcile duplicates");
        assert!(!repaired.already_migrated);
        assert_eq!(repaired.deduplicated_bots, 5);
        assert_eq!(repaired.merged_bot_homes.len(), 5);

        let bots = BotDb::list(&pool, None).await.expect("list bots");
        assert_eq!(bots.len(), 2, "only canonical Master and 推送专家 should remain");

        let master = BotDb::get_by_id(&pool, "mem-master-ws1")
            .await
            .expect("get master")
            .expect("canonical master");
        assert_eq!(
            master.is_supervisor,
            Some(true),
            "supervisor flag must transfer from deleted ghost master seat"
        );
        assert!(master.avatar_json.is_some(), "avatar_json must be backfilled");

        let push = BotDb::get_by_id(&pool, "mem-push")
            .await
            .expect("get push")
            .expect("canonical push");
        assert!(push.avatar_json.is_some());

        // User item and coordinator chat from the ghost bot must survive on the canonical bot.
        let item_bot_id: String =
            sqlx::query_scalar("SELECT bot_id FROM bot_items WHERE id = 'item-from-dup'")
                .fetch_one(&pool)
                .await
                .expect("item still exists");
        assert_eq!(item_bot_id, "mem-push");
        let transferred_coord = get_migration_mapping(
            &pool,
            MigrationEntityKind::Run,
            "coordinator_chat:mem-push",
        )
        .await
        .expect("coord lookup")
        .expect("coord transferred");
        assert_eq!(
            transferred_coord.primary_conversation_id.as_deref(),
            Some(conv_v2_coord.as_str())
        );

        let memberships = GroupMembershipV2Db::list_by_group(&pool, "group-research")
            .await
            .expect("memberships after repair");
        assert_eq!(memberships.len(), 2);
        assert!(memberships.iter().any(|m| m.bot_id == "mem-master-ws1" && m.role == GroupMemberRole::Supervisor));
        assert!(memberships.iter().any(|m| m.bot_id == "mem-push" && m.role == GroupMemberRole::Member));

        // Subsequent startup must be a clean no-op.
        let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("rerun after repair");
        assert!(rerun.already_migrated);
        assert_eq!(rerun.deduplicated_bots, 0);
        assert_eq!(BotDb::list(&pool, None).await.expect("bots").len(), 2);
    }
}
