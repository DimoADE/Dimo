//! Row-level trigram FTS5 (`conversation_fts`) maintenance and full-text + title search.
//!
//! File-backed databases route all FTS5 indexing asynchronously to an independent
//! `conversation-search.sqlite` sidecar database (see [`sidecar`]), keeping FTS writes
//! completely outside main `db.sqlite` `BEGIN IMMEDIATE` write transactions and
//! self-healing transparently if the search index is missing or corrupt. In-memory
//! test databases fall back cleanly to the in-connection `conversation_fts` table.

pub mod sidecar;

use std::collections::{HashMap, HashSet};

use agents::conversation::TimelineRow;
use serde::Serialize;
use sqlx::{Row, SqliteConnection, SqlitePool};
use ts_rs::TS;
use uuid::Uuid;

pub use self::sidecar::{
    DEFAULT_SEARCH_DEBOUNCE, MAX_INDEXED_TOOL_OUTPUT_BYTES, SEARCH_SIDECAR_FILENAME, SearchSidecar,
    close_sidecar_for_dir, is_noisy_tool_blob, is_search_sidecar_corrupt_error,
    sidecar_for_main_db, strip_inline_base64_uris,
};
use self::sidecar::{
    SidecarMatchRow, extract_searchable_row_filtered, resolve_main_db_file,
    sidecar_indexed_conversation_ids,
};
use crate::projection::ConversationProjector;

const INDEXED_SENTINEL_ROW_ID: &str = "__indexed__";
const LEGACY_BODY_ROW_ID: &str = "__body__";

/// A single full-text search hit.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct ConversationSearchHit {
    #[ts(type = "string")]
    pub conversation_id: Uuid,
    #[ts(type = "string")]
    pub workspace_id: Uuid,
    pub title: Option<String>,
    /// A short highlighted excerpt around the match (`[` … `]` mark the terms).
    pub snippet: String,
    #[serde(
        default,
        rename = "matchSource",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, rename = "matchSource")]
    pub match_source: Option<String>,
    #[serde(
        default,
        rename = "matchedRowId",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, rename = "matchedRowId")]
    pub matched_row_id: Option<String>,
    #[serde(
        default,
        rename = "matchedTurnOrdinal",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, rename = "matchedTurnOrdinal")]
    pub matched_turn_ordinal: Option<i64>,
}

/// Turn a free-form user query into a safe FTS5 MATCH expression for the
/// `trigram` tokenizer.
pub fn to_fts_match_query(user_query: &str) -> Option<String> {
    let terms: Vec<String> = user_query
        .split_whitespace()
        .map(|term| term.replace('"', "\"\""))
        .filter(|term| !term.is_empty())
        .map(|term| format!("\"{term}\""))
        .collect();
    if terms.is_empty() {
        return None;
    }
    Some(terms.join(" "))
}

fn can_use_trigram_match(user_query: &str) -> bool {
    let mut has_terms = false;
    for term in user_query.split_whitespace().filter(|t| !t.is_empty()) {
        has_terms = true;
        if term.chars().count() < 3 {
            return false;
        }
    }
    has_terms
}

/// Extract searchable `(role, visible_text)` for a single `TimelineRow`.
///
/// Keeps user prompts, assistant replies, tool names, and concise tool summaries searchable
/// while skipping thinking blocks, images, and raw base64/binary/oversized (> 4 KiB) blobs.
pub fn extract_row_searchable_text(row: &TimelineRow) -> Option<(&'static str, String)> {
    extract_searchable_row_filtered(row)
}

const FTS_ROWID_INDEX_META_CONV: &str = "__meta__";
const FTS_ROWID_INDEX_META_ROW: &str = "backfilled_v1";

async fn fts_rowid_index_is_backfilled(conn: &mut SqliteConnection) -> Result<bool, sqlx::Error> {
    let exists: i64 = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM conversation_fts_rowids
            WHERE conversation_id = ? AND row_id = ?
        )",
    )
    .bind(FTS_ROWID_INDEX_META_CONV)
    .bind(FTS_ROWID_INDEX_META_ROW)
    .fetch_one(&mut *conn)
    .await?;
    Ok(exists != 0)
}

async fn insert_fts_row_indexed(
    conn: &mut SqliteConnection,
    conv_id_str: &str,
    row_id: &str,
    role: &str,
    text: &str,
) -> Result<(), sqlx::Error> {
    let res = sqlx::query(
        "INSERT INTO conversation_fts(conversation_id, row_id, role, text) VALUES (?, ?, ?, ?)",
    )
    .bind(conv_id_str)
    .bind(row_id)
    .bind(role)
    .bind(text)
    .execute(&mut *conn)
    .await?;
    let fts_rowid = res.last_insert_rowid();
    sqlx::query(
        "INSERT OR REPLACE INTO conversation_fts_rowids(conversation_id, row_id, fts_rowid)
         VALUES (?, ?, ?)",
    )
    .bind(conv_id_str)
    .bind(row_id)
    .bind(fts_rowid)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// O(1) row-level FTS upsert keyed by `(conversation_id, row_id)`.
///
/// For file-backed databases, enqueues asynchronously into `conversation-search.sqlite`
/// without performing any FTS write inside the main `db.sqlite` transaction.
pub async fn upsert_fts_row_on_conn(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    row_id: &str,
    role: &str,
    text: &str,
) -> Result<(), sqlx::Error> {
    if let Some(main_db_path) = resolve_main_db_file(&mut *conn).await
        && let Some(sidecar) = sidecar_for_main_db(&main_db_path).await
    {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            sidecar.enqueue_delete_row(conversation_id, row_id.to_string());
        } else {
            sidecar.enqueue_upsert_row(
                conversation_id,
                row_id.to_string(),
                role.to_string(),
                trimmed.to_string(),
            );
        }
        return Ok(());
    }

    delete_fts_row_in_conn(&mut *conn, conversation_id, row_id).await?;
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        let conv_id_str = conversation_id.to_string();
        insert_fts_row_indexed(&mut *conn, &conv_id_str, row_id, role, trimmed).await?;
    }
    Ok(())
}

/// O(1) row-level FTS upsert directly from a `TimelineRow` if it carries searchable text.
pub async fn upsert_fts_from_timeline_row_on_conn(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    row: &TimelineRow,
) -> Result<(), sqlx::Error> {
    if let Some((role, text)) = extract_row_searchable_text(row) {
        upsert_fts_row_on_conn(conn, conversation_id, &row.row_id, role, &text).await?;
    }
    Ok(())
}

/// O(1) row-level FTS delete when a timeline row is soft-deleted.
pub async fn delete_fts_row_on_conn(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    row_id: &str,
) -> Result<(), sqlx::Error> {
    if let Some(main_db_path) = resolve_main_db_file(&mut *conn).await
        && let Some(sidecar) = sidecar_for_main_db(&main_db_path).await
    {
        sidecar.enqueue_delete_row(conversation_id, row_id.to_string());
        return Ok(());
    }
    delete_fts_row_in_conn(conn, conversation_id, row_id).await
}

async fn delete_fts_row_in_conn(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    row_id: &str,
) -> Result<(), sqlx::Error> {
    let conv_id_str = conversation_id.to_string();
    let indexed_rowid: Option<i64> = sqlx::query_scalar(
        "SELECT fts_rowid FROM conversation_fts_rowids
         WHERE conversation_id = ? AND row_id = ?",
    )
    .bind(&conv_id_str)
    .bind(row_id)
    .fetch_optional(&mut *conn)
    .await?;

    if let Some(fts_rowid) = indexed_rowid {
        sqlx::query("DELETE FROM conversation_fts WHERE rowid = ?")
            .bind(fts_rowid)
            .execute(&mut *conn)
            .await?;
        sqlx::query("DELETE FROM conversation_fts_rowids WHERE conversation_id = ? AND row_id = ?")
            .bind(&conv_id_str)
            .bind(row_id)
            .execute(&mut *conn)
            .await?;
        return Ok(());
    }

    if fts_rowid_index_is_backfilled(&mut *conn).await? {
        // Index covers every existing FTS row; absence means no row to delete.
        return Ok(());
    }

    // Legacy fallback until background backfill syncs pre-existing FTS rows.
    sqlx::query("DELETE FROM conversation_fts WHERE conversation_id = ? AND row_id = ?")
        .bind(&conv_id_str)
        .bind(row_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Batch delete FTS rows for truncated/soft-deleted timeline row IDs.
pub async fn delete_fts_rows_on_conn(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    row_ids: &[String],
) -> Result<(), sqlx::Error> {
    if let Some(main_db_path) = resolve_main_db_file(&mut *conn).await
        && let Some(sidecar) = sidecar_for_main_db(&main_db_path).await
    {
        for row_id in row_ids {
            sidecar.enqueue_delete_row(conversation_id, row_id.clone());
        }
        return Ok(());
    }
    for row_id in row_ids {
        delete_fts_row_in_conn(&mut *conn, conversation_id, row_id).await?;
    }
    Ok(())
}

/// Replace all row-level FTS entries for `conversation_id` from projected `TimelineRow`s.
pub async fn reindex_timeline_rows_on_conn(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    rows: &[TimelineRow],
) -> Result<(), sqlx::Error> {
    let exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?)")
        .bind(conversation_id)
        .fetch_one(&mut *conn)
        .await?;
    if exists == 0 {
        return delete_from_index(conn, conversation_id).await;
    }

    if let Some(main_db_path) = resolve_main_db_file(&mut *conn).await
        && let Some(sidecar) = sidecar_for_main_db(&main_db_path).await
    {
        let extracted: Vec<(String, String, String)> = rows
            .iter()
            .filter_map(|row| {
                extract_row_searchable_text(row)
                    .map(|(role, text)| (row.row_id.clone(), role.to_string(), text))
            })
            .collect();
        sidecar.enqueue_replace_conversation(conversation_id, extracted);
        return Ok(());
    }

    delete_from_index_in_conn(&mut *conn, conversation_id).await?;
    let conv_id_str = conversation_id.to_string();
    let mut inserted = 0usize;
    for row in rows {
        if let Some((role, text)) = extract_row_searchable_text(row) {
            insert_fts_row_indexed(&mut *conn, &conv_id_str, &row.row_id, role, &text).await?;
            inserted += 1;
        }
    }
    if inserted == 0 {
        insert_fts_row_indexed(
            &mut *conn,
            &conv_id_str,
            INDEXED_SENTINEL_ROW_ID,
            "system",
            "",
        )
        .await?;
    }
    Ok(())
}

/// Remove a conversation from the index (on delete).
pub async fn delete_from_index(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
) -> Result<(), sqlx::Error> {
    if let Some(main_db_path) = resolve_main_db_file(&mut *conn).await
        && let Some(sidecar) = sidecar_for_main_db(&main_db_path).await
    {
        sidecar.enqueue_delete_conversation(conversation_id);
        return Ok(());
    }
    delete_from_index_in_conn(conn, conversation_id).await
}

async fn delete_from_index_in_conn(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
) -> Result<(), sqlx::Error> {
    let conv_id_str = conversation_id.to_string();
    let rowids: Vec<i64> = sqlx::query_scalar(
        "SELECT fts_rowid FROM conversation_fts_rowids WHERE conversation_id = ?",
    )
    .bind(&conv_id_str)
    .fetch_all(&mut *conn)
    .await?;
    for fts_rowid in rowids {
        sqlx::query("DELETE FROM conversation_fts WHERE rowid = ?")
            .bind(fts_rowid)
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query("DELETE FROM conversation_fts_rowids WHERE conversation_id = ?")
        .bind(&conv_id_str)
        .execute(&mut *conn)
        .await?;
    if !fts_rowid_index_is_backfilled(&mut *conn).await? {
        sqlx::query("DELETE FROM conversation_fts WHERE conversation_id = ?")
            .bind(&conv_id_str)
            .execute(conn)
            .await?;
    }
    Ok(())
}

fn like_contains(query: &str) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let escaped = trimmed
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    Some(format!("%{escaped}%"))
}

fn highlight_short_excerpt(text: &str, query: &str) -> String {
    let trimmed_query = query.trim();
    if trimmed_query.is_empty() {
        return text.chars().take(80).collect();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lower_text = String::with_capacity(text.len());
    let mut byte_to_orig_char_idx = Vec::with_capacity(text.len());
    for (orig_idx, &ch) in chars.iter().enumerate() {
        for lc in ch.to_lowercase() {
            let new_len = lower_text.len() + lc.len_utf8();
            byte_to_orig_char_idx.resize(new_len, orig_idx);
            lower_text.push(lc);
        }
    }
    let lower_query = trimmed_query.to_lowercase();
    if let Some(byte_idx) = lower_text.find(&lower_query)
        && let Some(&prefix_chars) = byte_to_orig_char_idx.get(byte_idx)
    {
        let match_end_byte = byte_idx + lower_query.len();
        let match_end_chars = if match_end_byte >= byte_to_orig_char_idx.len() {
            chars.len()
        } else if match_end_byte > byte_idx
            && byte_to_orig_char_idx[match_end_byte] == byte_to_orig_char_idx[match_end_byte - 1]
        {
            (byte_to_orig_char_idx[match_end_byte] + 1).min(chars.len())
        } else {
            byte_to_orig_char_idx[match_end_byte].min(chars.len())
        };
        let match_end_chars = match_end_chars.max(prefix_chars);
        let start = prefix_chars.saturating_sub(20);
        let end = (match_end_chars + 32).min(chars.len());
        let mut out = String::new();
        if start > 0 {
            out.push('…');
        }
        out.extend(&chars[start..prefix_chars]);
        out.push('[');
        out.extend(&chars[prefix_chars..match_end_chars]);
        out.push(']');
        if match_end_chars < end {
            out.extend(&chars[match_end_chars..end]);
        }
        if end < chars.len() {
            out.push('…');
        }
        out
    } else {
        text.chars().take(80).collect()
    }
}

/// Combined session title + row-level `conversation_fts` search, most recently updated first.
/// `workspace_id`, when set, restricts to one workspace. Soft-deleted conversations are hidden.
pub async fn search_conversations(
    conn: &mut SqliteConnection,
    query: &str,
    workspace_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<ConversationSearchHit>, sqlx::Error> {
    search_conversations_with_offset(conn, query, workspace_id, limit, 0).await
}

/// Combined session title + row-level `conversation_fts` search with offset pagination and
/// match metadata (`matchSource`, `matchedRowId`, `matchedTurnOrdinal`).
pub async fn search_conversations_with_offset(
    conn: &mut SqliteConnection,
    query: &str,
    workspace_id: Option<Uuid>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ConversationSearchHit>, sqlx::Error> {
    if limit <= 0 {
        return Ok(Vec::new());
    }
    let Some(pattern) = like_contains(query) else {
        return Ok(Vec::new());
    };
    let bounded_limit = limit.max(1);
    let bounded_offset = offset.max(0) as usize;
    let total_needed = bounded_offset.saturating_add(bounded_limit as usize);

    let activity_order = db::models::session::SESSION_ACTIVITY_AT_SQL;
    let title_sql = format!(
        "SELECT s.id AS conversation_id, s.workspace_id, s.name AS title, \
                COALESCE(s.name, '') AS snippet \
         FROM sessions s \
         WHERE s.deleted_at IS NULL AND s.name LIKE ?1 ESCAPE '\\' {} \
         ORDER BY s.pinned_at IS NULL, s.pinned_at DESC, {activity_order} DESC \
         LIMIT ?2",
        if workspace_id.is_some() {
            "AND s.workspace_id = ?3"
        } else {
            ""
        }
    );
    let mut title_q = sqlx::query(&title_sql)
        .bind(&pattern)
        .bind(total_needed as i64);
    if let Some(ws_id) = workspace_id {
        title_q = title_q.bind(ws_id);
    }
    let title_rows = title_q.fetch_all(&mut *conn).await?;

    let mut hits: Vec<ConversationSearchHit> = Vec::with_capacity(total_needed);
    let mut index_by_conv: std::collections::HashMap<Uuid, usize> =
        std::collections::HashMap::new();
    for row in title_rows {
        let conversation_id: Uuid = row.try_get("conversation_id")?;
        if let std::collections::hash_map::Entry::Vacant(entry) =
            index_by_conv.entry(conversation_id)
        {
            entry.insert(hits.len());
            hits.push(ConversationSearchHit {
                conversation_id,
                workspace_id: row.try_get("workspace_id")?,
                title: row.try_get("title")?,
                snippet: row.try_get("snippet")?,
                match_source: Some("title".to_string()),
                matched_row_id: None,
                matched_turn_ordinal: None,
            });
        }
    }

    let normalize_row_id = |raw: Option<String>| -> Option<String> {
        raw.filter(|r| !r.is_empty() && r != INDEXED_SENTINEL_ROW_ID && r != LEGACY_BODY_ROW_ID)
    };
    let fetch_cap = ((total_needed as i64).saturating_mul(4)).max(16);
    let trigram_expr = if can_use_trigram_match(query) {
        to_fts_match_query(query)
    } else {
        None
    };

    // File-backed databases query the independent `conversation-search.sqlite` sidecar first,
    // hydrating session metadata + ordering from main `db.sqlite` (`conn`), and falling back
    // cleanly to main `db.sqlite` while the sidecar is warming up or self-healing.
    let mut handled_by_sidecar = false;
    if let Some(main_db_path) = resolve_main_db_file(&mut *conn).await
        && let Some(sidecar) = sidecar_for_main_db(&main_db_path).await
        && let Some(sidecar_rows) = sidecar
            .search_body(query, trigram_expr.as_deref(), &pattern, fetch_cap)
            .await
    {
        handled_by_sidecar = true;
        hydrate_sidecar_hits(
            &mut *conn,
            query,
            workspace_id,
            total_needed,
            activity_order,
            sidecar_rows,
            &mut hits,
            &mut index_by_conv,
        )
        .await?;
    }

    if !handled_by_sidecar {
        let fallback_res = search_main_db_body_fts(
            &mut *conn,
            query,
            trigram_expr.as_deref(),
            &pattern,
            workspace_id,
            total_needed,
            fetch_cap,
            activity_order,
            &normalize_row_id,
            &mut hits,
            &mut index_by_conv,
        )
        .await;
        if let Err(err) = fallback_res {
            tracing::warn!(
                %err,
                "main DB conversation_fts fallback failed; scanning conversation_timeline_rows"
            );
        }
        // If still below limit (e.g., sidecar warming up on fresh DB whose writes bypassed
        // main `conversation_fts`), scan `conversation_timeline_rows` directly on `conn`.
        if hits.len() < total_needed {
            let _ = scan_timeline_rows_fallback(
                &mut *conn,
                query,
                &pattern,
                workspace_id,
                total_needed,
                activity_order,
                &mut hits,
                &mut index_by_conv,
            )
            .await;
        }
    }

    Ok(hits
        .into_iter()
        .skip(bounded_offset)
        .take(bounded_limit as usize)
        .collect())
}

#[allow(clippy::too_many_arguments)]
async fn hydrate_sidecar_hits(
    conn: &mut SqliteConnection,
    query: &str,
    workspace_id: Option<Uuid>,
    total_needed: usize,
    activity_order: &str,
    sidecar_rows: Vec<SidecarMatchRow>,
    hits: &mut Vec<ConversationSearchHit>,
    index_by_conv: &mut HashMap<Uuid, usize>,
) -> Result<(), sqlx::Error> {
    if sidecar_rows.is_empty() {
        return Ok(());
    }
    let mut best_match_by_conv: HashMap<Uuid, SidecarMatchRow> = HashMap::new();
    for m in sidecar_rows {
        best_match_by_conv.entry(m.conversation_id).or_insert(m);
    }
    let conv_ids: Vec<Uuid> = best_match_by_conv.keys().copied().collect();
    let placeholders = (1..=conv_ids.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let ws_clause = if workspace_id.is_some() {
        format!("AND s.workspace_id = ?{}", conv_ids.len() + 1)
    } else {
        String::new()
    };
    let sql = format!(
        "SELECT s.id AS conversation_id, s.workspace_id AS workspace_id, s.name AS title
         FROM sessions s
         WHERE s.id IN ({placeholders})
           AND s.deleted_at IS NULL {ws_clause}
         ORDER BY s.pinned_at IS NULL, s.pinned_at DESC, {activity_order} DESC"
    );
    let mut q = sqlx::query(&sql);
    for id in &conv_ids {
        q = q.bind(*id);
    }
    if let Some(ws_id) = workspace_id {
        q = q.bind(ws_id);
    }
    let ordered_sessions = q.fetch_all(&mut *conn).await?;

    for srow in ordered_sessions {
        let conversation_id: Uuid = srow.try_get("conversation_id")?;
        let Some(matched) = best_match_by_conv.remove(&conversation_id) else {
            continue;
        };
        let matched_row_id = (!matched.row_id.is_empty()
            && matched.row_id != INDEXED_SENTINEL_ROW_ID
            && matched.row_id != LEGACY_BODY_ROW_ID)
            .then_some(matched.row_id);
        let matched_turn_ordinal: Option<i64> = if let Some(ref rid) = matched_row_id {
            sqlx::query_scalar(
                "SELECT CASE WHEN sort_index >= 1000000 THEN sort_index / 1000000 ELSE NULL END
                 FROM conversation_timeline_rows
                 WHERE conversation_id = ?1 AND row_id = ?2 AND deleted_sequence IS NULL
                 LIMIT 1",
            )
            .bind(conversation_id)
            .bind(rid)
            .fetch_optional(&mut *conn)
            .await
            .ok()
            .flatten()
        } else {
            None
        };
        let snippet = if matched.is_highlighted {
            matched.snippet
        } else {
            highlight_short_excerpt(&matched.snippet, query)
        };
        if let Some(&existing_idx) = index_by_conv.get(&conversation_id) {
            let hit = &mut hits[existing_idx];
            if hit.match_source.as_deref() == Some("title") {
                hit.match_source = Some("both".to_string());
                hit.snippet = snippet;
                hit.matched_row_id = matched_row_id;
                hit.matched_turn_ordinal = matched_turn_ordinal;
            }
            continue;
        }
        if hits.len() >= total_needed {
            continue;
        }
        index_by_conv.insert(conversation_id, hits.len());
        hits.push(ConversationSearchHit {
            conversation_id,
            workspace_id: srow.try_get("workspace_id")?,
            title: srow.try_get("title")?,
            snippet,
            match_source: Some("body".to_string()),
            matched_row_id,
            matched_turn_ordinal,
        });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn search_main_db_body_fts(
    conn: &mut SqliteConnection,
    query: &str,
    trigram_expr: Option<&str>,
    pattern: &str,
    workspace_id: Option<Uuid>,
    total_needed: usize,
    fetch_cap: i64,
    activity_order: &str,
    normalize_row_id: &impl Fn(Option<String>) -> Option<String>,
    hits: &mut Vec<ConversationSearchHit>,
    index_by_conv: &mut HashMap<Uuid, usize>,
) -> Result<(), sqlx::Error> {
    if let Some(match_expr) = trigram_expr {
        let fts_sql = format!(
            "SELECT s.id AS conversation_id, s.workspace_id AS workspace_id, s.name AS title, \
                    conversation_fts.row_id AS row_id, \
                    CASE WHEN ctr.sort_index >= 1000000 THEN ctr.sort_index / 1000000 ELSE NULL END AS turn_ordinal, \
                    snippet(conversation_fts, 3, '[', ']', '…', 24) AS snippet \
             FROM conversation_fts \
             JOIN sessions s ON CAST(s.id AS TEXT) = conversation_fts.conversation_id \
                OR lower(hex(s.id)) = replace(lower(conversation_fts.conversation_id), '-', '') \
             LEFT JOIN conversation_timeline_rows ctr \
                ON ctr.conversation_id = s.id \
               AND ctr.row_id = conversation_fts.row_id \
               AND ctr.deleted_sequence IS NULL \
             WHERE conversation_fts MATCH ?1 \
               AND s.deleted_at IS NULL {} \
             ORDER BY s.pinned_at IS NULL, s.pinned_at DESC, {activity_order} DESC \
             LIMIT ?2",
            if workspace_id.is_some() {
                "AND s.workspace_id = ?3"
            } else {
                ""
            }
        );
        let mut fts_q = sqlx::query(&fts_sql).bind(match_expr).bind(fetch_cap);
        if let Some(ws_id) = workspace_id {
            fts_q = fts_q.bind(ws_id);
        }
        let fts_rows = fts_q.fetch_all(&mut *conn).await?;
        for row in fts_rows {
            let conversation_id: Uuid = row.try_get("conversation_id")?;
            let matched_row_id = normalize_row_id(row.try_get("row_id").ok());
            let matched_turn_ordinal: Option<i64> = row.try_get("turn_ordinal").ok().flatten();
            if let Some(&existing_idx) = index_by_conv.get(&conversation_id) {
                let hit = &mut hits[existing_idx];
                if hit.match_source.as_deref() == Some("title") {
                    hit.match_source = Some("both".to_string());
                    hit.snippet = row.try_get("snippet")?;
                    hit.matched_row_id = matched_row_id;
                    hit.matched_turn_ordinal = matched_turn_ordinal;
                }
                continue;
            }
            if hits.len() >= total_needed {
                continue;
            }
            index_by_conv.insert(conversation_id, hits.len());
            hits.push(ConversationSearchHit {
                conversation_id,
                workspace_id: row.try_get("workspace_id")?,
                title: row.try_get("title")?,
                snippet: row.try_get("snippet")?,
                match_source: Some("body".to_string()),
                matched_row_id,
                matched_turn_ordinal,
            });
        }
    } else {
        // Short query (< 3 chars per term) fallback where trigram MATCH has no 3-grams.
        let like_sql = format!(
            "SELECT s.id AS conversation_id, s.workspace_id AS workspace_id, s.name AS title, \
                    conversation_fts.row_id AS row_id, \
                    CASE WHEN ctr.sort_index >= 1000000 THEN ctr.sort_index / 1000000 ELSE NULL END AS turn_ordinal, \
                    conversation_fts.text AS raw_text \
             FROM conversation_fts \
             JOIN sessions s ON CAST(s.id AS TEXT) = conversation_fts.conversation_id \
                OR lower(hex(s.id)) = replace(lower(conversation_fts.conversation_id), '-', '') \
             LEFT JOIN conversation_timeline_rows ctr \
                ON ctr.conversation_id = s.id \
               AND ctr.row_id = conversation_fts.row_id \
               AND ctr.deleted_sequence IS NULL \
             WHERE conversation_fts.text LIKE ?1 ESCAPE '\\' \
               AND s.deleted_at IS NULL {} \
             ORDER BY s.pinned_at IS NULL, s.pinned_at DESC, {activity_order} DESC \
             LIMIT ?2",
            if workspace_id.is_some() {
                "AND s.workspace_id = ?3"
            } else {
                ""
            }
        );
        let mut like_q = sqlx::query(&like_sql).bind(pattern).bind(fetch_cap);
        if let Some(ws_id) = workspace_id {
            like_q = like_q.bind(ws_id);
        }
        let like_rows = like_q.fetch_all(&mut *conn).await?;
        for row in like_rows {
            let conversation_id: Uuid = row.try_get("conversation_id")?;
            let matched_row_id = normalize_row_id(row.try_get("row_id").ok());
            let matched_turn_ordinal: Option<i64> = row.try_get("turn_ordinal").ok().flatten();
            if let Some(&existing_idx) = index_by_conv.get(&conversation_id) {
                let hit = &mut hits[existing_idx];
                if hit.match_source.as_deref() == Some("title") {
                    let raw_text: String = row.try_get("raw_text")?;
                    hit.match_source = Some("both".to_string());
                    hit.snippet = highlight_short_excerpt(&raw_text, query);
                    hit.matched_row_id = matched_row_id;
                    hit.matched_turn_ordinal = matched_turn_ordinal;
                }
                continue;
            }
            if hits.len() >= total_needed {
                continue;
            }
            let raw_text: String = row.try_get("raw_text")?;
            index_by_conv.insert(conversation_id, hits.len());
            hits.push(ConversationSearchHit {
                conversation_id,
                workspace_id: row.try_get("workspace_id")?,
                title: row.try_get("title")?,
                snippet: highlight_short_excerpt(&raw_text, query),
                match_source: Some("body".to_string()),
                matched_row_id,
                matched_turn_ordinal,
            });
        }
    }
    Ok(())
}

/// Fallback scan over `conversation_timeline_rows` while `conversation-search.sqlite` is
/// warming up or recovering from corruption, ensuring search never errors or returns empty.
#[allow(clippy::too_many_arguments)]
async fn scan_timeline_rows_fallback(
    conn: &mut SqliteConnection,
    query: &str,
    pattern: &str,
    workspace_id: Option<Uuid>,
    total_needed: usize,
    activity_order: &str,
    hits: &mut Vec<ConversationSearchHit>,
    index_by_conv: &mut HashMap<Uuid, usize>,
) -> Result<(), sqlx::Error> {
    let sql = format!(
        "SELECT s.id AS conversation_id, s.workspace_id AS workspace_id, s.name AS title,
                ctr.row_id AS row_id,
                CASE WHEN ctr.sort_index >= 1000000 THEN ctr.sort_index / 1000000 ELSE NULL END AS turn_ordinal,
                ctr.row_json AS row_json
         FROM conversation_timeline_rows ctr
         JOIN sessions s ON s.id = ctr.conversation_id
         WHERE ctr.deleted_sequence IS NULL
           AND ctr.row_json LIKE ?1 ESCAPE '\\'
           AND s.deleted_at IS NULL {}
         ORDER BY s.pinned_at IS NULL, s.pinned_at DESC, {activity_order} DESC
         LIMIT ?2",
        if workspace_id.is_some() {
            "AND s.workspace_id = ?3"
        } else {
            ""
        }
    );
    let cap = ((total_needed as i64).saturating_mul(4)).max(16);
    let mut q = sqlx::query(&sql).bind(pattern).bind(cap);
    if let Some(ws_id) = workspace_id {
        q = q.bind(ws_id);
    }
    let rows = q.fetch_all(&mut *conn).await?;
    let lower_query = query.trim().to_lowercase();
    for row in rows {
        let raw_json: String = row.try_get("row_json")?;
        let Ok(parsed_row) = serde_json::from_str::<TimelineRow>(&raw_json) else {
            continue;
        };
        let Some((_role, text)) = extract_row_searchable_text(&parsed_row) else {
            continue;
        };
        if !text.to_lowercase().contains(&lower_query) {
            continue;
        }
        let conversation_id: Uuid = row.try_get("conversation_id")?;
        let matched_row_id: Option<String> = row.try_get("row_id").ok();
        let matched_turn_ordinal: Option<i64> = row.try_get("turn_ordinal").ok().flatten();
        let snippet = highlight_short_excerpt(&text, query);
        if let Some(&existing_idx) = index_by_conv.get(&conversation_id) {
            let hit = &mut hits[existing_idx];
            if hit.match_source.as_deref() == Some("title") {
                hit.match_source = Some("both".to_string());
                hit.snippet = snippet;
                hit.matched_row_id = matched_row_id;
                hit.matched_turn_ordinal = matched_turn_ordinal;
            }
            continue;
        }
        if hits.len() >= total_needed {
            continue;
        }
        index_by_conv.insert(conversation_id, hits.len());
        hits.push(ConversationSearchHit {
            conversation_id,
            workspace_id: row.try_get("workspace_id")?,
            title: row.try_get("title")?,
            snippet,
            match_source: Some("body".to_string()),
            matched_row_id,
            matched_turn_ordinal,
        });
    }
    Ok(())
}

/// Project a conversation and (re)index its row-level text. Used by backfill and
/// explicit rebuild paths.
pub async fn reindex_from_projection(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<(), sqlx::Error> {
    let _ = crate::ensure_legacy_jsonl_migrated_on_pool(pool, conversation_id).await?;
    let timeline = ConversationProjector::project(pool, conversation_id).await?;
    let mut conn = pool.acquire().await?;
    reindex_timeline_rows_on_conn(&mut conn, conversation_id, &timeline.rows).await
}

/// Index every conversation that has no FTS row yet.
///
/// For file-backed databases, backfills directly into the independent `conversation-search.sqlite`
/// sidecar without touching main `db.sqlite`'s FTS tables. Returns the number of conversations
/// indexed. Best-effort per conversation.
pub async fn backfill_missing(pool: &SqlitePool) -> Result<usize, sqlx::Error> {
    let main_db_file = {
        let mut conn = pool.acquire().await?;
        resolve_main_db_file(&mut conn).await
    };
    if let Some(main_db_path) = main_db_file
        && let Some(sidecar) = sidecar_for_main_db(&main_db_path).await
    {
        let rows = sqlx::query("SELECT id FROM sessions WHERE deleted_at IS NULL")
            .fetch_all(pool)
            .await?;
        if rows.is_empty() {
            return Ok(0);
        }
        let indexed_ids = sidecar_indexed_conversation_ids(&sidecar).await;
        let mut indexed = 0usize;
        for row in rows {
            let id: Uuid = row.try_get("id")?;
            if indexed_ids.contains(&id.simple().to_string()) {
                continue;
            }
            match reindex_from_projection(pool, id).await {
                Ok(()) => indexed += 1,
                Err(error) => tracing::warn!("search sidecar backfill failed for {id}: {error}"),
            }
        }
        sidecar.flush().await;
        return Ok(indexed);
    }

    {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        if !fts_rowid_index_is_backfilled(&mut tx).await? {
            sqlx::query(
                "DELETE FROM conversation_fts
                 WHERE rowid NOT IN (
                     SELECT MAX(rowid) FROM conversation_fts GROUP BY conversation_id, row_id
                 )",
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT OR REPLACE INTO conversation_fts_rowids(conversation_id, row_id, fts_rowid)
                 SELECT conversation_id, row_id, rowid FROM conversation_fts",
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT OR REPLACE INTO conversation_fts_rowids(conversation_id, row_id, fts_rowid)
                 VALUES (?, ?, 1)",
            )
            .bind(FTS_ROWID_INDEX_META_CONV)
            .bind(FTS_ROWID_INDEX_META_ROW)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
    }

    let rows = sqlx::query("SELECT id FROM sessions")
        .fetch_all(pool)
        .await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let indexed_ids: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT conversation_id FROM conversation_fts_rowids WHERE conversation_id != ?",
    )
    .bind(FTS_ROWID_INDEX_META_CONV)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|id| id.replace('-', "").to_ascii_lowercase())
    .collect();

    let mut indexed = 0usize;
    for row in rows {
        let id: Uuid = row.try_get("id")?;
        let normalized = id.simple().to_string();
        if indexed_ids.contains(&normalized) {
            continue;
        }
        match reindex_from_projection(pool, id).await {
            Ok(()) => indexed += 1,
            Err(error) => tracing::warn!("search backfill failed for {id}: {error}"),
        }
    }
    Ok(indexed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_ands_terms() {
        assert_eq!(
            to_fts_match_query("fix login").as_deref(),
            Some("\"fix\" \"login\"")
        );
    }

    #[test]
    fn single_term_is_quoted() {
        assert_eq!(to_fts_match_query("auth").as_deref(), Some("\"auth\""));
    }

    #[test]
    fn empty_or_whitespace_query_is_none() {
        assert_eq!(to_fts_match_query(""), None);
        assert_eq!(to_fts_match_query("   "), None);
    }

    #[test]
    fn fts5_syntax_is_neutralized() {
        let q = to_fts_match_query("a\" OR b*").unwrap();
        assert_eq!(q, "\"a\"\"\" \"OR\" \"b*\"");
    }
}

#[cfg(test)]
mod integration_tests {
    use std::str::FromStr;

    use db::models::conversation::{
        ConversationRecord, CreateConversationRecord, DbConversationSummary,
    };
    use sqlx::{
        SqlitePool,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    };

    use super::*;

    async fn pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    async fn seed(pool: &SqlitePool, workspace_id: Uuid, title: Option<&str>) -> Uuid {
        let id = Uuid::new_v4();
        ConversationRecord::create(
            pool,
            id,
            CreateConversationRecord {
                workspace_id,
                task_id: None,
                title,
                initial_prompt: None,
                status: None,
                executor: Some("agent"),
            },
        )
        .await
        .unwrap();
        id
    }

    #[tokio::test]
    async fn title_and_row_level_fts_search_with_soft_delete_cleanup() {
        let pool = pool().await;
        let ws = Uuid::new_v4();
        let conv = seed(&pool, ws, Some("修复登录页面")).await;
        let other = seed(&pool, ws, Some("其他事项")).await;
        let mut conn = pool.acquire().await.unwrap();

        upsert_fts_row_on_conn(
            &mut conn,
            other,
            "turn-1:assistant",
            "assistant",
            "定位到空指针异常原因",
        )
        .await
        .unwrap();

        let hits = search_conversations(&mut conn, "修复登录", None, 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].conversation_id, conv);
        assert_eq!(hits[0].title.as_deref(), Some("修复登录页面"));
        assert!(!hits[0].snippet.is_empty());

        assert!(
            search_conversations(&mut conn, "修复登录", Some(Uuid::new_v4()), 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            search_conversations(&mut conn, "修复登录", Some(ws), 10)
                .await
                .unwrap()
                .len(),
            1
        );

        // Row-level trigram FTS hit (>= 3 chars)
        let body_hits = search_conversations(&mut conn, "空指针", None, 10)
            .await
            .unwrap();
        assert_eq!(body_hits.len(), 1);
        assert_eq!(body_hits[0].conversation_id, other);
        assert!(body_hits[0].snippet.contains("[空指针]"));

        // Short CJK query (< 3 chars) fallback hit
        let short_hits = search_conversations(&mut conn, "定位", None, 10)
            .await
            .unwrap();
        assert_eq!(short_hits.len(), 1);
        assert_eq!(short_hits[0].conversation_id, other);

        // Soft-deleting the timeline row deletes its FTS entry in O(1)
        delete_fts_row_on_conn(&mut conn, other, "turn-1:assistant")
            .await
            .unwrap();
        assert!(
            search_conversations(&mut conn, "空指针", None, 10)
                .await
                .unwrap()
                .is_empty()
        );

        assert!(
            search_conversations(&mut conn, "不存在词组xyz", None, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn title_search_is_one_row_and_hides_deleted() {
        let pool = pool().await;
        let conv = seed(&pool, Uuid::new_v4(), Some("hello world")).await;
        let mut conn = pool.acquire().await.unwrap();
        let hits = search_conversations(&mut conn, "hello", None, 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        drop(conn);

        DbConversationSummary::set_title(&pool, conv, "hello brave world")
            .await
            .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        let hits = search_conversations(&mut conn, "hello", None, 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        drop(conn);

        DbConversationSummary::soft_delete(&pool, conv)
            .await
            .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        assert!(
            search_conversations(&mut conn, "hello", None, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn highlight_short_excerpt_handles_case_expansion_without_panic() {
        let excerpt = highlight_short_excerpt("İstanbul Ⱥbc ẞ K xy", "xy");
        assert!(excerpt.contains("[xy]"));

        let turkish = highlight_short_excerpt("İstanbul test", "i");
        assert!(turkish.contains("[İ]"));
    }

    #[test]
    fn tool_output_noise_filter_skips_oversized_base64_and_binary_while_keeping_summaries() {
        use agents::conversation::{
            ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole,
        };

        let oversized_stdout = "x".repeat(MAX_INDEXED_TOOL_OUTPUT_BYTES + 128);
        let base64_blob = format!("data:image/png;base64,{}", "A".repeat(512));
        let binary_blob = "hdr\0\x01\x02\x03\x04\x05\x06\x07binary".to_string();

        assert!(is_noisy_tool_blob(&oversized_stdout));
        assert!(is_noisy_tool_blob(&base64_blob));
        assert!(is_noisy_tool_blob(&binary_blob));
        assert!(!is_noisy_tool_blob("cargo test passed: 42 ok"));

        let row = TimelineRow {
            row_id: "turn-1:assistant".to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: "turn-1:assistant".to_string(),
                    role: TurnRole::Assistant,
                    timestamp: chrono::Utc::now(),
                    blocks: vec![
                        ContentBlock::Text {
                            text: format!(
                                "Assistant summary with inline image {base64_blob} preserved."
                            ),
                        },
                        ContentBlock::ToolUse {
                            tool_use_id: Some("call-1".to_string()),
                            tool_name: "run_shell_command".to_string(),
                            status: Some("completed".to_string()),
                            kind: Some("execute".to_string()),
                            input_preview: Some("cargo test -p conversations".to_string()),
                            meta: None,
                            images: Vec::new(),
                            started_at: None,
                            ended_at: None,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: Some("call-1".to_string()),
                            output_preview: Some(oversized_stdout.clone()),
                            is_error: false,
                            agent_stats: None,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: Some("call-2".to_string()),
                            output_preview: Some("compact summary: 12 tests passed".to_string()),
                            is_error: false,
                            agent_stats: None,
                        },
                        ContentBlock::ToolResult {
                            tool_use_id: Some("call-3".to_string()),
                            output_preview: Some(binary_blob),
                            is_error: false,
                            agent_stats: None,
                        },
                    ],
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: None,
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };

        let (role, extracted) =
            extract_row_searchable_text(&row).expect("searchable text extracted");
        assert_eq!(role, "assistant");
        assert!(extracted.contains("Assistant summary"));
        assert!(extracted.contains("run_shell_command"));
        assert!(extracted.contains("cargo test -p conversations"));
        assert!(extracted.contains("compact summary: 12 tests passed"));
        assert!(!extracted.contains(";base64,"));
        assert!(!extracted.contains(&oversized_stdout));
        assert!(!extracted.contains("binary"));
    }

    #[tokio::test]
    async fn conversation_search_sqlite_corruption_auto_heals_and_rebuilds_from_main_db() {
        use agents::conversation::{
            ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole,
        };
        use db::{
            DBService, models::conversation_timeline_row::ConversationTimelineRowRecord,
        };

        let temp = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(temp.path())
            .await
            .expect("open disk DBService");

        let project_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let ws_id = Uuid::new_v4();
        let conv_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO projects (id, name, root_path, hidden) VALUES (?1, 'SearchProj', ?2, 0)",
        )
        .bind(project_id)
        .bind(temp.path().to_string_lossy().to_string())
        .execute(db.write_pool())
        .await
        .expect("insert project");
        sqlx::query(
            "INSERT INTO tasks (id, project_id, title, status) VALUES (?1, ?2, 'SearchTask', 'todo')",
        )
        .bind(task_id)
        .bind(project_id)
        .execute(db.write_pool())
        .await
        .expect("insert task");
        sqlx::query(
            "INSERT INTO workspaces (id, project_id, task_id, branch, use_worktree) VALUES (?1, ?2, ?3, 'main', 0)",
        )
        .bind(ws_id)
        .bind(project_id)
        .bind(task_id)
        .execute(db.write_pool())
        .await
        .expect("insert workspace");
        sqlx::query(
            "INSERT INTO sessions (id, workspace_id, name, status, created_at, updated_at)
             VALUES (?1, ?2, 'Sidecar Recovery Session', 'todo', datetime('now'), datetime('now'))",
        )
        .bind(conv_id)
        .bind(ws_id)
        .execute(db.write_pool())
        .await
        .expect("insert session");

        let timeline_row = TimelineRow {
            row_id: "turn-1:assistant".to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: "turn-1:assistant".to_string(),
                    role: TurnRole::Assistant,
                    timestamp: chrono::Utc::now(),
                    blocks: vec![ContentBlock::Text {
                        text: "Unique recovery needle: HeliosNebula99 verified".to_string(),
                    }],
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: None,
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        let row_json = serde_json::to_string(&timeline_row).expect("serialize timeline row");
        {
            let mut wconn = db.writer().acquire().await.expect("writer conn");
            ConversationTimelineRowRecord::upsert_row_on_conn(
                &mut wconn,
                conv_id,
                Some(1),
                &timeline_row.row_id,
                1,
                &row_json,
            )
            .await
            .expect("insert timeline row");
            upsert_fts_from_timeline_row_on_conn(&mut wconn, conv_id, &timeline_row)
                .await
                .expect("enqueue sidecar index");
        }

        // Verify sidecar file exists beside db.sqlite and returns accurate hits.
        let sidecar_path = temp.path().join(SEARCH_SIDECAR_FILENAME);
        let main_db_path = temp.path().join("db.sqlite");
        let sidecar = sidecar_for_main_db(&main_db_path)
            .await
            .expect("sidecar opened");
        sidecar.flush().await;
        assert!(
            sidecar_path.exists(),
            "conversation-search.sqlite must be created beside db.sqlite"
        );

        // Confirm main db.sqlite's `conversation_fts` was NOT written during the transaction.
        let main_fts_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM conversation_fts")
                .fetch_one(db.read_pool())
                .await
                .expect("count main fts");
        assert_eq!(
            main_fts_count, 0,
            "file-backed FTS writes must bypass main db.sqlite write transaction"
        );

        {
            let mut rconn = db.reader().acquire().await.expect("reader conn");
            let initial_hits = search_conversations(&mut rconn, "HeliosNebula99", None, 10)
                .await
                .expect("initial sidecar search");
            assert_eq!(initial_hits.len(), 1);
            assert_eq!(initial_hits[0].conversation_id, conv_id);
            assert!(
                initial_hits[0].snippet.contains("[HeliosNebula99]"),
                "expected highlighted snippet, got: {}",
                initial_hits[0].snippet
            );
        }

        // Wait briefly if initial startup rebuild is in flight, then record its count.
        let init_wait = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while sidecar.is_rebuilding() && tokio::time::Instant::now() < init_wait {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let rebuilds_before_corrupt = sidecar.rebuild_count();

        // Release Windows handles on the sidecar pool, then corrupt conversation-search.sqlite header bytes!
        sidecar.close_pool().await;
        std::fs::write(
            &sidecar_path,
            b"CORRUPT_HEADER_BYTES_NOT_A_SQLITE_DATABASE_FILE_0123456789",
        )
        .expect("corrupt conversation-search.sqlite header");

        // Main conversation writes must continue succeeding without error even while sidecar is corrupt.
        let extra_conv = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO sessions (id, workspace_id, name, status, created_at, updated_at)
             VALUES (?1, ?2, 'Post-Corrupt Write Session', 'todo', datetime('now'), datetime('now'))",
        )
        .bind(extra_conv)
        .bind(ws_id)
        .execute(db.write_pool())
        .await
        .expect("main DB writes must never fail when search sidecar is corrupt");

        // Searching triggers automatic corruption detection + self-healing rebuild from main db.sqlite
        // AND still returns the accurate hit immediately via main DB fallback.
        {
            let mut rconn = db.reader().acquire().await.expect("reader conn");
            let immediate_hits = search_conversations(&mut rconn, "HeliosNebula99", None, 10)
                .await
                .expect("search must succeed while recovering corrupt sidecar");
            assert_eq!(immediate_hits.len(), 1);
            assert_eq!(immediate_hits[0].conversation_id, conv_id);
        }

        // Wait for background rebuild from main db.sqlite to complete.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while sidecar.rebuild_count() <= rebuilds_before_corrupt {
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected background rebuild of conversation-search.sqlite to finish"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        // Subsequent search hits come straight from the healed, rebuilt conversation-search.sqlite!
        {
            let mut rconn = db.reader().acquire().await.expect("reader conn");
            let healed_hits = search_conversations(&mut rconn, "HeliosNebula99", None, 10)
                .await
                .expect("search on healed sidecar");
            assert_eq!(healed_hits.len(), 1);
            assert_eq!(healed_hits[0].conversation_id, conv_id);
            assert!(
                healed_hits[0].snippet.contains("[HeliosNebula99]"),
                "healed sidecar must serve FTS5 highlighted snippet, got: {}",
                healed_hits[0].snippet
            );
        }

        close_sidecar_for_dir(temp.path()).await;
        db.close_reader().await;
        db.write_pool().close().await;
    }
}
