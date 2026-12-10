//! Independent `conversation-search.sqlite` sidecar database and async debounced indexer.
//!
//! Keeps FTS5 trigram indexing completely outside the main `db.sqlite` `BEGIN IMMEDIATE`
//! write transaction, filters noisy tool output blobs, and self-heals automatically if
//! `conversation-search.sqlite` is missing, unreadable, or `SQLITE_CORRUPT`.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use agents::conversation::{ContentBlock, ConversationTimelineRow, TimelineRow, TurnRole};
use chrono::Utc;
use sqlx::{
    Row, SqliteConnection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use tokio::sync::{RwLock, mpsc, oneshot};
use uuid::Uuid;

/// Filename of the independent search sidecar stored beside `db.sqlite`.
pub const SEARCH_SIDECAR_FILENAME: &str = "conversation-search.sqlite";
/// Maximum raw byte size of a tool input/output preview indexed into FTS5 (4 KiB).
pub const MAX_INDEXED_TOOL_OUTPUT_BYTES: usize = 4 * 1024;
/// Default debounce window before committing a coalesced search-index batch.
pub const DEFAULT_SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);
const MAX_BATCH_OPS: usize = 128;
const QUEUE_CAPACITY: usize = 4_096;
const INDEXED_SENTINEL_ROW_ID: &str = "__indexed__";
const META_READY_KEY: &str = "index_ready_v1";

/// Raw match row returned by `conversation-search.sqlite` before hydrating session metadata
/// from main `db.sqlite`.
#[derive(Debug, Clone)]
pub(crate) struct SidecarMatchRow {
    pub conversation_id: Uuid,
    pub row_id: String,
    pub snippet: String,
    /// `true` when `snippet` is already FTS5-highlighted, `false` when it is raw text
    /// from a short-query (`< 3` char) `LIKE` fallback.
    pub is_highlighted: bool,
}

#[derive(Debug)]
enum SearchWriteOp {
    UpsertRow {
        conversation_id: Uuid,
        row_id: String,
        role: String,
        text: String,
    },
    DeleteRow {
        conversation_id: Uuid,
        row_id: String,
    },
    DeleteConversation {
        conversation_id: Uuid,
    },
    ReplaceConversation {
        conversation_id: Uuid,
        rows: Vec<(String, String, String)>,
    },
    Flush(oneshot::Sender<()>),
    Shutdown,
}

/// Strip inline `data:...;base64,...` URIs and drop raw base64/binary/oversized blobs so
/// FTS5 trigram indexes remain compact and responsive.
pub fn is_noisy_tool_blob(text: &str) -> bool {
    if text.len() > MAX_INDEXED_TOOL_OUTPUT_BYTES {
        return true;
    }
    if text.is_empty() {
        return true;
    }
    if text.contains('\0') {
        return true;
    }
    let lowered = text.to_ascii_lowercase();
    if lowered.contains(";base64,") {
        return true;
    }

    // Reject binary/control-heavy output (> 10% non-whitespace control characters).
    let mut control_count = 0usize;
    let mut total_chars = 0usize;
    let mut max_b64_run = 0usize;
    let mut current_b64_run = 0usize;
    for ch in text.chars() {
        total_chars += 1;
        if ch.is_control() && !matches!(ch, '\n' | '\r' | '\t') {
            control_count += 1;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=' | '_' | '-') {
            current_b64_run += 1;
            if current_b64_run > max_b64_run {
                max_b64_run = current_b64_run;
            }
        } else {
            current_b64_run = 0;
        }
    }
    if total_chars > 0 && control_count.saturating_mul(10) > total_chars {
        return true;
    }
    // Contiguous >= 256-char token without whitespace (typical base64/hex dump/minified bundle).
    if max_b64_run >= 256 {
        return true;
    }
    false
}

/// Remove inline `data:<mime>;base64,<payload>` sequences from otherwise normal user/assistant text.
pub fn strip_inline_base64_uris(text: &str) -> String {
    if !text.contains(";base64,") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find("data:") {
        out.push_str(&rest[..idx]);
        let candidate = &rest[idx..];
        let token_end = candidate
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>'))
            .unwrap_or(candidate.len());
        let token = &candidate[..token_end];
        if token.contains(";base64,") && token.len() > 64 {
            rest = &candidate[token_end..];
        } else {
            out.push_str("data:");
            rest = &candidate[5..];
        }
    }
    out.push_str(rest);
    out
}

/// Extract searchable `(role, text)` from a single [`TimelineRow`] with tool-output noise filtering.
///
/// - User prompts and assistant replies (`ContentBlock::Text`) are indexed (stripping inline base64 URIs).
/// - Tool names (`ContentBlock::ToolUse::tool_name`) and concise non-noisy previews (`<= 4 KiB`) are indexed.
/// - Oversized (`> 4 KiB`), base64, or binary tool stdout blobs, thinking blocks, and images are skipped.
pub(crate) fn extract_searchable_row_filtered(row: &TimelineRow) -> Option<(&'static str, String)> {
    let ConversationTimelineRow::MessageTurn { turn, .. } = &row.row else {
        return None;
    };
    let role = match turn.role {
        TurnRole::User => "user",
        TurnRole::Assistant => "assistant",
        _ => return None,
    };
    let mut parts: Vec<String> = Vec::new();
    for block in &turn.blocks {
        match block {
            ContentBlock::Text { text } => {
                let cleaned = strip_inline_base64_uris(text);
                let trimmed = cleaned.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_string());
                }
            }
            ContentBlock::ToolUse {
                tool_name,
                input_preview,
                ..
            } => {
                let name = tool_name.trim();
                if !name.is_empty() {
                    parts.push(name.to_string());
                }
                if let Some(preview) = input_preview.as_deref().map(str::trim)
                    && !preview.is_empty()
                    && !is_noisy_tool_blob(preview)
                {
                    parts.push(preview.to_string());
                }
            }
            ContentBlock::ToolResult { output_preview, .. } => {
                if let Some(preview) = output_preview.as_deref().map(str::trim)
                    && !preview.is_empty()
                    && !is_noisy_tool_blob(preview)
                {
                    parts.push(preview.to_string());
                }
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some((role, parts.join("\n")))
}

/// Returns `true` if `err` indicates `conversation-search.sqlite` is corrupt, unreadable,
/// or has a damaged FTS5 virtual table.
pub fn is_search_sidecar_corrupt_error(err: &sqlx::Error) -> bool {
    if db::is_sqlite_corrupt_error(err) {
        return true;
    }
    let text = err.to_string().to_ascii_lowercase();
    text.contains("vtable constructor failed")
        || text.contains("malformed inverted index")
        || text.contains("fts5:")
        || text.contains("sqlite_corrupt")
        || text.contains("sqlite_notadb")
        || text.contains("disk i/o error")
}

/// Independent sidecar search index (`conversation-search.sqlite`) with async debounced
/// batch commits and automatic corruption recovery + background rebuild from main `db.sqlite`.
pub struct SearchSidecar {
    data_dir: PathBuf,
    sidecar_path: PathBuf,
    main_db_path: PathBuf,
    pool: Arc<RwLock<Option<SqlitePool>>>,
    write_tx: mpsc::Sender<SearchWriteOp>,
    pending_ops: Arc<AtomicUsize>,
    rebuilding: Arc<AtomicBool>,
    rebuild_count: Arc<AtomicU64>,
    recover_lock: Arc<tokio::sync::Mutex<()>>,
}

impl SearchSidecar {
    /// Open (or recover) `conversation-search.sqlite` inside `data_dir` with the specified
    /// debounce window. Never returns an error to callers even if the file on disk is corrupt:
    /// corrupt files are quarantined/removed and rebuilt in the background.
    pub async fn open_at(
        data_dir: PathBuf,
        main_db_path: PathBuf,
        debounce: Duration,
    ) -> Arc<Self> {
        let sidecar_path = data_dir.join(SEARCH_SIDECAR_FILENAME);
        let (pool_opt, needs_rebuild) = open_or_heal_sidecar_pool(&sidecar_path).await;
        let pool = Arc::new(RwLock::new(pool_opt));
        let (write_tx, write_rx) = mpsc::channel(QUEUE_CAPACITY);
        let pending_ops = Arc::new(AtomicUsize::new(0));
        let rebuilding = Arc::new(AtomicBool::new(false));
        let rebuild_count = Arc::new(AtomicU64::new(0));
        let recover_lock = Arc::new(tokio::sync::Mutex::new(()));

        let sidecar = Arc::new(Self {
            data_dir,
            sidecar_path,
            main_db_path,
            pool,
            write_tx,
            pending_ops,
            rebuilding,
            rebuild_count,
            recover_lock,
        });

        spawn_debounced_writer(Arc::clone(&sidecar), write_rx, debounce);

        if needs_rebuild && sidecar.main_db_path.exists() {
            sidecar.trigger_background_rebuild();
        }
        sidecar
    }

    pub fn sidecar_path(&self) -> &Path {
        &self.sidecar_path
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn is_rebuilding(&self) -> bool {
        self.rebuilding.load(Ordering::Acquire)
    }

    pub fn rebuild_count(&self) -> u64 {
        self.rebuild_count.load(Ordering::Acquire)
    }

    pub fn pending_count(&self) -> usize {
        self.pending_ops.load(Ordering::Acquire)
    }

    /// Non-blocking enqueue of a single row upsert (called outside or during main DB writes
    /// with zero blocking on `conversation-search.sqlite`).
    pub fn enqueue_upsert_row(
        &self,
        conversation_id: Uuid,
        row_id: String,
        role: String,
        text: String,
    ) {
        self.enqueue(SearchWriteOp::UpsertRow {
            conversation_id,
            row_id,
            role,
            text,
        });
    }

    pub fn enqueue_delete_row(&self, conversation_id: Uuid, row_id: String) {
        self.enqueue(SearchWriteOp::DeleteRow {
            conversation_id,
            row_id,
        });
    }

    pub fn enqueue_delete_conversation(&self, conversation_id: Uuid) {
        self.enqueue(SearchWriteOp::DeleteConversation { conversation_id });
    }

    pub fn enqueue_replace_conversation(
        &self,
        conversation_id: Uuid,
        rows: Vec<(String, String, String)>,
    ) {
        self.enqueue(SearchWriteOp::ReplaceConversation {
            conversation_id,
            rows,
        });
    }

    fn enqueue(&self, op: SearchWriteOp) {
        self.pending_ops.fetch_add(1, Ordering::AcqRel);
        if self.write_tx.try_send(op).is_err() {
            self.pending_ops.fetch_sub(1, Ordering::AcqRel);
            tracing::debug!(
                path = %self.sidecar_path.display(),
                "search sidecar write queue saturated; update will be reconciled on rebuild"
            );
        }
    }

    /// Wait for any pending debounced search writes to commit (fast no-op when queue is empty).
    pub async fn flush(&self) {
        if self.pending_ops.load(Ordering::Acquire) == 0 {
            return;
        }
        let (tx, rx) = oneshot::channel();
        if self.write_tx.send(SearchWriteOp::Flush(tx)).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(2), rx).await;
        }
    }

    /// Close the sidecar pool explicitly (used in tests before simulating on-disk corruption
    /// on Windows where open handles block file writes).
    pub async fn close_pool(&self) {
        let old = self.pool.write().await.take();
        if let Some(pool) = old {
            pool.close().await;
        }
    }

    /// Close pool and stop background writer cleanly.
    pub async fn shutdown(&self) {
        let _ = self.write_tx.try_send(SearchWriteOp::Shutdown);
        self.close_pool().await;
    }

    /// Quarantine/remove a corrupt `conversation-search.sqlite`, open a fresh clean index,
    /// and schedule a background rebuild from main `db.sqlite`.
    pub async fn self_heal_and_schedule_rebuild(self: &Arc<Self>, reason: &str) -> bool {
        let _guard = self.recover_lock.lock().await;
        tracing::warn!(
            path = %self.sidecar_path.display(),
            reason,
            "conversation-search.sqlite corruption/error detected; recreating sidecar and scheduling background rebuild"
        );
        if let Some(old_pool) = self.pool.write().await.take() {
            old_pool.close().await;
        }
        quarantine_or_remove_sidecar_files(&self.sidecar_path);
        let fresh = open_fresh_sidecar_pool(&self.sidecar_path).await;
        let ok = fresh.is_some();
        *self.pool.write().await = fresh;
        if ok && self.main_db_path.exists() {
            self.trigger_background_rebuild();
        }
        ok
    }

    /// Trigger a non-overlapping background rebuild from main `db.sqlite` (`ReadPool`).
    pub fn trigger_background_rebuild(self: &Arc<Self>) {
        if self
            .rebuilding
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let sidecar = Arc::clone(self);
        tokio::spawn(async move {
            let result = sidecar.rebuild_from_main_db_path().await;
            sidecar.rebuilding.store(false, Ordering::Release);
            match result {
                Ok(indexed) => {
                    sidecar.rebuild_count.fetch_add(1, Ordering::AcqRel);
                    tracing::info!(
                        indexed,
                        path = %sidecar.sidecar_path.display(),
                        "rebuilt conversation-search.sqlite from main db.sqlite"
                    );
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        path = %sidecar.sidecar_path.display(),
                        "background conversation-search.sqlite rebuild failed"
                    );
                }
            }
        });
    }

    /// Rebuild `conversation-search.sqlite` synchronously from an explicit main DB pool
    /// (typically a `ReadPool`).
    pub async fn rebuild_from_main_pool(
        self: &Arc<Self>,
        main_pool: &SqlitePool,
    ) -> Result<usize, sqlx::Error> {
        let pool = self.ensure_pool().await?;
        let sessions: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM sessions WHERE deleted_at IS NULL")
                .fetch_all(main_pool)
                .await?;

        let mut indexed_convs = 0usize;
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM conversation_fts")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM conversation_fts_rowids")
            .execute(&mut *tx)
            .await?;

        for conv_id in sessions {
            let conv_str = conv_id.to_string();
            let timeline_jsons: Vec<String> = sqlx::query_scalar(
                "SELECT row_json FROM conversation_timeline_rows
                 WHERE conversation_id = ?1 AND deleted_sequence IS NULL
                 ORDER BY sort_index ASC",
            )
            .bind(conv_id)
            .fetch_all(main_pool)
            .await?;

            let mut inserted = 0usize;
            for raw in timeline_jsons {
                if let Ok(row) = serde_json::from_str::<TimelineRow>(&raw)
                    && let Some((role, text)) = extract_searchable_row_filtered(&row)
                {
                    insert_sidecar_row(&mut tx, &conv_str, &row.row_id, role, &text).await?;
                    inserted += 1;
                }
            }

            // Also fall back to legacy `conversation_fts` rows in main `db.sqlite` when a
            // conversation has not yet materialized `conversation_timeline_rows`.
            if inserted == 0 {
                let legacy_rows: Vec<(String, String, String)> = sqlx::query_as(
                    "SELECT row_id, role, text FROM conversation_fts
                     WHERE conversation_id = ?1 AND text != ''",
                )
                .bind(&conv_str)
                .fetch_all(main_pool)
                .await
                .unwrap_or_default();
                for (row_id, role, text) in legacy_rows {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() && !is_noisy_tool_blob(trimmed) {
                        insert_sidecar_row(&mut tx, &conv_str, &row_id, &role, trimmed).await?;
                        inserted += 1;
                    }
                }
            }

            if inserted == 0 {
                insert_sidecar_row(&mut tx, &conv_str, INDEXED_SENTINEL_ROW_ID, "system", "")
                    .await?;
            }
            indexed_convs += 1;
        }

        sqlx::query("INSERT OR REPLACE INTO search_index_meta(key, value) VALUES (?1, '1')")
            .bind(META_READY_KEY)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(indexed_convs)
    }

    async fn rebuild_from_main_db_path(self: &Arc<Self>) -> Result<usize, sqlx::Error> {
        if !self.main_db_path.exists() {
            return Ok(0);
        }
        let read_options = SqliteConnectOptions::new()
            .filename(&self.main_db_path)
            .read_only(true)
            .busy_timeout(Duration::from_secs(5))
            .pragma("query_only", "ON");
        let main_read_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(read_options)
            .await?;
        let res = self.rebuild_from_main_pool(&main_read_pool).await;
        main_read_pool.close().await;
        res
    }

    /// Query `conversation-search.sqlite` for matching body rows.
    ///
    /// Returns `Ok(Some(matches))` when the sidecar is healthy and ready, or `Ok(None)` when
    /// the sidecar is unavailable/warming up (or just self-healed from corruption), signaling
    /// the caller to fall back cleanly to main `db.sqlite`!
    pub(crate) async fn search_body(
        self: &Arc<Self>,
        query: &str,
        trigram_match_expr: Option<&str>,
        like_pattern: &str,
        fetch_cap: i64,
    ) -> Option<Vec<SidecarMatchRow>> {
        self.flush().await;

        let pool = match self.ensure_pool().await {
            Ok(pool) => pool,
            Err(error) => {
                self.self_heal_and_schedule_rebuild(&error.to_string())
                    .await;
                return None;
            }
        };

        // Fast header/integrity probe if file disappeared or was overwritten externally.
        let query_result: Result<Vec<SidecarMatchRow>, sqlx::Error> =
            if let Some(match_expr) = trigram_match_expr {
                query_sidecar_trigram(&pool, match_expr, fetch_cap).await
            } else {
                query_sidecar_like(&pool, like_pattern, fetch_cap).await
            };

        match query_result {
            Ok(rows) => {
                // If sidecar returned no hits and is still warming up / never marked ready,
                // let caller consult main DB fallback too.
                if rows.is_empty() && !self.is_populated(&pool).await {
                    if self.main_db_path.exists() && !self.is_rebuilding() {
                        self.trigger_background_rebuild();
                    }
                    return None;
                }
                let _ = query;
                Some(rows)
            }
            Err(error) => {
                if is_search_sidecar_corrupt_error(&error) {
                    self.self_heal_and_schedule_rebuild(&error.to_string())
                        .await;
                } else {
                    tracing::warn!(
                        %error,
                        path = %self.sidecar_path.display(),
                        "conversation-search.sqlite query failed; falling back to main DB"
                    );
                }
                None
            }
        }
    }

    async fn is_populated(&self, pool: &SqlitePool) -> bool {
        let ready: Option<String> =
            sqlx::query_scalar("SELECT value FROM search_index_meta WHERE key = ?1")
                .bind(META_READY_KEY)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten();
        if ready.as_deref() == Some("1") {
            return true;
        }
        let has_rows: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM conversation_fts_rowids LIMIT 1)",
        )
        .fetch_one(pool)
        .await
        .unwrap_or(0);
        has_rows != 0
    }

    async fn ensure_pool(self: &Arc<Self>) -> Result<SqlitePool, sqlx::Error> {
        if let Some(pool) = self.pool.read().await.clone()
            && !pool.is_closed()
        {
            return Ok(pool);
        }
        let _guard = self.recover_lock.lock().await;
        if let Some(pool) = self.pool.read().await.clone()
            && !pool.is_closed()
        {
            return Ok(pool);
        }
        let (opened, needs_rebuild) = open_or_heal_sidecar_pool(&self.sidecar_path).await;
        if needs_rebuild && self.main_db_path.exists() {
            self.trigger_background_rebuild();
        }
        match opened {
            Some(pool) => {
                *self.pool.write().await = Some(pool.clone());
                Ok(pool)
            }
            None => Err(sqlx::Error::Protocol(format!(
                "unable to open search sidecar at {}",
                self.sidecar_path.display()
            ))),
        }
    }

    async fn apply_batch(self: &Arc<Self>, ops: Vec<SearchWriteOp>) {
        if ops.is_empty() {
            return;
        }
        let pool = match self.ensure_pool().await {
            Ok(pool) => pool,
            Err(error) => {
                self.self_heal_and_schedule_rebuild(&error.to_string())
                    .await;
                return;
            }
        };
        if let Err(error) = commit_sidecar_ops(&pool, &ops).await {
            if is_search_sidecar_corrupt_error(&error) {
                if self
                    .self_heal_and_schedule_rebuild(&error.to_string())
                    .await
                    && let Ok(fresh_pool) = self.ensure_pool().await
                {
                    let _ = commit_sidecar_ops(&fresh_pool, &ops).await;
                }
            } else {
                tracing::warn!(
                    %error,
                    path = %self.sidecar_path.display(),
                    "failed to commit search sidecar batch"
                );
            }
        }
    }
}

async fn query_sidecar_trigram(
    pool: &SqlitePool,
    match_expr: &str,
    fetch_cap: i64,
) -> Result<Vec<SidecarMatchRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT conversation_id, row_id, snippet(conversation_fts, 3, '[', ']', '…', 24) AS snippet
         FROM conversation_fts
         WHERE conversation_fts MATCH ?1
         LIMIT ?2",
    )
    .bind(match_expr)
    .bind(fetch_cap)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let conv_str: String = row.try_get("conversation_id")?;
        if let Ok(conversation_id) = Uuid::parse_str(&conv_str) {
            out.push(SidecarMatchRow {
                conversation_id,
                row_id: row.try_get("row_id")?,
                snippet: row.try_get("snippet")?,
                is_highlighted: true,
            });
        }
    }
    Ok(out)
}

async fn query_sidecar_like(
    pool: &SqlitePool,
    pattern: &str,
    fetch_cap: i64,
) -> Result<Vec<SidecarMatchRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT conversation_id, row_id, text AS raw_text
         FROM conversation_fts
         WHERE text LIKE ?1 ESCAPE '\\'
         LIMIT ?2",
    )
    .bind(pattern)
    .bind(fetch_cap)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let conv_str: String = row.try_get("conversation_id")?;
        if let Ok(conversation_id) = Uuid::parse_str(&conv_str) {
            out.push(SidecarMatchRow {
                conversation_id,
                row_id: row.try_get("row_id")?,
                snippet: row.try_get("raw_text")?,
                is_highlighted: false,
            });
        }
    }
    Ok(out)
}

fn spawn_debounced_writer(
    sidecar: Arc<SearchSidecar>,
    mut rx: mpsc::Receiver<SearchWriteOp>,
    debounce: Duration,
) {
    tokio::spawn(async move {
        let mut batch: Vec<SearchWriteOp> = Vec::new();
        let mut flush_waiters: Vec<oneshot::Sender<()>> = Vec::new();
        let mut deadline: Option<tokio::time::Instant> = None;

        loop {
            let next = if let Some(due) = deadline {
                tokio::select! {
                    biased;
                    msg = rx.recv() => Some(msg),
                    _ = tokio::time::sleep_until(due) => None,
                }
            } else {
                Some(rx.recv().await)
            };

            match next {
                None => {
                    deadline = None;
                    let drained = std::mem::take(&mut batch);
                    let count = drained.len();
                    sidecar.apply_batch(drained).await;
                    if count > 0 {
                        sidecar.pending_ops.fetch_sub(count, Ordering::AcqRel);
                    }
                    for waiter in flush_waiters.drain(..) {
                        let _ = waiter.send(());
                    }
                }
                Some(Some(SearchWriteOp::Shutdown)) | Some(None) => {
                    if !batch.is_empty() {
                        let drained = std::mem::take(&mut batch);
                        let count = drained.len();
                        sidecar.apply_batch(drained).await;
                        sidecar.pending_ops.fetch_sub(count, Ordering::AcqRel);
                    }
                    for waiter in flush_waiters.drain(..) {
                        let _ = waiter.send(());
                    }
                    break;
                }
                Some(Some(SearchWriteOp::Flush(waiter))) => {
                    flush_waiters.push(waiter);
                    deadline = None;
                    let drained = std::mem::take(&mut batch);
                    let count = drained.len();
                    sidecar.apply_batch(drained).await;
                    if count > 0 {
                        sidecar.pending_ops.fetch_sub(count, Ordering::AcqRel);
                    }
                    for w in flush_waiters.drain(..) {
                        let _ = w.send(());
                    }
                }
                Some(Some(op)) => {
                    batch.push(op);
                    if batch.len() >= MAX_BATCH_OPS {
                        deadline = None;
                        let drained = std::mem::take(&mut batch);
                        let count = drained.len();
                        sidecar.apply_batch(drained).await;
                        sidecar.pending_ops.fetch_sub(count, Ordering::AcqRel);
                        for w in flush_waiters.drain(..) {
                            let _ = w.send(());
                        }
                    } else if deadline.is_none() {
                        deadline = Some(tokio::time::Instant::now() + debounce);
                    }
                }
            }
        }
    });
}

async fn commit_sidecar_ops(
    pool: &SqlitePool,
    ops: &[SearchWriteOp],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for op in ops {
        match op {
            SearchWriteOp::UpsertRow {
                conversation_id,
                row_id,
                role,
                text,
            } => {
                let conv_str = conversation_id.to_string();
                delete_sidecar_row(&mut tx, &conv_str, row_id).await?;
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    insert_sidecar_row(&mut tx, &conv_str, row_id, role, trimmed).await?;
                }
            }
            SearchWriteOp::DeleteRow {
                conversation_id,
                row_id,
            } => {
                let conv_str = conversation_id.to_string();
                delete_sidecar_row(&mut tx, &conv_str, row_id).await?;
            }
            SearchWriteOp::DeleteConversation { conversation_id } => {
                let conv_str = conversation_id.to_string();
                delete_sidecar_conversation(&mut tx, &conv_str).await?;
            }
            SearchWriteOp::ReplaceConversation {
                conversation_id,
                rows,
            } => {
                let conv_str = conversation_id.to_string();
                delete_sidecar_conversation(&mut tx, &conv_str).await?;
                if rows.is_empty() {
                    insert_sidecar_row(&mut tx, &conv_str, INDEXED_SENTINEL_ROW_ID, "system", "")
                        .await?;
                } else {
                    for (row_id, role, text) in rows {
                        let trimmed = text.trim();
                        if !trimmed.is_empty() {
                            insert_sidecar_row(&mut tx, &conv_str, row_id, role, trimmed).await?;
                        }
                    }
                }
            }
            SearchWriteOp::Flush(_) | SearchWriteOp::Shutdown => {}
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn insert_sidecar_row(
    conn: &mut SqliteConnection,
    conv_id_str: &str,
    row_id: &str,
    role: &str,
    text: &str,
) -> Result<(), sqlx::Error> {
    let res = sqlx::query(
        "INSERT INTO conversation_fts(conversation_id, row_id, role, text) VALUES (?1, ?2, ?3, ?4)",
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
         VALUES (?1, ?2, ?3)",
    )
    .bind(conv_id_str)
    .bind(row_id)
    .bind(fts_rowid)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn delete_sidecar_row(
    conn: &mut SqliteConnection,
    conv_id_str: &str,
    row_id: &str,
) -> Result<(), sqlx::Error> {
    let indexed_rowid: Option<i64> = sqlx::query_scalar(
        "SELECT fts_rowid FROM conversation_fts_rowids
         WHERE conversation_id = ?1 AND row_id = ?2",
    )
    .bind(conv_id_str)
    .bind(row_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(fts_rowid) = indexed_rowid {
        sqlx::query("DELETE FROM conversation_fts WHERE rowid = ?1")
            .bind(fts_rowid)
            .execute(&mut *conn)
            .await?;
        sqlx::query(
            "DELETE FROM conversation_fts_rowids WHERE conversation_id = ?1 AND row_id = ?2",
        )
        .bind(conv_id_str)
        .bind(row_id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn delete_sidecar_conversation(
    conn: &mut SqliteConnection,
    conv_id_str: &str,
) -> Result<(), sqlx::Error> {
    let rowids: Vec<i64> = sqlx::query_scalar(
        "SELECT fts_rowid FROM conversation_fts_rowids WHERE conversation_id = ?1",
    )
    .bind(conv_id_str)
    .fetch_all(&mut *conn)
    .await?;
    for fts_rowid in rowids {
        sqlx::query("DELETE FROM conversation_fts WHERE rowid = ?1")
            .bind(fts_rowid)
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query("DELETE FROM conversation_fts_rowids WHERE conversation_id = ?1")
        .bind(conv_id_str)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn open_or_heal_sidecar_pool(sidecar_path: &Path) -> (Option<SqlitePool>, bool) {
    let existed = sidecar_path.exists();
    match try_open_and_validate_sidecar(sidecar_path).await {
        Ok(pool) => (Some(pool), !existed),
        Err(error) => {
            tracing::warn!(
                %error,
                path = %sidecar_path.display(),
                "conversation-search.sqlite failed startup check; quarantining and recreating"
            );
            quarantine_or_remove_sidecar_files(sidecar_path);
            let fresh = open_fresh_sidecar_pool(sidecar_path).await;
            (fresh, true)
        }
    }
}

async fn open_fresh_sidecar_pool(sidecar_path: &Path) -> Option<SqlitePool> {
    match try_open_and_validate_sidecar(sidecar_path).await {
        Ok(pool) => Some(pool),
        Err(error) => {
            tracing::error!(
                %error,
                path = %sidecar_path.display(),
                "failed to initialize fresh conversation-search.sqlite"
            );
            None
        }
    }
}

async fn try_open_and_validate_sidecar(sidecar_path: &Path) -> Result<SqlitePool, sqlx::Error> {
    if let Some(parent) = sidecar_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let options = SqliteConnectOptions::new()
        .filename(sidecar_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(5))
        .pragma("temp_store", "MEMORY")
        .pragma("cache_size", "-8000");

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options)
        .await?;

    let init = async {
        // Validate header & schema pages before touching FTS5.
        let _: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master")
            .fetch_one(&pool)
            .await?;

        sqlx::query(
            "CREATE VIRTUAL TABLE IF NOT EXISTS conversation_fts USING fts5(
                conversation_id UNINDEXED,
                row_id UNINDEXED,
                role UNINDEXED,
                text,
                tokenize = 'trigram'
            )",
        )
        .execute(&pool)
        .await?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS conversation_fts_rowids (
                conversation_id TEXT NOT NULL,
                row_id TEXT NOT NULL,
                fts_rowid INTEGER NOT NULL,
                PRIMARY KEY (conversation_id, row_id)
            )",
        )
        .execute(&pool)
        .await?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS search_index_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            )",
        )
        .execute(&pool)
        .await?;

        // Probe the FTS5 virtual table directly so broken shadow tables fail immediately.
        let _: i64 =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation_fts LIMIT 1)")
                .fetch_one(&pool)
                .await?;
        Ok::<(), sqlx::Error>(())
    }
    .await;

    if let Err(err) = init {
        pool.close().await;
        return Err(err);
    }
    Ok(pool)
}

fn quarantine_or_remove_sidecar_files(sidecar_path: &Path) {
    let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
    let quarantine_base = sidecar_path.with_extension(format!("sqlite.corrupt.{ts}"));
    if sidecar_path.exists()
        && std::fs::rename(sidecar_path, &quarantine_base).is_err()
    {
        let _ = std::fs::remove_file(sidecar_path);
    }
    for suffix in ["-wal", "-shm"] {
        let mut os = sidecar_path.as_os_str().to_os_string();
        os.push(suffix);
        let path = PathBuf::from(os);
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
    }
}

static SIDECAR_REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<SearchSidecar>>>> = OnceLock::new();

fn sidecar_registry() -> &'static Mutex<HashMap<PathBuf, Arc<SearchSidecar>>> {
    SIDECAR_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Resolve the file path of the `main` SQLite database attached to `conn`.
/// Returns `None` for `:memory:` or shared-memory test databases.
pub(crate) async fn resolve_main_db_file(conn: &mut SqliteConnection) -> Option<PathBuf> {
    let file: Option<String> =
        sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE name = 'main' LIMIT 1")
            .fetch_optional(&mut *conn)
            .await
            .ok()
            .flatten();
    file.map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.starts_with("file:dimo_mem_"))
        .map(PathBuf::from)
        .filter(|p| p.parent().is_some())
}

/// Resolve or open the cached [`SearchSidecar`] for a file-backed `main_db_path`.
pub async fn sidecar_for_main_db(main_db_path: &Path) -> Option<Arc<SearchSidecar>> {
    let data_dir = main_db_path.parent()?.to_path_buf();
    let key = std::fs::canonicalize(&data_dir).unwrap_or_else(|_| data_dir.clone());
    if let Ok(guard) = sidecar_registry().lock()
        && let Some(existing) = guard.get(&key)
    {
        return Some(Arc::clone(existing));
    }
    let opened = SearchSidecar::open_at(
        data_dir,
        main_db_path.to_path_buf(),
        DEFAULT_SEARCH_DEBOUNCE,
    )
    .await;
    if let Ok(mut guard) = sidecar_registry().lock() {
        let entry = guard.entry(key).or_insert_with(|| Arc::clone(&opened));
        return Some(Arc::clone(entry));
    }
    Some(opened)
}

/// Remove a directory's sidecar entry from the process registry (useful in tests / shutdown).
pub async fn close_sidecar_for_dir(data_dir: &Path) {
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let removed = sidecar_registry()
        .lock()
        .ok()
        .and_then(|mut guard| guard.remove(&key));
    if let Some(sidecar) = removed {
        sidecar.shutdown().await;
    }
}

/// Return the set of conversation IDs already indexed in `conversation-search.sqlite`.
pub(crate) async fn sidecar_indexed_conversation_ids(sidecar: &Arc<SearchSidecar>) -> HashSet<String> {
    let Ok(pool) = sidecar.ensure_pool().await else {
        return HashSet::new();
    };
    sqlx::query_scalar::<_, String>("SELECT DISTINCT conversation_id FROM conversation_fts_rowids")
        .fetch_all(&pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|id| id.replace('-', "").to_ascii_lowercase())
        .collect()
}
