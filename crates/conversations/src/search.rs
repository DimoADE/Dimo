//! Row-level trigram FTS5 (`conversation_fts`) maintenance and full-text + title search.
//!
//! File-backed databases route all FTS5 indexing asynchronously to an independent
//! `conversation-search.sqlite` sidecar database (see [`sidecar`]), keeping FTS writes
//! completely outside main `db.sqlite` `BEGIN IMMEDIATE` write transactions and
//! self-healing transparently if the search index is missing or corrupt. In-memory
//! test databases fall back cleanly to the in-connection `conversation_fts` table.

pub mod sidecar;
#[cfg(test)]
mod sidecar_tests;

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
    SearchWriteOp, SidecarMatchRow, enqueue_write_ops_for_conn, extract_searchable_row_filtered,
    resolve_main_db_file, sidecar_indexed_conversation_ids,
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
    let trimmed = text.trim();
    if enqueue_write_ops_for_conn(&mut *conn, || {
        if trimmed.is_empty() {
            vec![SearchWriteOp::DeleteRow {
                conversation_id,
                row_id: row_id.to_string(),
            }]
        } else {
            vec![SearchWriteOp::UpsertRow {
                conversation_id,
                row_id: row_id.to_string(),
                role: role.to_string(),
                text: trimmed.to_string(),
            }]
        }
    })
    .await
    {
        return Ok(());
    }

    delete_fts_row_in_conn(&mut *conn, conversation_id, row_id).await?;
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
    if enqueue_write_ops_for_conn(&mut *conn, || {
        vec![SearchWriteOp::DeleteRow {
            conversation_id,
            row_id: row_id.to_string(),
        }]
    })
    .await
    {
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
    if enqueue_write_ops_for_conn(&mut *conn, || {
        row_ids
            .iter()
            .map(|row_id| SearchWriteOp::DeleteRow {
                conversation_id,
                row_id: row_id.clone(),
            })
            .collect()
    })
    .await
    {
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

    if enqueue_write_ops_for_conn(&mut *conn, || {
        let extracted: Vec<(String, String, String)> = rows
            .iter()
            .filter_map(|row| {
                extract_row_searchable_text(row)
                    .map(|(role, text)| (row.row_id.clone(), role.to_string(), text))
            })
            .collect();
        vec![SearchWriteOp::ReplaceConversation {
            conversation_id,
            rows: extracted,
        }]
    })
    .await
    {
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
    if enqueue_write_ops_for_conn(&mut *conn, || {
        vec![SearchWriteOp::DeleteConversation { conversation_id }]
    })
    .await
    {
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

/// Optional scope restricting conversation search results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchScope {
    All,
    Workspace(Uuid),
    Project(Uuid),
}

impl SearchScope {
    fn from_workspace_opt(workspace_id: Option<Uuid>) -> Self {
        match workspace_id {
            Some(id) => Self::Workspace(id),
            None => Self::All,
        }
    }

    fn sql_clause(self, param_idx: usize) -> String {
        match self {
            Self::All => String::new(),
            Self::Workspace(_) => format!("AND s.workspace_id = ?{param_idx}"),
            Self::Project(_) => format!(
                "AND s.workspace_id IN (SELECT id FROM workspaces WHERE project_id = ?{param_idx})"
            ),
        }
    }

    fn bind_id(self) -> Option<Uuid> {
        match self {
            Self::All => None,
            Self::Workspace(id) | Self::Project(id) => Some(id),
        }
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
    search_conversations_scoped_with_offset(
        conn,
        query,
        SearchScope::from_workspace_opt(workspace_id),
        limit,
        0,
    )
    .await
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
    search_conversations_scoped_with_offset(
        conn,
        query,
        SearchScope::from_workspace_opt(workspace_id),
        limit,
        offset,
    )
    .await
}

/// Combined session title + row-level `conversation_fts` search restricted by [`SearchScope`]
/// (all workspaces, a single workspace, or all workspaces under a project).
pub async fn search_conversations_scoped_with_offset(
    conn: &mut SqliteConnection,
    query: &str,
    scope: SearchScope,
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
        scope.sql_clause(3)
    );
    let mut title_q = sqlx::query(&title_sql)
        .bind(&pattern)
        .bind(total_needed as i64);
    if let Some(scope_id) = scope.bind_id() {
        title_q = title_q.bind(scope_id);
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
    {
        let allowed_conv_ids: Option<HashSet<Uuid>> = match scope {
            SearchScope::Workspace(ws_id) => {
                let ids: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM sessions WHERE workspace_id = ?1 AND deleted_at IS NULL",
                )
                .bind(ws_id)
                .fetch_all(&mut *conn)
                .await?;
                Some(ids.into_iter().collect())
            }
            SearchScope::Project(project_id) => {
                let ids: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM sessions
                     WHERE deleted_at IS NULL
                       AND workspace_id IN (SELECT id FROM workspaces WHERE project_id = ?1)",
                )
                .bind(project_id)
                .fetch_all(&mut *conn)
                .await?;
                Some(ids.into_iter().collect())
            }
            SearchScope::All => None,
        };
        if allowed_conv_ids.as_ref().is_some_and(HashSet::is_empty) {
            handled_by_sidecar = true;
        } else {
            let unique_conv_cap = total_needed.saturating_mul(8).clamp(64, 400);
            if let Some(sidecar_rows) = sidecar
                .search_body(
                    query,
                    trigram_expr.as_deref(),
                    &pattern,
                    allowed_conv_ids.as_ref(),
                    unique_conv_cap,
                )
                .await
            {
                handled_by_sidecar = true;
                hydrate_sidecar_hits(
                    &mut *conn,
                    query,
                    scope,
                    total_needed,
                    activity_order,
                    sidecar_rows,
                    &mut hits,
                    &mut index_by_conv,
                )
                .await?;
            }
        }
    }

    if !handled_by_sidecar {
        let fallback_res = search_main_db_body_fts(
            &mut *conn,
            query,
            trigram_expr.as_deref(),
            &pattern,
            scope,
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
                scope,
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
    scope: SearchScope,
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
    let scope_clause = scope.sql_clause(conv_ids.len() + 1);
    let sql = format!(
        "SELECT s.id AS conversation_id, s.workspace_id AS workspace_id, s.name AS title
         FROM sessions s
         WHERE s.id IN ({placeholders})
           AND s.deleted_at IS NULL {scope_clause}
         ORDER BY s.pinned_at IS NULL, s.pinned_at DESC, {activity_order} DESC"
    );
    let mut q = sqlx::query(&sql);
    for id in &conv_ids {
        q = q.bind(*id);
    }
    if let Some(scope_id) = scope.bind_id() {
        q = q.bind(scope_id);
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
    scope: SearchScope,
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
            scope.sql_clause(3)
        );
        let mut fts_q = sqlx::query(&fts_sql).bind(match_expr).bind(fetch_cap);
        if let Some(scope_id) = scope.bind_id() {
            fts_q = fts_q.bind(scope_id);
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
            scope.sql_clause(3)
        );
        let mut like_q = sqlx::query(&like_sql).bind(pattern).bind(fetch_cap);
        if let Some(scope_id) = scope.bind_id() {
            like_q = like_q.bind(scope_id);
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
    scope: SearchScope,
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
        scope.sql_clause(3)
    );
    let cap = ((total_needed as i64).saturating_mul(4)).max(16);
    let mut q = sqlx::query(&sql).bind(pattern).bind(cap);
    if let Some(scope_id) = scope.bind_id() {
        q = q.bind(scope_id);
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
        if sidecar.is_rebuilding() {
            return Ok(0);
        }
        let rows = sqlx::query("SELECT id FROM sessions WHERE deleted_at IS NULL")
            .fetch_all(pool)
            .await?;
        if rows.is_empty() {
            sidecar.mark_ready().await;
            return Ok(0);
        }
        let indexed_ids = sidecar_indexed_conversation_ids(&sidecar).await;
        let mut indexed = 0usize;
        for row in rows {
            if sidecar.is_rebuilding() {
                return Ok(indexed);
            }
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
        if !sidecar.is_rebuilding() {
            sidecar.mark_ready().await;
        }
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
