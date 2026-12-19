//! Idempotent migration of legacy v0.5.x group chat history (`collaboration_space_messages`)
//! and per-member group conversation bindings into Bot v2 (`group_chat_messages_v2` and
//! `bot_v2_migration_state` `group_chat_conv:{group_id}:{bot_id}` entries).
//!
//! Legacy `collaboration_space_messages` and `sessions` rows are never deleted or mutated.
//! Already-migrated Bot v2 databases that have new post-migration messages or active
//! `group_chat_conv:*` bindings are safely backfilled in chronological order without
//! overwriting or duplicating post-migration data.

use std::collections::{HashMap, HashSet};

use api_types::bot_v2::{GROUP_INTERNAL_EVENT_SENDER, GroupChatDispatchedTurn};
use chrono::{DateTime, NaiveDateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use super::{
    DbMigrationReport, LegacyDbSnapshot, LegacyGroupSnapshot, MigrationEntityKind,
    derive_migration_slug, get_migration_mapping, list_migration_mappings_by_kind,
    normalize_non_empty, now_rfc3339, table_columns, table_exists, upsert_migration_mapping,
};
use crate::models::bot_v2::BotV2DbError;

/// Well-known `legacy_id` key recording that legacy group chat messages and member group
/// conversation bindings have been backfilled into Bot v2.
pub const LEGACY_GROUP_CHAT_MIGRATED_KEY: &str = "bot_v2_legacy_group_chat_v1";

/// Key prefix matching `crates/server/src/bot_runtime/mod.rs` (`GROUP_CHAT_CONV_KEY_PREFIX`).
const GROUP_CHAT_CONV_KEY_PREFIX: &str = "group_chat_conv:";

/// Maximum distance (in grouped entries) over which an agent reply with an explicit
/// `reply_to` / `root_id` attaches retroactively to an earlier user entry. Beyond this window,
/// the reply is emitted at its own chronological timestamp as a standalone internal-event entry.
const MAX_RETROACTIVE_ATTACH_WINDOW: usize = 4;

#[derive(Debug, Clone)]
struct LegacySpaceMessageRow {
    id: String,
    seq: i64,
    envelope_json: String,
    created_at: String,
    origin: Option<String>,
    root_id: Option<String>,
}

#[derive(Debug, Clone)]
struct ParsedLegacyEnvelope {
    id: Option<String>,
    sender: String,
    content: String,
    reply_to: Option<String>,
    published: Option<String>,
    conversation_id: Option<String>,
    has_space_event: bool,
}

#[derive(Debug, Clone)]
struct MigratedGroupChatEntry {
    id: String,
    sender_name: Option<String>,
    content: String,
    routed_bot_ids: Vec<String>,
    dispatched_turns: Vec<GroupChatDispatchedTurn>,
    created_at: String,
    is_user_entry: bool,
}

fn is_person_ref(raw: &str) -> bool {
    let trimmed = raw.trim().trim_start_matches('@').trim();
    trimmed.eq_ignore_ascii_case("user")
        || trimmed.eq_ignore_ascii_case("person")
        || trimmed.eq_ignore_ascii_case("you")
        || trimmed == "你"
        || trimmed == "用户"
        || trimmed == "我"
}

fn decode_legacy_actor(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix("agent:")
        .map(str::trim)
        .filter(|rest| !rest.is_empty())
        .unwrap_or(trimmed);
    without_prefix.trim_start_matches('@').trim().to_string()
}

fn first_nonempty_str(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        let Some(raw) = value.get(*key).and_then(Value::as_str) else {
            continue;
        };
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn parse_legacy_envelope(value: &Value) -> ParsedLegacyEnvelope {
    let id = first_nonempty_str(value, &["id"]);
    let sender = if let Some(raw) = first_nonempty_str(value, &["sender"]) {
        decode_legacy_actor(&raw)
    } else if let Some(actor) = value.get("actor") {
        match actor {
            Value::String(text) => decode_legacy_actor(text),
            Value::Object(obj) => obj
                .get("name")
                .or_else(|| obj.get("preferredUsername"))
                .or_else(|| obj.get("id"))
                .and_then(Value::as_str)
                .map(decode_legacy_actor)
                .unwrap_or_default(),
            _ => String::new(),
        }
    } else {
        String::new()
    };
    let content = value
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let reply_to = first_nonempty_str(value, &["reply_to", "inReplyTo"]);
    let published = first_nonempty_str(value, &["published"]);
    let conversation_id = first_nonempty_str(value, &["conversation_id", "conversationId"]);
    let has_space_event = value.get("spaceEvent").is_some();

    ParsedLegacyEnvelope {
        id,
        sender,
        content,
        reply_to,
        published,
        conversation_id,
        has_space_event,
    }
}

fn leading_pass_token_len(s: &str) -> Option<usize> {
    if let Some(prefix) = s.get(..6)
        && prefix.eq_ignore_ascii_case("[PASS]")
    {
        return Some(6);
    }
    let tick_count = s.bytes().take_while(|&b| b == b'`').count();
    if tick_count == 0 {
        return None;
    }
    let after_open = &s[tick_count..];
    let ws_before = after_open.len() - after_open.trim_start().len();
    let inner = &after_open[ws_before..];
    if let Some(token) = inner.get(..6)
        && token.eq_ignore_ascii_case("[PASS]")
    {
        let after_token = &inner[6..];
        let ws_after = after_token.len() - after_token.trim_start().len();
        let close = &after_token[ws_after..];
        let close_ticks = close.bytes().take_while(|&b| b == b'`').count();
        if close_ticks == tick_count {
            return Some(tick_count + ws_before + 6 + ws_after + close_ticks);
        }
    }
    None
}

fn trailing_pass_token_len(s: &str) -> Option<usize> {
    if s.len() >= 6
        && let Some(suffix) = s.get(s.len() - 6..)
        && suffix.eq_ignore_ascii_case("[PASS]")
    {
        return Some(6);
    }
    let close_ticks = s.bytes().rev().take_while(|&b| b == b'`').count();
    if close_ticks == 0 {
        return None;
    }
    let before_close = &s[..s.len() - close_ticks];
    let trimmed_end = before_close.trim_end();
    let ws_after = before_close.len() - trimmed_end.len();
    if trimmed_end.len() >= 6
        && let Some(token) = trimmed_end.get(trimmed_end.len() - 6..)
        && token.eq_ignore_ascii_case("[PASS]")
    {
        let before_token = &trimmed_end[..trimmed_end.len() - 6];
        let trimmed_before = before_token.trim_end();
        let ws_before = before_token.len() - trimmed_before.len();
        let open_ticks = trimmed_before
            .bytes()
            .rev()
            .take_while(|&b| b == b'`')
            .count();
        if open_ticks == close_ticks {
            return Some(open_ticks + ws_before + 6 + ws_after + close_ticks);
        }
    }
    None
}

fn strip_stray_pass_tokens(text: &str) -> &str {
    let mut s = text.trim();
    loop {
        if let Some(len) = leading_pass_token_len(s) {
            let rest = s[len..].trim_start();
            if rest.is_empty() {
                return s;
            }
            s = rest;
            continue;
        }
        if let Some(len) = trailing_pass_token_len(s) {
            let rest = s[..s.len() - len].trim_end();
            if rest.is_empty() {
                return s;
            }
            s = rest;
            continue;
        }
        break;
    }
    s
}

fn is_pass_token(text: &str) -> bool {
    let cleaned = strip_stray_pass_tokens(text);
    !cleaned.is_empty() && leading_pass_token_len(cleaned) == Some(cleaned.len())
}

/// Normalizes any RFC3339 or SQLite UTC datetime string into canonical millisecond-precision
/// UTC RFC3339 (`YYYY-MM-DDTHH:MM:SS.sssZ`), matching `group_chat_messages_v2.created_at` so
/// lexicographical `ORDER BY created_at ASC` sorts migrated messages cleanly before new rows.
pub(super) fn normalize_legacy_timestamp(published: Option<&str>, row_created_at: &str) -> String {
    for candidate in [published, Some(row_created_at)]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(dt) = DateTime::parse_from_rfc3339(candidate) {
            return dt
                .with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Millis, true);
        }
        for fmt in [
            "%Y-%m-%d %H:%M:%S%.f",
            "%Y-%m-%d %H:%M:%S",
            "%Y-%m-%dT%H:%M:%S%.f",
            "%Y-%m-%dT%H:%M:%S",
        ] {
            if let Ok(naive) = NaiveDateTime::parse_from_str(candidate, fmt) {
                return naive
                    .and_utc()
                    .to_rfc3339_opts(SecondsFormat::Millis, true);
            }
        }
    }
    now_rfc3339()
}

fn deterministic_legacy_group_message_id(group_id: &str, seq: i64) -> String {
    format!("legacy-group-msg:{group_id}:{:010}", seq.max(0))
}

async fn session_exists_and_active(
    pool: &SqlitePool,
    conv_uuid: Uuid,
    has_deleted_at: bool,
) -> Result<bool, BotV2DbError> {
    let sql = if has_deleted_at {
        "SELECT 1 FROM sessions WHERE id = ? AND deleted_at IS NULL LIMIT 1"
    } else {
        "SELECT 1 FROM sessions WHERE id = ? LIMIT 1"
    };
    let present: Option<i64> = sqlx::query_scalar(sql)
        .bind(conv_uuid)
        .fetch_optional(pool)
        .await?;
    Ok(present.is_some())
}

/// Migrates legacy per-member group conversation links (`group_chat_conv:{group_id}:{bot_id}`)
/// and legacy group chat history (`collaboration_space_messages` -> `group_chat_messages_v2`).
pub(super) async fn migrate_legacy_group_chat_history(
    pool: &SqlitePool,
    snapshot: &LegacyDbSnapshot,
    legacy_to_v2_bot_id: &HashMap<String, String>,
    report: &mut DbMigrationReport,
    dry_run: bool,
) -> Result<(), BotV2DbError> {
    let has_state_table = table_exists(pool, "bot_v2_migration_state").await?;
    let already_backfilled = if has_state_table {
        get_migration_mapping(pool, MigrationEntityKind::Run, LEGACY_GROUP_CHAT_MIGRATED_KEY)
            .await?
            .is_some()
    } else {
        false
    };
    let has_newly_migrated_groups = report.group_mappings.iter().any(|g| g.newly_migrated);
    if already_backfilled && !has_newly_migrated_groups {
        return Ok(());
    }

    if report.group_mappings.is_empty() {
        if !dry_run && has_state_table && !already_backfilled {
            upsert_migration_mapping(
                pool,
                MigrationEntityKind::Run,
                LEGACY_GROUP_CHAT_MIGRATED_KEY,
                "completed",
                None,
                &json!({
                    "migratedGroupChatMessages": 0,
                    "migratedGroupMemberConversations": 0,
                }),
            )
            .await?;
        }
        return Ok(());
    }

    let group_snap_by_legacy_id: HashMap<&str, &LegacyGroupSnapshot> = snapshot
        .groups
        .iter()
        .map(|g| (g.legacy_space_id.as_str(), g))
        .collect();

    // Phase A: Seed `group_chat_conv:{group_id}:{bot_id}` for each migrated group member's
    // legacy group conversation without overwriting active post-migration sessions or leaking
    // any Bot's 1-on-1 DM conversation into a group.
    if table_exists(pool, "sessions").await? {
        let session_cols = table_columns(pool, "sessions").await?;
        let has_deleted_at = session_cols.contains("deleted_at");

        let mut bot_dm_conv_ids: HashSet<String> = HashSet::new();
        for bot_entry in &report.bot_mappings {
            if bot_entry.newly_migrated
                && let Some(cid) = bot_entry.primary_conversation_id.as_deref()
                && let Ok(uuid) = Uuid::parse_str(cid.trim())
            {
                bot_dm_conv_ids.insert(uuid.to_string());
            }
        }
        if has_state_table {
            for mapping in list_migration_mappings_by_kind(pool, MigrationEntityKind::Bot).await? {
                if let Some(cid) = mapping.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(cid.trim())
                {
                    bot_dm_conv_ids.insert(uuid.to_string());
                }
            }
        }

        let mut used_group_conv_ids: HashSet<String> = HashSet::new();
        if has_state_table {
            for mapping in list_migration_mappings_by_kind(pool, MigrationEntityKind::Run).await? {
                if let Some(cid) = mapping.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(cid.trim())
                {
                    if mapping.legacy_id.starts_with(GROUP_CHAT_CONV_KEY_PREFIX) {
                        used_group_conv_ids.insert(uuid.to_string());
                    } else if mapping.legacy_id.starts_with("coordinator_chat:") {
                        bot_dm_conv_ids.insert(uuid.to_string());
                    }
                }
            }
        }

        for group_entry in &report.group_mappings {
            let Some(group_snap) = group_snap_by_legacy_id.get(group_entry.legacy_space_id.as_str())
            else {
                continue;
            };
            for member in &group_snap.members {
                let Some(v2_bot_id) = legacy_to_v2_bot_id.get(&member.legacy_member_id) else {
                    continue;
                };
                let Some(raw_cid) = member.conversation_id.as_deref() else {
                    continue;
                };
                let Ok(conv_uuid) = Uuid::parse_str(raw_cid.trim()) else {
                    continue;
                };
                let normalized_cid = conv_uuid.to_string();
                let group_conv_key = format!(
                    "{GROUP_CHAT_CONV_KEY_PREFIX}{}:{v2_bot_id}",
                    group_entry.group.id
                );

                // Never overwrite an already-established group conversation mapping.
                if has_state_table
                    && get_migration_mapping(pool, MigrationEntityKind::Run, &group_conv_key)
                        .await?
                        .is_some()
                {
                    continue;
                }

                // Never bind a Bot's 1-on-1 DM conversation or duplicate an already-bound group session.
                if bot_dm_conv_ids.contains(&normalized_cid)
                    || used_group_conv_ids.contains(&normalized_cid)
                {
                    continue;
                }

                if !session_exists_and_active(pool, conv_uuid, has_deleted_at).await? {
                    continue;
                }

                if !dry_run {
                    upsert_migration_mapping(
                        pool,
                        MigrationEntityKind::Run,
                        &group_conv_key,
                        v2_bot_id,
                        Some(&normalized_cid),
                        &json!({
                            "kind": "bot_group_chat",
                            "groupId": group_entry.group.id,
                            "sessionId": Value::Null,
                            "botId": v2_bot_id,
                            "migratedFromLegacySpaceId": group_entry.legacy_space_id,
                        }),
                    )
                    .await?;
                }
                used_group_conv_ids.insert(normalized_cid);
                report.migrated_group_member_conversations += 1;
            }
        }
    }

    // Phase B: Migrate `collaboration_space_messages` into `group_chat_messages_v2`.
    let has_legacy_messages = table_exists(pool, "collaboration_space_messages").await?;
    let has_v2_messages = table_exists(pool, "group_chat_messages_v2").await?;
    if has_legacy_messages && (dry_run || has_v2_messages) {
        let msg_cols = table_columns(pool, "collaboration_space_messages").await?;
        let origin_expr = if msg_cols.contains("origin") {
            "origin"
        } else {
            "NULL AS origin"
        };
        let root_id_expr = if msg_cols.contains("root_id") {
            "root_id"
        } else {
            "NULL AS root_id"
        };
        let select_messages_sql = format!(
            "SELECT id, seq, envelope_json, created_at, {origin_expr}, {root_id_expr}
             FROM collaboration_space_messages
             WHERE space_id = ?
             ORDER BY seq ASC, created_at ASC, id ASC"
        );

        let mut bot_name_by_v2_id: HashMap<String, String> = HashMap::new();
        let mut global_name_to_v2_bot_id: HashMap<String, String> = HashMap::new();
        let mut global_conv_to_v2_bot_id: HashMap<String, String> = HashMap::new();
        for bot_entry in &report.bot_mappings {
            let bot = &bot_entry.bot;
            bot_name_by_v2_id.insert(bot.id.clone(), bot.name.clone());
            let name_key = bot.name.trim().to_lowercase();
            if !name_key.is_empty() {
                global_name_to_v2_bot_id
                    .entry(name_key)
                    .or_insert_with(|| bot.id.clone());
            }
            let slug_key = bot.slug.trim().to_lowercase();
            if !slug_key.is_empty() {
                global_name_to_v2_bot_id
                    .entry(slug_key)
                    .or_insert_with(|| bot.id.clone());
            }
            if let Some(cid) = bot_entry.primary_conversation_id.as_deref()
                && let Ok(uuid) = Uuid::parse_str(cid.trim())
            {
                global_conv_to_v2_bot_id
                    .entry(uuid.to_string())
                    .or_insert_with(|| bot.id.clone());
            }
        }

        // Preload historical `collaboration_space_members` seats (including nicknames and
        // conversation_ids) so we can resolve legacy agent replies accurately even if a Bot
        // was renamed or collapsed during migration.
        let mut space_seat_conv_to_bot: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut space_seat_name_to_bot: HashMap<String, HashMap<String, String>> = HashMap::new();
        if table_exists(pool, "collaboration_space_members").await? {
            let seat_cols = table_columns(pool, "collaboration_space_members").await?;
            let member_id_expr = if seat_cols.contains("member_id") {
                "member_id"
            } else {
                "id AS member_id"
            };
            let nickname_expr = if seat_cols.contains("nickname") {
                "nickname"
            } else {
                "'' AS nickname"
            };
            let conv_expr = if seat_cols.contains("conversation_id") {
                "conversation_id"
            } else {
                "NULL AS conversation_id"
            };
            let kind_expr = if seat_cols.contains("kind") {
                "kind"
            } else {
                "'agent' AS kind"
            };
            let seat_sql = format!(
                "SELECT space_id, {member_id_expr}, {nickname_expr}, {conv_expr}, {kind_expr}
                 FROM collaboration_space_members"
            );
            let seat_rows = sqlx::query(&seat_sql).fetch_all(pool).await?;
            for row in seat_rows {
                let kind: String = row.try_get("kind")?;
                if kind.trim() != "agent" {
                    continue;
                }
                let space_id: String = row.try_get("space_id")?;
                let member_id: String = row.try_get("member_id")?;
                let nickname: String = row.try_get("nickname")?;
                let conv_id = normalize_non_empty(row.try_get("conversation_id")?);
                let resolved_bot_id = legacy_to_v2_bot_id
                    .get(&member_id)
                    .cloned()
                    .or_else(|| {
                        conv_id
                            .as_deref()
                            .and_then(|cid| Uuid::parse_str(cid).ok())
                            .and_then(|u| global_conv_to_v2_bot_id.get(&u.to_string()).cloned())
                    })
                    .or_else(|| {
                        let key = nickname.trim().to_lowercase();
                        (!key.is_empty())
                            .then(|| global_name_to_v2_bot_id.get(&key).cloned())
                            .flatten()
                    });
                let Some(v2_bot_id) = resolved_bot_id else {
                    continue;
                };
                if let Some(cid) = conv_id {
                    let norm_cid = Uuid::parse_str(&cid)
                        .map(|u| u.to_string())
                        .unwrap_or(cid);
                    space_seat_conv_to_bot
                        .entry(space_id.clone())
                        .or_default()
                        .insert(norm_cid, v2_bot_id.clone());
                }
                let nick_key = nickname.trim().to_lowercase();
                if !nick_key.is_empty() {
                    space_seat_name_to_bot
                        .entry(space_id)
                        .or_default()
                        .insert(nick_key, v2_bot_id);
                }
            }
        }

        let has_session_id_col = if has_v2_messages {
            table_columns(pool, "group_chat_messages_v2")
                .await?
                .contains("session_id")
        } else {
            true
        };

        for group_entry in &report.group_mappings {
            let raw_rows = sqlx::query(&select_messages_sql)
                .bind(&group_entry.legacy_space_id)
                .fetch_all(pool)
                .await?;
            if raw_rows.is_empty() {
                continue;
            }

            let mut legacy_rows = Vec::with_capacity(raw_rows.len());
            for row in raw_rows {
                legacy_rows.push(LegacySpaceMessageRow {
                    id: row.try_get("id")?,
                    seq: row.try_get("seq")?,
                    envelope_json: row.try_get("envelope_json")?,
                    created_at: row.try_get("created_at")?,
                    origin: normalize_non_empty(row.try_get("origin")?),
                    root_id: normalize_non_empty(row.try_get("root_id")?),
                });
            }

            let mut group_conv_to_bot = space_seat_conv_to_bot
                .get(&group_entry.legacy_space_id)
                .cloned()
                .unwrap_or_default();
            let mut group_name_to_bot = space_seat_name_to_bot
                .get(&group_entry.legacy_space_id)
                .cloned()
                .unwrap_or_default();
            if let Some(group_snap) = group_snap_by_legacy_id.get(group_entry.legacy_space_id.as_str())
            {
                for member in &group_snap.members {
                    let Some(v2_bot_id) = legacy_to_v2_bot_id.get(&member.legacy_member_id) else {
                        continue;
                    };
                    if let Some(cid) = member.conversation_id.as_deref() {
                        let norm_cid = Uuid::parse_str(cid.trim())
                            .map(|u| u.to_string())
                            .unwrap_or_else(|_| cid.trim().to_string());
                        group_conv_to_bot.insert(norm_cid, v2_bot_id.clone());
                    }
                    if let Some(bot_name) = bot_name_by_v2_id.get(v2_bot_id) {
                        let key = bot_name.trim().to_lowercase();
                        if !key.is_empty() {
                            group_name_to_bot
                                .entry(key)
                                .or_insert_with(|| v2_bot_id.clone());
                        }
                    }
                }
            }

            let grouped_entries = group_legacy_space_messages(
                &group_entry.group.id,
                &legacy_rows,
                &group_conv_to_bot,
                &global_conv_to_v2_bot_id,
                &group_name_to_bot,
                &global_name_to_v2_bot_id,
                &bot_name_by_v2_id,
                &mut report.warnings,
            );

            for entry in grouped_entries {
                if dry_run {
                    let already_exists = if has_v2_messages {
                        sqlx::query_scalar::<_, i64>(
                            "SELECT 1 FROM group_chat_messages_v2 WHERE id = ? LIMIT 1",
                        )
                        .bind(&entry.id)
                        .fetch_optional(pool)
                        .await?
                        .is_some()
                    } else {
                        false
                    };
                    if !already_exists {
                        report.migrated_group_chat_messages += 1;
                    }
                    continue;
                }

                let routed_json = serde_json::to_string(&entry.routed_bot_ids).map_err(|err| {
                    BotV2DbError::InvalidRow {
                        column: "group_chat_messages_v2.routed_bot_ids_json",
                        reason: err.to_string(),
                    }
                })?;
                let turns_json =
                    serde_json::to_string(&entry.dispatched_turns).map_err(|err| {
                        BotV2DbError::InvalidRow {
                            column: "group_chat_messages_v2.dispatched_turns_json",
                            reason: err.to_string(),
                        }
                    })?;

                let result = if has_session_id_col {
                    sqlx::query(
                        "INSERT OR IGNORE INTO group_chat_messages_v2
                            (id, group_id, session_id, sender_name, content, routed_bot_ids_json, dispatched_turns_json, created_at)
                         VALUES (?, ?, NULL, ?, ?, ?, ?, ?)",
                    )
                    .bind(&entry.id)
                    .bind(&group_entry.group.id)
                    .bind(&entry.sender_name)
                    .bind(&entry.content)
                    .bind(&routed_json)
                    .bind(&turns_json)
                    .bind(&entry.created_at)
                    .execute(pool)
                    .await?
                } else {
                    sqlx::query(
                        "INSERT OR IGNORE INTO group_chat_messages_v2
                            (id, group_id, sender_name, content, routed_bot_ids_json, dispatched_turns_json, created_at)
                         VALUES (?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&entry.id)
                    .bind(&group_entry.group.id)
                    .bind(&entry.sender_name)
                    .bind(&entry.content)
                    .bind(&routed_json)
                    .bind(&turns_json)
                    .bind(&entry.created_at)
                    .execute(pool)
                    .await?
                };

                if result.rows_affected() > 0 {
                    report.migrated_group_chat_messages += 1;
                }
            }
        }
    }

    if !dry_run && has_state_table {
        upsert_migration_mapping(
            pool,
            MigrationEntityKind::Run,
            LEGACY_GROUP_CHAT_MIGRATED_KEY,
            "completed",
            None,
            &json!({
                "migratedGroupChatMessages": report.migrated_group_chat_messages,
                "migratedGroupMemberConversations": report.migrated_group_member_conversations,
            }),
        )
        .await?;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn group_legacy_space_messages(
    v2_group_id: &str,
    rows: &[LegacySpaceMessageRow],
    group_conv_to_bot: &HashMap<String, String>,
    global_conv_to_bot: &HashMap<String, String>,
    group_name_to_bot: &HashMap<String, String>,
    global_name_to_bot: &HashMap<String, String>,
    bot_name_by_v2_id: &HashMap<String, String>,
    warnings: &mut Vec<String>,
) -> Vec<MigratedGroupChatEntry> {
    let mut entries: Vec<MigratedGroupChatEntry> = Vec::new();
    let mut msg_id_to_entry_idx: HashMap<String, usize> = HashMap::new();
    let mut last_user_entry_idx: Option<usize> = None;

    for row in rows {
        let parsed_value: Value = match serde_json::from_str(&row.envelope_json) {
            Ok(val) => val,
            Err(err) => {
                warnings.push(format!(
                    "skipped malformed legacy group message `{}` in group `{v2_group_id}`: {err}",
                    row.id
                ));
                continue;
            }
        };

        let envelope = parse_legacy_envelope(&parsed_value);
        if envelope.has_space_event {
            continue;
        }

        let effective_origin = match row.origin.as_deref() {
            Some(origin) => origin.trim().to_ascii_lowercase(),
            None => {
                if envelope.sender.eq_ignore_ascii_case("system") {
                    "system".to_string()
                } else if envelope.sender.is_empty() || is_person_ref(&envelope.sender) {
                    "user".to_string()
                } else {
                    "agent".to_string()
                }
            }
        };

        if effective_origin == "system" {
            continue;
        }

        let normalized_ts =
            normalize_legacy_timestamp(envelope.published.as_deref(), &row.created_at);

        if effective_origin == "user" {
            if envelope.content.trim().is_empty() {
                continue;
            }
            let sender_name = if envelope.sender.is_empty()
                || is_person_ref(&envelope.sender)
                || envelope.sender == GROUP_INTERNAL_EVENT_SENDER
            {
                Some("You".to_string())
            } else {
                Some(envelope.sender.clone())
            };
            let idx = entries.len();
            entries.push(MigratedGroupChatEntry {
                id: deterministic_legacy_group_message_id(v2_group_id, row.seq),
                sender_name,
                content: envelope.content,
                routed_bot_ids: Vec::new(),
                dispatched_turns: Vec::new(),
                created_at: normalized_ts,
                is_user_entry: true,
            });
            last_user_entry_idx = Some(idx);
            msg_id_to_entry_idx.insert(row.id.clone(), idx);
            if let Some(env_id) = envelope.id
                && env_id != row.id
            {
                msg_id_to_entry_idx.insert(env_id, idx);
            }
            continue;
        }

        // Agent / member reply row.
        let cleaned = strip_stray_pass_tokens(&envelope.content);
        if is_pass_token(cleaned) || cleaned.trim().is_empty() {
            continue;
        }

        let norm_conv_id = envelope.conversation_id.as_deref().map(|raw| {
            Uuid::parse_str(raw.trim())
                .map(|u| u.to_string())
                .unwrap_or_else(|_| raw.trim().to_string())
        });
        let sender_lower = envelope.sender.trim().to_lowercase();

        let bot_id = norm_conv_id
            .as_deref()
            .and_then(|cid| group_conv_to_bot.get(cid))
            .or_else(|| {
                norm_conv_id
                    .as_deref()
                    .and_then(|cid| global_conv_to_bot.get(cid))
            })
            .or_else(|| {
                (!sender_lower.is_empty())
                    .then(|| group_name_to_bot.get(&sender_lower))
                    .flatten()
            })
            .or_else(|| {
                (!sender_lower.is_empty())
                    .then(|| global_name_to_bot.get(&sender_lower))
                    .flatten()
            })
            .cloned()
            .unwrap_or_else(|| {
                format!(
                    "legacy-member:{}",
                    derive_migration_slug(&envelope.sender, "agent")
                )
            });

        let fallback_sender_name = if !envelope.sender.is_empty() {
            Some(envelope.sender.clone())
        } else {
            bot_name_by_v2_id.get(&bot_id).cloned()
        };

        let turn = GroupChatDispatchedTurn {
            bot_id: bot_id.clone(),
            conversation_id: norm_conv_id.unwrap_or_default(),
            turn_id: format!("legacy-msg:{}", row.id),
            fallback_content: Some(cleaned.to_string()),
            fallback_sender_name,
        };

        let explicit_target = envelope
            .reply_to
            .as_deref()
            .and_then(|id| msg_id_to_entry_idx.get(id).copied())
            .or_else(|| {
                row.root_id
                    .as_deref()
                    .and_then(|id| msg_id_to_entry_idx.get(id).copied())
            });

        let attach_target = match explicit_target {
            Some(target_idx)
                if entries
                    .get(target_idx)
                    .is_some_and(|entry| entry.is_user_entry)
                    && entries.len().saturating_sub(target_idx) <= MAX_RETROACTIVE_ATTACH_WINDOW =>
            {
                Some(target_idx)
            }
            None => last_user_entry_idx.filter(|&idx| idx + 1 == entries.len()),
            _ => None,
        };

        if let Some(target_idx) = attach_target {
            let entry = &mut entries[target_idx];
            if !entry.routed_bot_ids.contains(&bot_id) {
                entry.routed_bot_ids.push(bot_id);
            }
            entry.dispatched_turns.push(turn);
            msg_id_to_entry_idx.insert(row.id.clone(), target_idx);
            if let Some(env_id) = envelope.id
                && env_id != row.id
            {
                msg_id_to_entry_idx.insert(env_id, target_idx);
            }
        } else {
            entries.push(MigratedGroupChatEntry {
                id: deterministic_legacy_group_message_id(v2_group_id, row.seq),
                sender_name: Some(GROUP_INTERNAL_EVENT_SENDER.to_string()),
                content: String::new(),
                routed_bot_ids: vec![bot_id],
                dispatched_turns: vec![turn],
                created_at: normalized_ts,
                is_user_entry: false,
            });
        }
    }

    entries
}

#[cfg(test)]
#[path = "group_chat_tests.rs"]
mod tests;
