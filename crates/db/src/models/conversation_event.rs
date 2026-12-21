use std::borrow::Cow;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Executor, FromRow, Sqlite, SqliteConnection, SqlitePool, Transaction};
use ts_rs::TS;
use uuid::Uuid;

/// Largest JSON document stored for a bulky tool, terminal, or diagnostic event.
pub const MAX_STORED_EVENT_JSON_BYTES: usize = 64 * 1024;
/// Longest single string kept inside one of those documents. The tail is kept.
pub const MAX_STORED_STRING_BYTES: usize = 16 * 1024;
const STORED_TRUNCATION_MARKER: &str = "…[truncated]\n";

/// The event-schema version the host writes on every new event. Bump only when a
/// stored event's shape changes in a way older readers can't understand; the
/// read-side wrapper degrades any higher version it encounters to a placeholder
/// row rather than failing the timeline.
pub const CURRENT_EVENT_VERSION: i64 = 1;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize, TS)]
pub struct ConversationEventRecord {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub turn_id: Option<Uuid>,
    pub binding_id: Option<Uuid>,
    pub connection_id: Option<String>,
    pub prompt_id: Option<String>,
    pub sequence: i64,
    pub source: String,
    pub event_kind: String,
    pub event_version: i64,
    pub normalized_json: String,
    pub raw_json: Option<String>,
    pub idempotency_key: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct AppendConversationEvent<'a> {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub turn_id: Option<Uuid>,
    pub binding_id: Option<Uuid>,
    pub connection_id: Option<&'a str>,
    pub prompt_id: Option<&'a str>,
    pub source: &'a str,
    pub event_kind: &'a str,
    pub normalized_json: &'a str,
    pub raw_json: Option<&'a str>,
    pub idempotency_key: Option<&'a str>,
}

/// Join row for [`ConversationEventRecord::recent_of_kind_with_executor`].
#[derive(FromRow)]
struct EventWithExecutorRow {
    session_executor: String,
    #[sqlx(flatten)]
    event: ConversationEventRecord,
}

const EVENT_COLUMNS: &str = r#"id,
    conversation_id,
    turn_id,
    binding_id,
    connection_id,
    prompt_id,
    sequence,
    source,
    event_kind,
    event_version,
    normalized_json,
    raw_json,
    idempotency_key,
    created_at"#;

const PROJECTION_EVENT_COLUMNS: &str = r#"id,
    conversation_id,
    turn_id,
    binding_id,
    connection_id,
    prompt_id,
    sequence,
    source,
    event_kind,
    event_version,
    normalized_json,
    NULL AS raw_json,
    idempotency_key,
    created_at"#;

impl ConversationEventRecord {
    pub async fn append(
        pool: &SqlitePool,
        input: AppendConversationEvent<'_>,
    ) -> Result<Self, sqlx::Error> {
        // Dedup is handled inside the transaction (see
        // `append_conversation_event_on_connection`) plus the UNIQUE index; the
        // previous pool-level pre-check added a redundant SELECT on the hot
        // append path, whose common case is a brand-new event.
        let mut tx = crate::begin_immediate_tx(pool).await?;
        let record = append_conversation_event_on_connection(&mut tx, input).await?;
        tx.commit().await?;
        Ok(record)
    }

    /// Read events after a sequence cursor.
    ///
    /// Generic over the executor so the projection rebuild / snapshot refresh can read
    /// the tail inside the append transaction (seeing its own uncommitted writes),
    /// while the read path keeps passing a pool.
    /// Latest event of one kind (e.g. `session_mode_updated`) — used to hydrate
    /// agent-advertised session controls when a conversation is (re)opened.
    pub async fn latest_of_kind<'e, E>(
        executor: E,
        conversation_id: Uuid,
        event_kind: &str,
    ) -> Result<Option<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        sqlx::query_as::<_, Self>(&format!(
            r#"SELECT {EVENT_COLUMNS}
               FROM conversation_events
               WHERE conversation_id = ? AND event_kind = ?
               ORDER BY sequence DESC
               LIMIT 1"#
        ))
        .bind(conversation_id)
        .bind(event_kind)
        .fetch_optional(executor)
        .await
    }

    /// Recent events of one kind across ALL conversations, newest first, each
    /// paired with its session's raw executor key (historical spellings
    /// included — callers match agents leniently via `AgentKind::from_lenient`).
    /// Used to recover an agent's last-advertised session controls before a new
    /// session exists.
    pub async fn recent_of_kind_with_executor<'e, E>(
        executor: E,
        event_kind: &str,
        limit: i64,
    ) -> Result<Vec<(String, Self)>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        let rows = sqlx::query_as::<_, EventWithExecutorRow>(
            r#"SELECT s.executor AS session_executor,
                      e.id,
                      e.conversation_id,
                      e.turn_id,
                      e.binding_id,
                      e.connection_id,
                      e.prompt_id,
                      e.sequence,
                      e.source,
                      e.event_kind,
                      e.event_version,
                      e.normalized_json,
                      e.raw_json,
                      e.idempotency_key,
                      e.created_at
               FROM conversation_events e
               JOIN sessions s ON s.id = e.conversation_id
               WHERE e.event_kind = ?
               ORDER BY e.created_at DESC, e.sequence DESC
               LIMIT ?"#,
        )
        .bind(event_kind)
        .bind(limit)
        .fetch_all(executor)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.session_executor, row.event))
            .collect())
    }

    pub async fn max_sequence(
        pool: &SqlitePool,
        conversation_id: Uuid,
    ) -> Result<i64, sqlx::Error> {
        let value = sqlx::query_scalar::<_, Option<i64>>(
            "SELECT MAX(sequence) FROM conversation_events WHERE conversation_id = ?",
        )
        .bind(conversation_id)
        .fetch_one(pool)
        .await?;
        Ok(value.unwrap_or(0))
    }

    pub async fn latest_agent_handoff_sequence(
        pool: &SqlitePool,
        conversation_id: Uuid,
    ) -> Result<i64, sqlx::Error> {
        let value = sqlx::query_scalar::<_, i64>(
            r#"SELECT sequence
               FROM conversation_events
               WHERE conversation_id = ?
                 AND event_kind = 'raw_diagnostic_recorded'
                 AND normalized_json LIKE '%"agent_handoff"%'
               ORDER BY sequence DESC
               LIMIT 1"#,
        )
        .bind(conversation_id)
        .fetch_optional(pool)
        .await?;
        Ok(value.unwrap_or(0))
    }

    pub async fn events_since<'e, E>(
        executor: E,
        conversation_id: Uuid,
        after_sequence: i64,
        limit: i64,
    ) -> Result<Vec<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        sqlx::query_as::<_, Self>(&format!(
            r#"SELECT {EVENT_COLUMNS}
               FROM conversation_events
               WHERE conversation_id = ? AND sequence > ?
               ORDER BY sequence ASC
               LIMIT ?"#
        ))
        .bind(conversation_id)
        .bind(after_sequence)
        .bind(limit)
        .fetch_all(executor)
        .await
    }

    /// Same keyset page as [`Self::events_since`], without `raw_json`.
    ///
    /// Projection and live row-op reads only deserialize `normalized_json`.
    /// Selecting the raw column pulls its overflow pages even when the caller
    /// ignores them, which is what stalls the UI on a multi-gigabyte log.
    pub async fn events_since_for_projection<'e, E>(
        executor: E,
        conversation_id: Uuid,
        after_sequence: i64,
        limit: i64,
    ) -> Result<Vec<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        sqlx::query_as::<_, Self>(&format!(
            r#"SELECT {PROJECTION_EVENT_COLUMNS}
               FROM conversation_events
               WHERE conversation_id = ? AND sequence > ?
               ORDER BY sequence ASC
               LIMIT ?"#,
        ))
        .bind(conversation_id)
        .bind(after_sequence)
        .bind(limit)
        .fetch_all(executor)
        .await
    }

    /// Rewrite one batch of oversized tool, terminal, and diagnostic payloads.
    ///
    /// Returns the bytes removed. `0` means nothing in this batch was still over
    /// the cap. The caller owns pacing; this method commits one short write
    /// transaction and does not `VACUUM` the file.
    pub async fn compact_oversized_payloads(
        pool: &SqlitePool,
        limit: i64,
    ) -> Result<u64, sqlx::Error> {
        Self::compact_oversized_payloads_with_reader(pool, pool, limit).await
    }

    /// Scan for oversized payloads on `read_pool`, compute capped payloads in
    /// memory, and acquire `write_pool` only when rows actually need rewriting.
    ///
    /// This keeps periodic background scans from holding the single SQLite
    /// `WritePool(1)` connection when the database is already clean.
    pub async fn compact_oversized_payloads_with_reader(
        read_pool: &SqlitePool,
        write_pool: &SqlitePool,
        limit: i64,
    ) -> Result<u64, sqlx::Error> {
        let (reclaimed, _) =
            Self::compact_oversized_payloads_with_reader_after(read_pool, write_pool, 0, limit)
                .await?;
        Ok(reclaimed)
    }

    /// Cursor-advancing variant of [`Self::compact_oversized_payloads_with_reader`].
    ///
    /// Scans strictly after `after_rowid` in ascending `rowid` order and returns
    /// `(bytes_reclaimed, next_after_rowid)` so uncompactable rows never stall a
    /// background compaction loop.
    pub async fn compact_oversized_payloads_with_reader_after(
        read_pool: &SqlitePool,
        write_pool: &SqlitePool,
        after_rowid: i64,
        limit: i64,
    ) -> Result<(u64, Option<i64>), sqlx::Error> {
        let limit = limit.max(1);
        let rows = fetch_oversized_event_payloads_after(read_pool, after_rowid, limit).await?;
        if rows.is_empty() {
            return Ok((0, None));
        }

        let last_rowid = rows.last().map(|row| row.rowid);
        let has_more = rows.len() as i64 >= limit;
        let planned = plan_compacted_event_payloads(rows);
        let reclaimed = if planned.is_empty() {
            0
        } else {
            let mut tx = crate::begin_immediate_tx(write_pool).await?;
            let bytes = apply_compacted_event_payloads(&mut tx, &planned).await?;
            tx.commit().await?;
            bytes
        };
        Ok((reclaimed, if has_more { last_rowid } else { None }))
    }

    /// Compact one batch of oversized bulky payloads for a single conversation
    /// using the `(conversation_id, sequence)` index, advancing strictly by
    /// `sequence > after_sequence` so uncompactable rows never cause an infinite loop.
    ///
    /// Returns `(bytes_reclaimed, next_after_sequence)`. `None` indicates no more
    /// matching rows remain for this conversation.
    pub async fn compact_oversized_payloads_for_conversation_after(
        read_pool: &SqlitePool,
        write_pool: &SqlitePool,
        conversation_id: Uuid,
        after_sequence: i64,
        batch_size: i64,
    ) -> Result<(u64, Option<i64>), sqlx::Error> {
        let batch_size = batch_size.max(1);
        let rows = fetch_oversized_bulky_event_payloads_for_conversation(
            read_pool,
            conversation_id,
            after_sequence,
            batch_size,
        )
        .await?;
        if rows.is_empty() {
            return Ok((0, None));
        }

        let last_sequence = rows.last().map(|row| row.sequence);
        let has_more = rows.len() as i64 >= batch_size;
        let planned = plan_compacted_event_payloads(rows);
        let reclaimed = if planned.is_empty() {
            0
        } else {
            let mut tx = crate::begin_immediate_tx(write_pool).await?;
            let bytes = apply_compacted_event_payloads(&mut tx, &planned).await?;
            tx.commit().await?;
            bytes
        };
        Ok((reclaimed, if has_more { last_sequence } else { None }))
    }

    /// Compact oversized bulky payloads for a single conversation in bounded batches
    /// using the `conversation_id` index, yielding between batches so interactive
    /// writes never starve on `WritePool(1)`.
    pub async fn compact_oversized_payloads_for_conversation(
        read_pool: &SqlitePool,
        write_pool: &SqlitePool,
        conversation_id: Uuid,
        batch_size: i64,
    ) -> Result<u64, sqlx::Error> {
        let batch_size = batch_size.max(1);
        let mut after_sequence = i64::MIN;
        let mut total_reclaimed = 0u64;
        loop {
            let (reclaimed, next_cursor) = Self::compact_oversized_payloads_for_conversation_after(
                read_pool,
                write_pool,
                conversation_id,
                after_sequence,
                batch_size,
            )
            .await?;
            total_reclaimed = total_reclaimed.saturating_add(reclaimed);
            let Some(next) = next_cursor else {
                break;
            };
            after_sequence = next;
            tokio::task::yield_now().await;
        }
        Ok(total_reclaimed)
    }

    /// Return the earliest event sequence recorded for `(conversation_id, turn_id)`, if any.
    ///
    /// Uses `idx_conversation_events_turn_seq (conversation_id, turn_id, sequence)` as a
    /// covering index-only lookup without touching table payload pages.
    pub async fn min_sequence_for_turn<'e, E>(
        executor: E,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<Option<i64>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT MIN(sequence) FROM conversation_events WHERE conversation_id = ? AND turn_id = ?",
        )
        .bind(conversation_id)
        .bind(turn_id)
        .fetch_one(executor)
        .await
    }

    /// Fetch all events for a single turn in causal sequence order using
    /// `idx_conversation_events_turn_seq (conversation_id, turn_id, sequence)`, omitting `raw_json`
    /// (`NULL AS raw_json`) to avoid pulling raw overflow pages during turn hydration / handoff.
    pub async fn events_for_turn<'e, E>(
        executor: E,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<Vec<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        Self::events_for_turn_for_projection(executor, conversation_id, turn_id).await
    }

    /// Projection-column variant of [`Self::events_for_turn`] (omits `raw_json`).
    pub async fn events_for_turn_for_projection<'e, E>(
        executor: E,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<Vec<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        sqlx::query_as::<_, Self>(&format!(
            r#"SELECT {PROJECTION_EVENT_COLUMNS}
               FROM conversation_events
               WHERE conversation_id = ? AND turn_id = ?
               ORDER BY sequence ASC"#
        ))
        .bind(conversation_id)
        .bind(turn_id)
        .fetch_all(executor)
        .await
    }

    /// Bounded variant of `events_since` returning only events with `sequence > after_sequence`
    /// and `sequence < before_sequence`, omitting `raw_json` (`NULL AS raw_json`).
    pub async fn events_since_before<'e, E>(
        executor: E,
        conversation_id: Uuid,
        after_sequence: i64,
        before_sequence: i64,
    ) -> Result<Vec<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        Self::events_since_before_for_projection(
            executor,
            conversation_id,
            after_sequence,
            before_sequence,
        )
        .await
    }

    /// Projection-column variant of [`Self::events_since_before`] (omits `raw_json`).
    pub async fn events_since_before_for_projection<'e, E>(
        executor: E,
        conversation_id: Uuid,
        after_sequence: i64,
        before_sequence: i64,
    ) -> Result<Vec<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        sqlx::query_as::<_, Self>(&format!(
            r#"SELECT {PROJECTION_EVENT_COLUMNS}
               FROM conversation_events
               WHERE conversation_id = ?1
                 AND sequence > ?2
                 AND sequence < ?3
               ORDER BY sequence ASC"#
        ))
        .bind(conversation_id)
        .bind(after_sequence)
        .bind(before_sequence)
        .fetch_all(executor)
        .await
    }

    /// Bounded turn hydration query using `idx_conversation_events_turn_seq`: fetches all events
    /// belonging to `turn_id` strictly before `before_sequence`, plus any `turn_id IS NULL` events
    /// in `[min_unassigned_sequence, before_sequence)`, omitting `raw_json` (`NULL AS raw_json`).
    pub async fn events_for_turn_with_unassigned_before<'e, E>(
        executor: E,
        conversation_id: Uuid,
        turn_id: Uuid,
        min_unassigned_sequence: i64,
        before_sequence: i64,
    ) -> Result<Vec<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        Self::events_for_turn_with_unassigned_before_for_projection(
            executor,
            conversation_id,
            turn_id,
            min_unassigned_sequence,
            before_sequence,
        )
        .await
    }

    /// Projection-column variant of [`Self::events_for_turn_with_unassigned_before`] (omits `raw_json`).
    pub async fn events_for_turn_with_unassigned_before_for_projection<'e, E>(
        executor: E,
        conversation_id: Uuid,
        turn_id: Uuid,
        min_unassigned_sequence: i64,
        before_sequence: i64,
    ) -> Result<Vec<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        sqlx::query_as::<_, Self>(&format!(
            r#"SELECT {PROJECTION_EVENT_COLUMNS}
               FROM conversation_events
               WHERE conversation_id = ?1
                 AND turn_id = ?2
                 AND sequence < ?4
               UNION ALL
               SELECT {PROJECTION_EVENT_COLUMNS}
               FROM conversation_events
               WHERE conversation_id = ?1
                 AND turn_id IS NULL
                 AND sequence >= ?3
                 AND sequence < ?4
               ORDER BY sequence ASC"#
        ))
        .bind(conversation_id)
        .bind(turn_id)
        .bind(min_unassigned_sequence)
        .bind(before_sequence)
        .fetch_all(executor)
        .await
    }

    /// Fetch events of a single `event_kind` after `after_sequence` using
    /// `idx_conversation_events_conversation_kind_sequence`.
    pub async fn events_of_kind_since<'e, E>(
        executor: E,
        conversation_id: Uuid,
        event_kind: &str,
        after_sequence: i64,
    ) -> Result<Vec<Self>, sqlx::Error>
    where
        E: Executor<'e, Database = Sqlite>,
    {
        sqlx::query_as::<_, Self>(&format!(
            r#"SELECT {EVENT_COLUMNS}
               FROM conversation_events
               WHERE conversation_id = ?1
                 AND event_kind = ?2
                 AND sequence > ?3
               ORDER BY sequence ASC"#
        ))
        .bind(conversation_id)
        .bind(event_kind)
        .bind(after_sequence)
        .fetch_all(executor)
        .await
    }
}

fn bulky_event_kind(kind: &str) -> bool {
    matches!(
        kind,
        "tool_call_upsert" | "terminal_updated" | "raw_diagnostic_recorded"
    )
}

/// Cap bulky tool, terminal, diagnostic, and available-commands documents before they are stored.
///
/// Other kinds, including user turns that carry images, are left intact. A
/// small document is returned borrowed. Duplicate `raw_json` copies identical to
/// `normalized_json` are always dropped, and `available_commands_updated` never
/// stores `raw_json`.
pub fn cap_stored_event_payloads<'a>(
    event_kind: &str,
    normalized_json: &'a str,
    raw_json: Option<&'a str>,
) -> (Cow<'a, str>, Option<Cow<'a, str>>) {
    let raw_json = raw_json.filter(|raw| *raw != normalized_json);
    if event_kind == "available_commands_updated" {
        if normalized_json.len() <= MAX_STORED_EVENT_JSON_BYTES {
            return (Cow::Borrowed(normalized_json), None);
        }
        let capped = cap_available_commands_json(normalized_json);
        return (Cow::Owned(capped), None);
    }

    let raw_over_cap = raw_json.is_some_and(|raw| raw.len() > MAX_STORED_EVENT_JSON_BYTES);
    if !bulky_event_kind(event_kind) {
        let raw = if raw_over_cap {
            None
        } else {
            raw_json.map(Cow::Borrowed)
        };
        return (Cow::Borrowed(normalized_json), raw);
    }
    if normalized_json.len() <= MAX_STORED_STRING_BYTES && !raw_over_cap {
        return (Cow::Borrowed(normalized_json), raw_json.map(Cow::Borrowed));
    }

    let (capped, truncated) = cap_json_document(event_kind, normalized_json);
    let normalized = if truncated {
        Cow::Owned(capped)
    } else {
        Cow::Borrowed(normalized_json)
    };
    let raw = if truncated || raw_over_cap {
        None
    } else {
        raw_json.map(Cow::Borrowed)
    };
    (normalized, raw)
}

fn cap_available_commands_json(normalized_json: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(normalized_json) else {
        return serde_json::json!({
            "kind": "available_commands_updated",
            "commands": []
        })
        .to_string();
    };

    // First trim verbose command descriptions / hints while keeping every command entry.
    for max_string in [1024usize, 256, 64] {
        cap_strings(&mut value, max_string);
        let serialized = serde_json::to_string(&value).unwrap_or_default();
        if !serialized.is_empty() && serialized.len() <= MAX_STORED_EVENT_JSON_BYTES {
            return serialized;
        }
    }

    // If still over budget (hundreds of commands), trim the tail of the `commands` array
    // while preserving a valid `AvailableCommandsUpdated` document.
    loop {
        let Some(commands_len) = value
            .get("commands")
            .and_then(Value::as_array)
            .map(Vec::len)
            .filter(|len| *len > 0)
        else {
            break;
        };
        let next_len = (commands_len * 3) / 4;
        if let Some(commands) = value.get_mut("commands").and_then(Value::as_array_mut) {
            commands.truncate(next_len);
        }
        let serialized = serde_json::to_string(&value).unwrap_or_default();
        if !serialized.is_empty() && serialized.len() <= MAX_STORED_EVENT_JSON_BYTES {
            return serialized;
        }
    }

    serde_json::json!({
        "kind": "available_commands_updated",
        "commands": []
    })
    .to_string()
}

fn cap_json_document(kind: &str, normalized_json: &str) -> (String, bool) {
    let Ok(mut value) = serde_json::from_str::<Value>(normalized_json) else {
        return (fallback_event_json(kind, None, normalized_json), true);
    };
    let mut truncated = cap_strings(&mut value, MAX_STORED_STRING_BYTES);
    if truncated {
        mark_terminal_truncated(kind, &mut value);
    }
    if !truncated && normalized_json.len() <= MAX_STORED_EVENT_JSON_BYTES {
        return (String::new(), false);
    }

    let mut text = serde_json::to_string(&value).unwrap_or_default();
    if text.len() > MAX_STORED_EVENT_JSON_BYTES {
        truncated = true;
        for max_string in [1024usize, 256, 64] {
            cap_strings(&mut value, max_string);
            mark_terminal_truncated(kind, &mut value);
            text = serde_json::to_string(&value).unwrap_or_default();
            if text.len() <= MAX_STORED_EVENT_JSON_BYTES {
                break;
            }
        }
    }
    if truncated {
        mark_terminal_truncated(kind, &mut value);
        text = serde_json::to_string(&value).unwrap_or_default();
    }
    if text.is_empty() || text.len() > MAX_STORED_EVENT_JSON_BYTES {
        return (
            fallback_event_json(kind, Some(&value), normalized_json),
            true,
        );
    }
    (text, truncated)
}

fn mark_terminal_truncated(kind: &str, value: &mut Value) {
    if kind != "terminal_updated" {
        return;
    }
    let Some(terminal) = value.get_mut("terminal").and_then(Value::as_object_mut) else {
        return;
    };
    terminal.insert("output_truncated".to_string(), Value::Bool(true));
}

fn cap_strings(value: &mut Value, max_bytes: usize) -> bool {
    match value {
        Value::String(text) => {
            if text.len() <= max_bytes {
                return false;
            }
            *text = truncate_string_keep_tail(text, max_bytes);
            true
        }
        Value::Array(items) => {
            let mut truncated = false;
            for item in items {
                truncated |= cap_strings(item, max_bytes);
            }
            truncated
        }
        Value::Object(map) => {
            let mut truncated = false;
            for item in map.values_mut() {
                truncated |= cap_strings(item, max_bytes);
            }
            truncated
        }
        _ => false,
    }
}

fn truncate_string_keep_tail(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let marker = STORED_TRUNCATION_MARKER;
    if max_bytes <= marker.len() {
        return marker
            .char_indices()
            .take_while(|(index, _)| *index < max_bytes)
            .map(|(_, ch)| ch)
            .collect();
    }
    let budget = max_bytes - marker.len();
    let mut start = value.len().saturating_sub(budget);
    while start < value.len() && !value.is_char_boundary(start) {
        start += 1;
    }
    let mut tail = &value[start.min(value.len())..];
    let mut out = String::with_capacity(marker.len() + tail.len());
    out.push_str(marker);
    out.push_str(tail);
    while out.len() > max_bytes {
        let mut next = 1;
        while next < tail.len() && !tail.is_char_boundary(next) {
            next += 1;
        }
        if next >= tail.len() {
            out = marker.to_string();
            break;
        }
        tail = &tail[next..];
        out.clear();
        out.push_str(marker);
        out.push_str(tail);
    }
    out
}

fn fallback_event_json(kind: &str, parsed: Option<&Value>, raw: &str) -> String {
    let preview = truncate_string_keep_tail(raw, 512);
    let value = match kind {
        "tool_call_upsert" => {
            let id = parsed
                .and_then(|value| value.pointer("/tool_call/tool_call_id"))
                .and_then(Value::as_str)
                .unwrap_or("truncated");
            serde_json::json!({
                "kind": "tool_call_upsert",
                "tool_call": {
                    "tool_call_id": id,
                    "status": "failed",
                    "title": preview,
                }
            })
        }
        "terminal_updated" => {
            let id = parsed
                .and_then(|value| value.pointer("/terminal/terminal_id"))
                .and_then(Value::as_str)
                .unwrap_or("truncated");
            serde_json::json!({
                "kind": "terminal_updated",
                "terminal": {
                    "terminal_id": id,
                    "status": "failed",
                    "output_summary": preview,
                    "output_truncated": true,
                }
            })
        }
        _ => serde_json::json!({
            "kind": "raw_diagnostic_recorded",
            "label": "truncated",
            "payload": preview,
        }),
    };
    value.to_string()
}

#[derive(FromRow)]
struct OversizedEventPayload {
    rowid: i64,
    id: Uuid,
    sequence: i64,
    source: String,
    event_kind: String,
    normalized_json: String,
    raw_json: Option<String>,
}

struct CompactedEventPayloadUpdate {
    id: Uuid,
    expected_source: String,
    expected_normalized_bytes: i64,
    expected_raw_bytes: i64,
    normalized_json: String,
    raw_json: Option<String>,
    bytes_reclaimed: u64,
}

#[cfg(test)]
async fn fetch_oversized_event_payloads(
    read_pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<OversizedEventPayload>, sqlx::Error> {
    fetch_oversized_event_payloads_after(read_pool, 0, limit).await
}

async fn fetch_oversized_event_payloads_after(
    read_pool: &SqlitePool,
    after_rowid: i64,
    limit: i64,
) -> Result<Vec<OversizedEventPayload>, sqlx::Error> {
    let cap = MAX_STORED_EVENT_JSON_BYTES as i64;
    sqlx::query_as::<_, OversizedEventPayload>(
        r#"SELECT rowid, id, sequence, source, event_kind, normalized_json, raw_json
           FROM conversation_events
           WHERE rowid > ?
             AND (
                 (
                     event_kind IN ('tool_call_upsert', 'terminal_updated', 'raw_diagnostic_recorded')
                     AND (
                         length(CAST(normalized_json AS BLOB)) > ?
                         OR IFNULL(length(CAST(raw_json AS BLOB)), 0) > ?
                     )
                 ) OR (
                     event_kind NOT IN ('tool_call_upsert', 'terminal_updated', 'raw_diagnostic_recorded')
                     AND IFNULL(length(CAST(raw_json AS BLOB)), 0) > ?
                 )
             )
           ORDER BY rowid ASC
           LIMIT ?"#,
    )
    .bind(after_rowid)
    .bind(cap)
    .bind(cap)
    .bind(cap)
    .bind(limit)
    .fetch_all(read_pool)
    .await
}

async fn fetch_oversized_bulky_event_payloads_for_conversation(
    read_pool: &SqlitePool,
    conversation_id: Uuid,
    after_sequence: i64,
    limit: i64,
) -> Result<Vec<OversizedEventPayload>, sqlx::Error> {
    let cap = MAX_STORED_EVENT_JSON_BYTES as i64;
    sqlx::query_as::<_, OversizedEventPayload>(
        r#"SELECT rowid, id, sequence, source, event_kind, normalized_json, raw_json
           FROM conversation_events
           WHERE conversation_id = ?
             AND sequence > ?
             AND event_kind IN ('tool_call_upsert', 'terminal_updated', 'raw_diagnostic_recorded')
             AND (
                 length(CAST(normalized_json AS BLOB)) > ?
                 OR IFNULL(length(CAST(raw_json AS BLOB)), 0) > ?
             )
           ORDER BY sequence ASC
           LIMIT ?"#,
    )
    .bind(conversation_id)
    .bind(after_sequence)
    .bind(cap)
    .bind(cap)
    .bind(limit)
    .fetch_all(read_pool)
    .await
}

fn plan_compacted_event_payloads(
    rows: Vec<OversizedEventPayload>,
) -> Vec<CompactedEventPayloadUpdate> {
    let mut planned = Vec::with_capacity(rows.len());
    for row in rows {
        let expected_normalized_bytes = row.normalized_json.len() as i64;
        let expected_raw_bytes = row.raw_json.as_ref().map_or(-1, |raw| raw.len() as i64);
        let before = row.normalized_json.len() + row.raw_json.as_ref().map_or(0, String::len);
        let (normalized, raw) = cap_stored_event_payloads(
            &row.event_kind,
            &row.normalized_json,
            row.raw_json.as_deref(),
        );
        if normalized.as_ref() == row.normalized_json && raw.as_deref() == row.raw_json.as_deref() {
            continue;
        }
        let after = normalized.len() + raw.as_ref().map_or(0, |value| value.len());
        planned.push(CompactedEventPayloadUpdate {
            id: row.id,
            expected_source: row.source,
            expected_normalized_bytes,
            expected_raw_bytes,
            normalized_json: normalized.into_owned(),
            raw_json: raw.map(Cow::into_owned),
            bytes_reclaimed: before.saturating_sub(after) as u64,
        });
    }
    planned
}

async fn apply_compacted_event_payloads(
    conn: &mut SqliteConnection,
    planned: &[CompactedEventPayloadUpdate],
) -> Result<u64, sqlx::Error> {
    let mut rows_updated = 0u64;
    let mut reclaimed = 0u64;
    for row in planned {
        let outcome = sqlx::query(
            r#"UPDATE conversation_events
               SET normalized_json = ?, raw_json = ?
               WHERE id = ?
                 AND source = ?
                 AND length(CAST(normalized_json AS BLOB)) = ?
                 AND IFNULL(length(CAST(raw_json AS BLOB)), -1) = ?"#,
        )
        .bind(&row.normalized_json)
        .bind(row.raw_json.as_deref())
        .bind(row.id)
        .bind(&row.expected_source)
        .bind(row.expected_normalized_bytes)
        .bind(row.expected_raw_bytes)
        .execute(&mut *conn)
        .await?;
        if outcome.rows_affected() > 0 {
            rows_updated += outcome.rows_affected();
            reclaimed += row.bytes_reclaimed;
        }
    }
    if reclaimed == 0 && rows_updated > 0 {
        reclaimed = rows_updated;
    }
    if rows_updated > 0 {
        tracing::info!(
            rows = rows_updated,
            bytes_reclaimed = reclaimed,
            "compacted oversized conversation event payloads"
        );
    }
    Ok(reclaimed)
}

pub async fn append_conversation_event(
    tx: &mut Transaction<'_, Sqlite>,
    input: AppendConversationEvent<'_>,
) -> Result<ConversationEventRecord, sqlx::Error> {
    append_conversation_event_on_connection(tx, input).await
}

async fn append_conversation_event_on_connection(
    conn: &mut SqliteConnection,
    input: AppendConversationEvent<'_>,
) -> Result<ConversationEventRecord, sqlx::Error> {
    if let Some(existing) =
        find_conversation_event_by_idempotency(conn, input.conversation_id, input.idempotency_key)
            .await?
    {
        return Ok(existing);
    }

    insert_conversation_event(conn, input).await
}

/// Look up an already-persisted event by idempotency key (within a connection/tx).
///
/// Returning the existing record lets the appender skip re-applying its projection
/// side-effects on a duplicate — the side-effects were applied when the event was
/// first inserted.
pub async fn find_conversation_event_by_idempotency(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    idempotency_key: Option<&str>,
) -> Result<Option<ConversationEventRecord>, sqlx::Error> {
    let Some(idempotency_key) = idempotency_key else {
        return Ok(None);
    };

    sqlx::query_as::<_, ConversationEventRecord>(&format!(
        r#"SELECT {EVENT_COLUMNS}
           FROM conversation_events
           WHERE conversation_id = ? AND idempotency_key = ?"#
    ))
    .bind(conversation_id)
    .bind(idempotency_key)
    .fetch_optional(&mut *conn)
    .await
}

/// Allocate the next monotonic sequence via `last_allocated_sequence` and insert a fresh
/// event (no idempotency check).
///
/// Callers must run this inside a `BEGIN IMMEDIATE` transaction (and check
/// idempotency first) so sequence allocation is serialized.
pub async fn insert_conversation_event(
    conn: &mut SqliteConnection,
    input: AppendConversationEvent<'_>,
) -> Result<ConversationEventRecord, sqlx::Error> {
    let sequence = crate::models::conversation_snapshot::ConversationProjectionSnapshotRecord::allocate_next_sequence(
        conn,
        input.conversation_id,
        0,
    )
    .await?;

    insert_conversation_event_with_sequence(conn, input, sequence).await
}

pub async fn insert_conversation_event_with_sequence(
    conn: &mut SqliteConnection,
    input: AppendConversationEvent<'_>,
    sequence: i64,
) -> Result<ConversationEventRecord, sqlx::Error> {
    let (normalized_json, raw_json) =
        cap_stored_event_payloads(input.event_kind, input.normalized_json, input.raw_json);
    let mut turn_id = input.turn_id;
    if let Some(candidate) = turn_id {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE id = ?)")
                .bind(candidate)
                .fetch_one(&mut *conn)
                .await?;
        if !exists {
            turn_id = None;
        }
    }

    // Every write explicitly stamps the current event-schema version (v1) rather
    // than leaning on the column default, so the write path is self-describing.
    sqlx::query_as::<_, ConversationEventRecord>(&format!(
        r#"INSERT INTO conversation_events (
               id, conversation_id, turn_id, binding_id, connection_id, prompt_id,
               sequence, source, event_kind, event_version, normalized_json, raw_json,
               idempotency_key
           )
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
           RETURNING {EVENT_COLUMNS}"#
    ))
    .bind(input.id)
    .bind(input.conversation_id)
    .bind(turn_id)
    .bind(input.binding_id)
    .bind(input.connection_id)
    .bind(input.prompt_id)
    .bind(sequence)
    .bind(input.source)
    .bind(input.event_kind)
    .bind(CURRENT_EVENT_VERSION)
    .bind(normalized_json.as_ref())
    .bind(raw_json.as_deref())
    .bind(input.idempotency_key)
    .fetch_one(&mut *conn)
    .await
}

#[cfg(test)]
#[path = "conversation_event_tests.rs"]
mod tests;
