//! SQLite database health diagnostics and non-blocking WAL checkpoint optimization.
//!
//! # Safety Redlines
//! - [`optimize_wal`] executes **only** `PRAGMA wal_checkpoint(TRUNCATE)`.
//! - **NEVER** execute `VACUUM` here: `VACUUM` rebuilds the entire database file under an
//!   exclusive lock, stalls active `ReadPool` / `WritePool` connections, and requires up to
//!   2x peak disk space on multi-gigabyte event stores.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicI64, Ordering},
};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};
use thiserror::Error;
use ts_rs::TS;

use crate::{DBService, WritePool};

/// File written inside the Dimo data directory when SQLite hits a fatal
/// startup condition (`SQLITE_CORRUPT` / `SQLITE_NOTADB` or `SQLITE_FULL`).
pub const DB_RECOVERY_MARKER_FILE: &str = "db-recovery-status.json";

/// Structured database fault error for disk-full and corruption handling.
#[derive(Debug, Error)]
pub enum DbError {
    #[error("SQLite disk full (SQLITE_FULL): {0}")]
    DiskFull(String),
    #[error("SQLite database corrupt at {db_path}; quarantined to {backup_path}: {message}")]
    CorruptDatabase {
        db_path: PathBuf,
        backup_path: PathBuf,
        message: String,
    },
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Classification recorded in [`DB_RECOVERY_MARKER_FILE`] for the desktop shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DbRecoveryKind {
    CorruptDatabase,
    DiskFull,
}

/// Structured recovery guidance written to `data_dir/db-recovery-status.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbRecoveryMarker {
    pub kind: DbRecoveryKind,
    pub occurred_at: String,
    pub db_path: String,
    pub backup_path: Option<String>,
    pub wal_backup_path: Option<String>,
    pub shm_backup_path: Option<String>,
    pub message: String,
}

/// Lock-free atomic circuit-breaker opened when SQLite reports `SQLITE_FULL`.
///
/// Prevents cascading write failures or WAL corruption once the target volume
/// runs out of space; readers on [`crate::ReadPool`] remain unaffected.
#[derive(Debug, Default)]
pub struct WriteCircuitBreaker {
    open: AtomicBool,
    tripped_at_epoch_secs: AtomicI64,
}

impl WriteCircuitBreaker {
    pub const fn new() -> Self {
        Self {
            open: AtomicBool::new(false),
            tripped_at_epoch_secs: AtomicI64::new(0),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    pub fn tripped_at_epoch_secs(&self) -> Option<i64> {
        if !self.is_open() {
            return None;
        }
        let ts = self.tripped_at_epoch_secs.load(Ordering::Acquire);
        (ts > 0).then_some(ts)
    }

    pub fn trip_disk_full(&self, reason: &str) {
        let was_open = self.open.swap(true, Ordering::AcqRel);
        self.tripped_at_epoch_secs
            .store(Utc::now().timestamp(), Ordering::Release);
        if !was_open {
            tracing::error!(
                reason,
                "SQLite SQLITE_FULL write circuit-breaker OPENED; blocking further writes until reset"
            );
        }
    }

    pub fn reset(&self) {
        self.open.store(false, Ordering::Release);
        self.tripped_at_epoch_secs.store(0, Ordering::Release);
    }

    pub fn check_write_allowed(&self) -> Result<(), DbError> {
        if self.is_open() {
            return Err(DbError::DiskFull(
                "database write circuit-breaker is open due to previous SQLITE_FULL".to_string(),
            ));
        }
        Ok(())
    }

    pub fn inspect_error(&self, err: &sqlx::Error) -> bool {
        if is_sqlite_full_error(err) {
            self.trip_disk_full(&err.to_string());
            true
        } else {
            false
        }
    }
}

/// Returns `true` if `err` represents SQLite `SQLITE_FULL` (code 13) or OS out-of-space.
pub fn is_sqlite_full_error(err: &sqlx::Error) -> bool {
    if let Some(db_err) = err.as_database_error() {
        if let Some(code) = db_err.code()
            && matches!(code.as_ref(), "13" | "525" | "781")
        {
            return true;
        }
        let msg = db_err.message().to_ascii_lowercase();
        if msg.contains("database or disk is full") || msg.contains("sqlite_full") {
            return true;
        }
    }
    if let sqlx::Error::Io(io_err) = err {
        if io_err.kind() == std::io::ErrorKind::StorageFull {
            return true;
        }
        if matches!(io_err.raw_os_error(), Some(28) | Some(112)) {
            return true;
        }
    }
    let text = err.to_string().to_ascii_lowercase();
    text.contains("database or disk is full") || text.contains("sqlite_full")
}

/// Returns `true` if `err` represents whole-database SQLite corruption
/// (`SQLITE_CORRUPT` 11, `SQLITE_NOTADB` 26, or `SQLITE_CORRUPT_SEQUENCE`/`SQLITE_CORRUPT_INDEX`
/// 523/779).
///
/// Generic `SQLITE_ERROR` (1) (such as `"malformed database schema"` from a missing/broken
/// virtual table or syntax/DDL error) and rebuildable `SQLITE_CORRUPT_VTAB` (267) return `false`
/// so whole-database quarantine is never triggered on recoverable schema or FTS5 errors.
pub fn is_sqlite_corrupt_error(err: &sqlx::Error) -> bool {
    if let Some(db_err) = err.as_database_error() {
        if let Some(code) = db_err.code() {
            return matches!(code.as_ref(), "11" | "26" | "523" | "779");
        }
        let msg = db_err.message().to_ascii_lowercase();
        return msg.contains("database disk image is malformed")
            || msg.contains("file is not a database")
            || msg.contains("sqlite_corrupt")
            || msg.contains("sqlite_notadb");
    }
    let text = err.to_string().to_ascii_lowercase();
    text.contains("database disk image is malformed")
        || text.contains("file is not a database")
        || text.contains("sqlite_corrupt")
        || text.contains("sqlite_notadb")
}

fn move_file_safely(src: &Path, dst: &Path) -> std::io::Result<()> {
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(src, dst)?;
            std::fs::remove_file(src)?;
            Ok(())
        }
    }
}

fn write_recovery_marker(data_dir: &Path, marker: &DbRecoveryMarker) -> std::io::Result<()> {
    let marker_path = data_dir.join(DB_RECOVERY_MARKER_FILE);
    let tmp_path = data_dir.join(format!(
        "{DB_RECOVERY_MARKER_FILE}.tmp.{}",
        uuid::Uuid::new_v4().simple()
    ));
    let payload = serde_json::to_vec_pretty(marker)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    std::fs::write(&tmp_path, payload)?;
    if let Err(rename_err) = std::fs::rename(&tmp_path, &marker_path) {
        let _ = std::fs::copy(&tmp_path, &marker_path)?;
        let _ = std::fs::remove_file(&tmp_path);
        let _ = rename_err;
    }
    Ok(())
}

/// Safely quarantine a corrupt `db.sqlite` (and sibling `-wal`/`-shm` files if present)
/// to `db.sqlite.corrupt.<timestamp>` without ever deleting user data, and write
/// [`DB_RECOVERY_MARKER_FILE`] for the desktop shell.
pub fn quarantine_corrupt_database(
    data_dir: &Path,
    reason: &str,
) -> std::io::Result<DbRecoveryMarker> {
    let db_path = data_dir.join("db.sqlite");
    let ts = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let mut backup_path = data_dir.join(format!("db.sqlite.corrupt.{ts}"));
    let mut suffix = 1_u32;
    while backup_path.exists() {
        backup_path = data_dir.join(format!("db.sqlite.corrupt.{ts}.{suffix}"));
        suffix += 1;
    }

    let moved_main = if db_path.exists() {
        move_file_safely(&db_path, &backup_path)?;
        Some(backup_path.to_string_lossy().into_owned())
    } else {
        None
    };

    let wal_src = data_dir.join("db.sqlite-wal");
    let wal_backup_path = if wal_src.exists() {
        let mut os = backup_path.as_os_str().to_os_string();
        os.push("-wal");
        let dst = PathBuf::from(os);
        move_file_safely(&wal_src, &dst)?;
        Some(dst.to_string_lossy().into_owned())
    } else {
        None
    };

    let shm_src = data_dir.join("db.sqlite-shm");
    let shm_backup_path = if shm_src.exists() {
        let mut os = backup_path.as_os_str().to_os_string();
        os.push("-shm");
        let dst = PathBuf::from(os);
        move_file_safely(&shm_src, &dst)?;
        Some(dst.to_string_lossy().into_owned())
    } else {
        None
    };

    let marker = DbRecoveryMarker {
        kind: DbRecoveryKind::CorruptDatabase,
        occurred_at: Utc::now().to_rfc3339(),
        db_path: db_path.to_string_lossy().into_owned(),
        backup_path: moved_main,
        wal_backup_path,
        shm_backup_path,
        message: reason.to_string(),
    };
    write_recovery_marker(data_dir, &marker)?;
    Ok(marker)
}

/// Write a `diskFull` recovery marker so the desktop shell can show clear guidance.
pub fn write_disk_full_marker(data_dir: &Path, reason: &str) -> std::io::Result<DbRecoveryMarker> {
    let db_path = data_dir.join("db.sqlite");
    let marker = DbRecoveryMarker {
        kind: DbRecoveryKind::DiskFull,
        occurred_at: Utc::now().to_rfc3339(),
        db_path: db_path.to_string_lossy().into_owned(),
        backup_path: None,
        wal_backup_path: None,
        shm_backup_path: None,
        message: reason.to_string(),
    };
    write_recovery_marker(data_dir, &marker)?;
    Ok(marker)
}

/// Point-in-time SQLite storage, WAL, fragmentation, and conversation row telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct DbHealthReport {
    #[serde(alias = "page_count")]
    pub page_count: i64,
    #[serde(alias = "freelist_count")]
    pub freelist_count: i64,
    #[serde(alias = "fragmentation_ratio")]
    pub fragmentation_ratio: f64,
    #[serde(default, alias = "table_sizes")]
    pub table_sizes: HashMap<String, i64>,
    #[serde(alias = "wal_size_bytes")]
    pub wal_size_bytes: i64,
    #[serde(alias = "total_db_size_bytes")]
    pub total_db_size_bytes: i64,
    #[serde(alias = "conversation_count")]
    pub conversation_count: i64,
    #[serde(alias = "event_count")]
    pub event_count: i64,
    #[serde(alias = "timeline_row_count")]
    pub timeline_row_count: i64,
    #[serde(alias = "folded_event_count")]
    pub folded_event_count: i64,
}

/// Result of running `PRAGMA wal_checkpoint(TRUNCATE)` on the SQLite write pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct DbOptimizeReport {
    #[serde(alias = "wal_size_before")]
    pub wal_size_before: i64,
    #[serde(alias = "wal_size_after")]
    pub wal_size_after: i64,
    #[serde(alias = "bytes_reclaimed")]
    pub bytes_reclaimed: i64,
}

/// Inspect database health through [`DBService`]'s read-only pool.
pub async fn check_db_service_health(
    db: &DBService,
    db_dir: Option<&Path>,
) -> Result<DbHealthReport, sqlx::Error> {
    check_health(db.reader().as_pool(), db_dir).await
}

/// Collect SQLite page metrics, table byte sizes, WAL size, and conversation entity counts.
///
/// Safe to execute on [`crate::ReadPool`] (`query_only = ON`).
pub async fn check_health(
    pool: &SqlitePool,
    db_dir: Option<&Path>,
) -> Result<DbHealthReport, sqlx::Error> {
    let page_count: i64 = sqlx::query_scalar("PRAGMA page_count")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    let freelist_count: i64 = sqlx::query_scalar("PRAGMA freelist_count")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    let page_size: i64 = sqlx::query_scalar("PRAGMA page_size")
        .fetch_one(pool)
        .await
        .unwrap_or(4096);

    let fragmentation_ratio = if page_count > 0 {
        (freelist_count.max(0) as f64) / (page_count as f64)
    } else {
        0.0
    };

    let db_file_path = resolve_db_file_path(pool, db_dir).await;
    let wal_size_bytes = db_file_path
        .as_deref()
        .map(wal_file_size_bytes)
        .unwrap_or(0);
    let main_file_bytes = db_file_path
        .as_deref()
        .and_then(|path| std::fs::metadata(path).ok().map(|m| m.len() as i64))
        .unwrap_or_else(|| page_count.saturating_mul(page_size));
    let total_db_size_bytes = main_file_bytes.saturating_add(wal_size_bytes);

    let table_sizes = collect_table_sizes(pool, page_size).await;

    let conversation_count = count_if_table_exists(
        pool,
        "sessions",
        "SELECT COUNT(*) FROM sessions WHERE deleted_at IS NULL",
    )
    .await?;
    let event_count = count_if_table_exists(
        pool,
        "conversation_events",
        "SELECT COUNT(*) FROM conversation_events",
    )
    .await?;
    let timeline_row_count = count_if_table_exists(
        pool,
        "conversation_timeline_rows",
        "SELECT COUNT(*) FROM conversation_timeline_rows WHERE deleted_sequence IS NULL",
    )
    .await?;
    let folded_event_count = count_if_table_exists(
        pool,
        "conversation_events",
        "SELECT COUNT(*) FROM conversation_events \
         WHERE source = 'folded' \
            OR event_kind LIKE 'folded_%' \
            OR (raw_json IS NOT NULL AND json_valid(raw_json) = 1 \
                AND json_extract(raw_json, '$.folded') = 1)",
    )
    .await?;

    Ok(DbHealthReport {
        page_count,
        freelist_count,
        fragmentation_ratio,
        table_sizes,
        wal_size_bytes,
        total_db_size_bytes,
        conversation_count,
        event_count,
        timeline_row_count,
        folded_event_count,
    })
}

/// Checkpoint and truncate the SQLite Write-Ahead Log via `PRAGMA wal_checkpoint(TRUNCATE)`.
///
/// Never runs `VACUUM`. Safe to invoke online while [`crate::ReadPool`] readers are active.
pub async fn optimize_wal(
    write_pool: &WritePool,
    db_dir: Option<&Path>,
) -> Result<DbOptimizeReport, sqlx::Error> {
    optimize_wal_on_pool(write_pool.as_pool(), db_dir).await
}

/// Pool-level helper for [`optimize_wal`].
pub async fn optimize_wal_on_pool(
    pool: &SqlitePool,
    db_dir: Option<&Path>,
) -> Result<DbOptimizeReport, sqlx::Error> {
    let db_file_path = resolve_db_file_path(pool, db_dir).await;
    let wal_size_before = db_file_path
        .as_deref()
        .map(wal_file_size_bytes)
        .unwrap_or(0);

    // Execute `PRAGMA optimize` before `PRAGMA wal_checkpoint(TRUNCATE)` — NEVER `VACUUM`.
    // `PRAGMA optimize` may update `sqlite_stat1` and append WAL frames, so checkpointing
    // afterward ensures those frames are flushed and the WAL is actually truncated.
    let _ = sqlx::query("PRAGMA optimize").execute(pool).await;
    let _checkpoint_row: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(pool)
        .await?;

    let wal_size_after = db_file_path
        .as_deref()
        .map(wal_file_size_bytes)
        .unwrap_or(0);
    let bytes_reclaimed = wal_size_before.saturating_sub(wal_size_after).max(0);

    Ok(DbOptimizeReport {
        wal_size_before,
        wal_size_after,
        bytes_reclaimed,
    })
}

pub(crate) async fn resolve_db_file_path(
    pool: &SqlitePool,
    db_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = db_dir {
        let candidate = if dir.is_file() {
            dir.to_path_buf()
        } else {
            dir.join("db.sqlite")
        };
        if candidate.exists() {
            return Some(candidate);
        }
    }

    let file_col: Option<String> =
        sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE name = 'main' LIMIT 1")
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();

    file_col
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.starts_with("file:dimo_mem_"))
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

pub(crate) fn wal_file_size_bytes(db_file: &Path) -> i64 {
    let mut os = db_file.as_os_str().to_os_string();
    os.push("-wal");
    let wal_path = PathBuf::from(os);
    std::fs::metadata(wal_path)
        .map(|m| m.len() as i64)
        .unwrap_or(0)
}

/// Trigger non-blocking `PRAGMA shrink_memory` across idle connections of [`DBService`].
pub async fn shrink_db_service_memory(db: &DBService) -> usize {
    crate::wal_owner::shrink_pools_memory(db.writer(), db.reader()).await
}

async fn table_exists(pool: &SqlitePool, table_name: &str) -> Result<bool, sqlx::Error> {
    let exists: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?)",
    )
    .bind(table_name)
    .fetch_one(pool)
    .await?;
    Ok(exists != 0)
}

async fn count_if_table_exists(
    pool: &SqlitePool,
    table_name: &str,
    query: &str,
) -> Result<i64, sqlx::Error> {
    if !table_exists(pool, table_name).await? {
        return Ok(0);
    }
    sqlx::query_scalar(query).fetch_one(pool).await
}

async fn collect_table_sizes(pool: &SqlitePool, page_size: i64) -> HashMap<String, i64> {
    // Prefer SQLite's built-in `dbstat` virtual table when compiled into libsqlite3.
    if let Ok(rows) = sqlx::query(
        "SELECT name, CAST(SUM(pgsize) AS INTEGER) AS total_bytes \
         FROM dbstat \
         WHERE name NOT LIKE 'sqlite_%' \
         GROUP BY name",
    )
    .fetch_all(pool)
    .await
        && !rows.is_empty()
    {
        let mut sizes = HashMap::with_capacity(rows.len());
        for row in rows {
            if let (Ok(name), Ok(bytes)) = (
                row.try_get::<String, _>("name"),
                row.try_get::<i64, _>("total_bytes"),
            ) {
                sizes.insert(name, bytes.max(0));
            }
        }
        if !sizes.is_empty() {
            return sizes;
        }
    }

    // Fallback when `SQLITE_ENABLE_DBSTAT_VTAB` is disabled: estimate payload bytes on key tables.
    let mut fallback = HashMap::new();
    let tracked_tables: &[(&str, &str)] = &[
        (
            "conversation_events",
            "SELECT COALESCE(SUM(LENGTH(normalized_json) + COALESCE(LENGTH(raw_json), 0) + 128), 0) FROM conversation_events",
        ),
        (
            "conversation_timeline_rows",
            "SELECT COALESCE(SUM(byte_len + 96), 0) FROM conversation_timeline_rows",
        ),
        (
            "conversation_projection_snapshots",
            "SELECT COALESCE(SUM(LENGTH(fold_json) + COALESCE(LENGTH(session_stats_json), 0) + 96), 0) FROM conversation_projection_snapshots",
        ),
        ("sessions", "SELECT COUNT(*) * 512 FROM sessions"),
        (
            "conversation_turns",
            "SELECT COUNT(*) * 384 FROM conversation_turns",
        ),
    ];

    for (table, sql) in tracked_tables {
        if table_exists(pool, table).await.unwrap_or(false)
            && let Ok(bytes) = sqlx::query_scalar::<_, i64>(sql).fetch_one(pool).await
        {
            fallback.insert((*table).to_string(), bytes.max(page_size.min(bytes)));
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_check_and_wal_optimize_work_on_disk_backed_db_service() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path())
            .await
            .expect("open disk DBService");

        let project_id = uuid::Uuid::new_v4();
        let task_id = uuid::Uuid::new_v4();
        let conv_id = uuid::Uuid::new_v4();
        let ws_id = uuid::Uuid::new_v4();
        sqlx::query(
            "INSERT INTO projects (id, name, root_path, hidden) VALUES (?, 'Health Project', ?, 0)",
        )
        .bind(project_id)
        .bind(dir.path().to_string_lossy().to_string())
        .execute(db.writer().as_pool())
        .await
        .expect("insert project");
        sqlx::query("INSERT INTO tasks (id, project_id, title, status) VALUES (?, ?, 'Health Task', 'todo')")
            .bind(task_id)
            .bind(project_id)
            .execute(db.writer().as_pool())
            .await
            .expect("insert task");
        sqlx::query("INSERT INTO workspaces (id, project_id, task_id, branch, use_worktree) VALUES (?, ?, ?, 'main', 0)")
            .bind(ws_id)
            .bind(project_id)
            .bind(task_id)
            .execute(db.writer().as_pool())
            .await
            .expect("insert workspace");
        sqlx::query(
            "INSERT INTO sessions (id, workspace_id, name, status, created_at, updated_at) \
             VALUES (?, ?, 'Health Test', 'todo', datetime('now'), datetime('now'))",
        )
        .bind(conv_id)
        .bind(ws_id)
        .execute(db.writer().as_pool())
        .await
        .expect("insert session");

        // Insert one regular event and one folded event.
        for (seq, source, raw_json) in [
            (1_i64, "acp", None),
            (2_i64, "acp", Some(r#"{"folded":true,"event_count":8}"#)),
        ] {
            sqlx::query(
                "INSERT INTO conversation_events \
                 (id, conversation_id, sequence, source, event_kind, event_version, normalized_json, raw_json) \
                 VALUES (?, ?, ?, ?, 'assistant_text_delta', 1, ?, ?)",
            )
            .bind(uuid::Uuid::new_v4())
            .bind(conv_id)
            .bind(seq)
            .bind(source)
            .bind(r#"{"kind":"assistant_text_delta","text":"chunk"}"#)
            .bind(raw_json)
            .execute(db.writer().as_pool())
            .await
            .expect("insert event");
        }

        let report = check_db_service_health(&db, Some(dir.path()))
            .await
            .expect("check_health");
        assert!(report.page_count > 0);
        assert!(report.total_db_size_bytes > 0);
        assert_eq!(report.conversation_count, 1);
        assert_eq!(report.event_count, 2);
        assert_eq!(report.folded_event_count, 1);
        assert!((0.0..=1.0).contains(&report.fragmentation_ratio));

        let json = serde_json::to_value(&report).expect("serialize health report");
        assert_eq!(json["conversationCount"], 1);
        assert_eq!(json["foldedEventCount"], 1);

        let opt = optimize_wal(db.writer(), Some(dir.path()))
            .await
            .expect("optimize_wal");
        assert_eq!(opt.wal_size_after, 0);
        assert!(opt.bytes_reclaimed >= 0);
    }

    #[tokio::test]
    async fn all_user_data_foreign_keys_have_explicit_on_delete_actions() {
        let db = DBService::new_in_memory_for_tests()
            .await
            .expect("open in-memory db with foreign_keys=ON");

        let fk_enabled: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(db.write_pool())
            .await
            .expect("check PRAGMA foreign_keys");
        assert_eq!(
            fk_enabled, 1,
            "DBService::new_in_memory_for_tests must enable foreign_keys=ON"
        );

        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND sql IS NOT NULL ORDER BY name",
        )
        .fetch_all(db.read_pool())
        .await
        .expect("list tables");

        let mut missing = Vec::new();
        for table in &tables {
            let query = format!(
                "SELECT \"table\", \"from\", on_delete FROM pragma_foreign_key_list('{table}')"
            );
            let fks: Vec<(String, String, String)> = sqlx::query_as(&query)
                .fetch_all(db.read_pool())
                .await
                .unwrap_or_default();
            for (parent, col, on_delete) in fks {
                if on_delete == "NO ACTION" {
                    missing.push(format!("{table}.{col} -> {parent} (NO ACTION)"));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "found foreign keys missing ON DELETE actions: {missing:?}"
        );
    }

    #[tokio::test]
    async fn cascade_delete_session_workspace_project_bot_under_foreign_keys_on() {
        let db = DBService::new_in_memory_for_tests()
            .await
            .expect("open in-memory db with foreign_keys=ON");
        let w = db.write_pool();

        let project_id = uuid::Uuid::new_v4();
        let child_project_id = uuid::Uuid::new_v4();
        let task_id = uuid::Uuid::new_v4();
        let ws_id = uuid::Uuid::new_v4();
        let child_ws_id = uuid::Uuid::new_v4();
        let session_id = uuid::Uuid::new_v4();
        let child_session_id = uuid::Uuid::new_v4();
        let binding_id = uuid::Uuid::new_v4();
        let turn_id = uuid::Uuid::new_v4();
        let seg_id = uuid::Uuid::new_v4();
        let handoff_id = uuid::Uuid::new_v4();

        sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, 'Root', '/tmp/fk-root', 0)")
            .bind(project_id)
            .execute(w)
            .await
            .expect("insert root project");
        sqlx::query("INSERT INTO projects (id, name, root_path, parent_project_id, hidden) VALUES (?, 'Child', '/tmp/fk-child', ?, 0)")
            .bind(child_project_id)
            .bind(project_id)
            .execute(w)
            .await
            .expect("insert child project");
        sqlx::query(
            "INSERT INTO tasks (id, project_id, title, status) VALUES (?, ?, 'Task', 'todo')",
        )
        .bind(task_id)
        .bind(project_id)
        .execute(w)
        .await
        .expect("insert task");
        sqlx::query("INSERT INTO workspaces (id, project_id, task_id, branch, use_worktree) VALUES (?, ?, ?, 'main', 0)")
            .bind(ws_id)
            .bind(project_id)
            .bind(task_id)
            .execute(w)
            .await
            .expect("insert workspace");
        sqlx::query("INSERT INTO workspaces (id, project_id, task_id, parent_workspace_id, branch, use_worktree) VALUES (?, ?, ?, ?, 'feat', 1)")
            .bind(child_ws_id)
            .bind(project_id)
            .bind(task_id)
            .bind(ws_id)
            .execute(w)
            .await
            .expect("insert child workspace");
        sqlx::query("UPDATE tasks SET parent_workspace_id = ? WHERE id = ?")
            .bind(ws_id)
            .bind(task_id)
            .execute(w)
            .await
            .expect("link task parent_workspace_id");

        sqlx::query("INSERT INTO sessions (id, workspace_id, task_id, name, status) VALUES (?, ?, ?, 'Primary', 'todo')")
            .bind(session_id)
            .bind(ws_id)
            .bind(task_id)
            .execute(w)
            .await
            .expect("insert session");
        sqlx::query("INSERT INTO sessions (id, workspace_id, task_id, parent_session_id, name, status) VALUES (?, ?, ?, ?, 'Sub', 'todo')")
            .bind(child_session_id)
            .bind(ws_id)
            .bind(task_id)
            .bind(session_id)
            .execute(w)
            .await
            .expect("insert child session");

        // Circular reference: conversation_agent_bindings -> sessions AND sessions.active_agent_binding_id -> conversation_agent_bindings
        sqlx::query(
            "INSERT INTO conversation_agent_bindings (id, conversation_id, agent_id, agent_type, working_dir, status) VALUES (?, ?, 'claude_code', 'claude_code', '/tmp/fk-root', 'ready')",
        )
        .bind(binding_id)
        .bind(session_id)
        .execute(w)
        .await
        .expect("insert binding");
        sqlx::query("UPDATE sessions SET active_agent_binding_id = ? WHERE id = ?")
            .bind(binding_id)
            .bind(session_id)
            .execute(w)
            .await
            .expect("link circular active_agent_binding_id");

        sqlx::query(
            "INSERT INTO conversation_turns (id, conversation_id, ordinal, status, agent_binding_id) VALUES (?, ?, 1, 'completed', ?)",
        )
        .bind(turn_id)
        .bind(session_id)
        .bind(binding_id)
        .execute(w)
        .await
        .expect("insert turn");
        sqlx::query(
            "INSERT INTO conversation_transcript_segments (id, conversation_id, ordinal, binding_id, state) VALUES (?, ?, 1, ?, 'active')",
        )
        .bind(seg_id)
        .bind(session_id)
        .bind(binding_id)
        .execute(w)
        .await
        .expect("insert transcript segment");
        sqlx::query(
            "INSERT INTO conversation_handoffs (id, conversation_id, turn_id, source_binding_id, target_binding_id, history_revision, policy, status, selection_json, payload_digest)
             VALUES (?, ?, ?, ?, ?, 1, 'portable', 'delivered', '{}', 'sha256:test')",
        )
        .bind(handoff_id)
        .bind(session_id)
        .bind(turn_id)
        .bind(binding_id)
        .bind(binding_id)
        .execute(w)
        .await
        .expect("insert handoff");

        // Deleting Session with circular active_agent_binding_id & child session MUST succeed with 0 FK 787 errors.
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(session_id)
            .execute(w)
            .await
            .expect("cascade delete session under foreign_keys=ON");

        let child_parent: Option<uuid::Uuid> =
            sqlx::query_scalar("SELECT parent_session_id FROM sessions WHERE id = ?")
                .bind(child_session_id)
                .fetch_one(db.read_pool())
                .await
                .expect("read child session");
        assert_eq!(
            child_parent, None,
            "child session parent_session_id must be SET NULL"
        );

        // Deleting Workspace with child workspace & task.parent_workspace_id MUST succeed.
        sqlx::query("DELETE FROM workspaces WHERE id = ?")
            .bind(ws_id)
            .execute(w)
            .await
            .expect("cascade delete workspace under foreign_keys=ON");

        // Deleting root Project with child project MUST succeed.
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(project_id)
            .execute(w)
            .await
            .expect("cascade delete project under foreign_keys=ON");

        // Deleting Bot with memberships, items, worker runs, and tidy runs MUST succeed.
        sqlx::query("INSERT INTO bots (id, slug, name, home_path) VALUES ('bot-fk-1', 'bot-fk-1', 'FK Bot', '/tmp/bot-fk-1')")
            .execute(w)
            .await
            .expect("insert bot");
        sqlx::query("INSERT INTO group_spaces_v2 (id, slug, name, home_path) VALUES ('grp-fk-1', 'grp-fk-1', 'FK Group', '/tmp/grp-fk-1')")
            .execute(w)
            .await
            .expect("insert group");
        sqlx::query("INSERT INTO group_memberships_v2 (id, group_id, bot_id, role) VALUES ('mem-fk-1', 'grp-fk-1', 'bot-fk-1', 'lead')")
            .execute(w)
            .await
            .expect("insert membership");
        sqlx::query("INSERT INTO bot_items (id, bot_id, group_id, title) VALUES ('item-fk-1', 'bot-fk-1', 'grp-fk-1', 'Work')")
            .execute(w)
            .await
            .expect("insert bot item");
        sqlx::query("INSERT INTO bot_worker_runs (id, item_id, bot_id, agent_id) VALUES ('run-fk-1', 'item-fk-1', 'bot-fk-1', 'claude_code')")
            .execute(w)
            .await
            .expect("insert bot worker run");
        sqlx::query("INSERT INTO memory_tidy_runs (id, bot_id, pre_hash) VALUES ('tidy-fk-1', 'bot-fk-1', 'abc')")
            .execute(w)
            .await
            .expect("insert memory tidy run");

        sqlx::query("DELETE FROM bots WHERE id = 'bot-fk-1'")
            .execute(w)
            .await
            .expect("cascade delete bot under foreign_keys=ON");

        let violations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
            .fetch_one(db.read_pool())
            .await
            .expect("pragma_foreign_key_check");
        assert_eq!(violations, 0);
    }

    #[tokio::test]
    async fn migration_heals_legacy_orphaned_fks_without_losing_user_rows() {
        use std::str::FromStr;

        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory db");

        let migrator = sqlx::migrate!("./migrations");
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS _sqlx_migrations (
                version BIGINT PRIMARY KEY,
                description TEXT NOT NULL,
                installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                success BOOLEAN NOT NULL,
                checksum BLOB NOT NULL,
                execution_time BIGINT NOT NULL
            )",
        )
        .execute(&pool)
        .await
        .expect("create _sqlx_migrations");

        for m in migrator.iter() {
            if m.migration_type.is_down_migration() || m.version < 20261211010000 {
                continue;
            }
            sqlx::query(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES (?, ?, 1, ?, 1)",
            )
            .bind(m.version)
            .bind(m.description.as_ref())
            .bind(m.checksum.as_ref())
            .execute(&pool)
            .await
            .expect("pre-mark target migration");
        }
        migrator.run(&pool).await.expect("run pre-migrations");
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version >= 20261211010000")
            .execute(&pool)
            .await
            .expect("unmark target migration");

        // Disable foreign_keys to seed legacy pre-FK-ON orphan references.
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&pool)
            .await
            .expect("disable foreign_keys for legacy orphan seed");

        // Insert user data WITH orphaned legacy FK references (simulating pre-FK-ON production DB).
        let project_id = uuid::Uuid::new_v4();
        let task_id = uuid::Uuid::new_v4();
        let ws_id = uuid::Uuid::new_v4();
        let session_id = uuid::Uuid::new_v4();
        let orphan_id = uuid::Uuid::new_v4();

        sqlx::query("INSERT INTO projects (id, name, root_path, parent_project_id, hidden) VALUES (?, 'KeepMe', '/tmp/keep', ?, 0)")
            .bind(project_id)
            .bind(orphan_id)
            .execute(&pool)
            .await
            .expect("insert project with orphan parent");
        sqlx::query("INSERT INTO tasks (id, project_id, title, parent_workspace_id) VALUES (?, ?, 'KeepTask', ?)")
            .bind(task_id)
            .bind(project_id)
            .bind(orphan_id)
            .execute(&pool)
            .await
            .expect("insert task with orphan parent_workspace");
        sqlx::query("INSERT INTO workspaces (id, project_id, task_id, parent_workspace_id, branch, use_worktree) VALUES (?, ?, ?, ?, 'main', 0)")
            .bind(ws_id)
            .bind(project_id)
            .bind(task_id)
            .bind(orphan_id)
            .execute(&pool)
            .await
            .expect("insert workspace with orphan parent_workspace");
        sqlx::query("INSERT INTO sessions (id, workspace_id, task_id, parent_session_id, active_agent_binding_id, name, status) VALUES (?, ?, ?, ?, ?, 'KeepSession', 'todo')")
            .bind(session_id)
            .bind(ws_id)
            .bind(orphan_id)
            .bind(orphan_id)
            .bind(orphan_id)
            .execute(&pool)
            .await
            .expect("insert session with orphan refs");

        // Also seed a workspace whose project_id is orphaned AND whose task points to a missing project.
        let orphan_task_id = uuid::Uuid::new_v4();
        let orphan_ws_id = uuid::Uuid::new_v4();
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'OrphanProjectTask')")
            .bind(orphan_task_id)
            .bind(orphan_id)
            .execute(&pool)
            .await
            .expect("insert task with orphan project");
        sqlx::query("INSERT INTO workspaces (id, project_id, task_id, branch, use_worktree) VALUES (?, ?, ?, 'main', 0)")
            .bind(orphan_ws_id)
            .bind(orphan_id)
            .bind(orphan_task_id)
            .execute(&pool)
            .await
            .expect("insert workspace with orphan project via orphan task");

        crate::run_migrations(&pool)
            .await
            .expect("upgrade migration must heal orphans and preserve all user rows");

        let surviving_sessions: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE id = ?")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .expect("count sessions");
        assert_eq!(
            surviving_sessions, 1,
            "existing session row must be preserved"
        );

        let (healed_task_id, parent_s, active_b): (
            Option<uuid::Uuid>,
            Option<uuid::Uuid>,
            Option<uuid::Uuid>,
        ) = sqlx::query_as(
            "SELECT task_id, parent_session_id, active_agent_binding_id FROM sessions WHERE id = ?",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .expect("read healed session");
        assert_eq!(healed_task_id, None);
        assert_eq!(parent_s, None);
        assert_eq!(active_b, None);

        let healed_ws_project: Option<uuid::Uuid> =
            sqlx::query_scalar("SELECT project_id FROM workspaces WHERE id = ?")
                .bind(orphan_ws_id)
                .fetch_one(&pool)
                .await
                .expect("read healed workspace project_id");
        assert_eq!(
            healed_ws_project, None,
            "workspace project_id must be NULL when task.project_id is also orphaned"
        );

        // Remove the synthetic orphan-project task + workspace before checking whole-DB FK integrity.
        sqlx::query("DELETE FROM workspaces WHERE id = ?")
            .bind(orphan_ws_id)
            .execute(&pool)
            .await
            .expect("cleanup orphan ws");
        sqlx::query("DELETE FROM tasks WHERE id = ?")
            .bind(orphan_task_id)
            .execute(&pool)
            .await
            .expect("cleanup orphan task");

        let violations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
            .fetch_one(&pool)
            .await
            .expect("foreign_key_check");
        assert_eq!(violations, 0);
    }

    #[tokio::test]
    async fn read_pool_16_concurrent_readers_plus_writer_p95_under_10ms() {
        use std::{
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
            time::Instant,
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path())
            .await
            .expect("open disk DBService");

        // Seed initial rows.
        for i in 0..32 {
            sqlx::query(
                "INSERT INTO conversation_fts (conversation_id, row_id, role, text) VALUES (?, ?, 'assistant', 'seed row')",
            )
            .bind(format!("bench-conv-{i}"))
            .bind(format!("seed-{i}"))
            .execute(db.write_pool())
            .await
            .expect("seed");
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_writer = Arc::clone(&stop);
        let write_pool = db.write_pool().clone();
        let writer_handle = tokio::spawn(async move {
            let mut seq = 0_u64;
            while !stop_writer.load(Ordering::Relaxed) {
                let mut tx = crate::begin_immediate_tx(&write_pool)
                    .await
                    .expect("writer begin_immediate");
                let _ = sqlx::query(
                    "INSERT INTO conversation_fts (conversation_id, row_id, role, text) VALUES (?, ?, 'user', 'continuous write payload')",
                )
                .bind(format!("writer-conv-{}", seq % 16))
                .bind(format!("w-{seq}"))
                .execute(&mut *tx)
                .await
                .expect("writer insert");
                tx.commit().await.expect("writer commit");
                seq += 1;
                tokio::task::yield_now().await;
            }
            seq
        });

        // Warm up all 4 ReadPool connections before timing concurrent acquisitions.
        let mut warm = Vec::with_capacity(4);
        for _ in 0..4 {
            warm.push(db.reader().acquire().await.expect("warm read_pool"));
        }
        drop(warm);

        let mut reader_handles = Vec::with_capacity(16);
        for _ in 0..16 {
            let reader = db.reader().clone();
            reader_handles.push(tokio::spawn(async move {
                let mut samples_us = Vec::with_capacity(25);
                for _ in 0..25 {
                    let t0 = Instant::now();
                    let mut conn = reader.acquire().await.expect("read_pool acquire");
                    let elapsed_us = t0.elapsed().as_micros() as u64;
                    let ok: i64 =
                        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation_fts LIMIT 1)")
                            .fetch_one(&mut *conn)
                            .await
                            .expect("read query");
                    assert_eq!(ok, 1);
                    drop(conn);
                    samples_us.push(elapsed_us);
                }
                samples_us
            }));
        }

        let mut all_samples_us = Vec::with_capacity(16 * 25);
        for handle in reader_handles {
            all_samples_us.extend(handle.await.expect("reader task"));
        }
        stop.store(true, Ordering::Relaxed);
        let writes = writer_handle.await.expect("writer task");
        assert!(writes > 0, "writer must have completed concurrent commits");

        all_samples_us.sort_unstable();
        let p95_idx = ((all_samples_us.len() as f64) * 0.95).ceil() as usize - 1;
        let p95_us = all_samples_us[p95_idx.min(all_samples_us.len() - 1)];
        assert!(
            p95_us < 10_000,
            "ReadPool acquire P95 must be < 10 ms under 16 readers + 1 writer, got {:.2} ms",
            (p95_us as f64) / 1000.0
        );

        db.close_reader().await;
        db.write_pool().close().await;
    }

    #[tokio::test]
    async fn commit_visibility_fence_wakes_lock_free_via_after_release() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path())
            .await
            .expect("open disk DBService");
        let fence = db.commit_fence().clone();

        // Hold the sole WritePool(1) connection; wait_until_visible & wait_for_commit must NOT block on acquiring WritePool.
        let conn = db.writer().acquire().await.expect("acquire writer");
        let target_gen = fence.current_generation() + 1;

        let fence_a = fence.clone();
        let waiter_a = tokio::spawn(async move {
            fence_a.wait_until_visible(target_gen).await;
        });
        let fence_b = fence.clone();
        let waiter_b = tokio::spawn(async move {
            fence_b.wait_for_commit().await;
        });

        // Give waiters a moment to park on the watch channel.
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        assert!(
            !waiter_a.is_finished(),
            "waiter_a should wait until release"
        );

        // Dropping the connection invokes WritePool's `after_release` hook, waking both waiters lock-free.
        drop(conn);

        tokio::time::timeout(std::time::Duration::from_secs(2), waiter_a)
            .await
            .expect("waiter_a must wake promptly")
            .expect("waiter_a join");
        tokio::time::timeout(std::time::Duration::from_secs(2), waiter_b)
            .await
            .expect("waiter_b must wake promptly")
            .expect("waiter_b join");
        assert!(fence.current_generation() >= target_gen);

        db.close_reader().await;
        db.write_pool().close().await;
    }

    #[tokio::test]
    async fn sqlite_full_circuit_breaker_blocks_writes_and_keeps_reads_alive() {
        let db = DBService::new_in_memory_for_tests()
            .await
            .expect("open in-memory db");

        assert!(!db.writer().is_disk_full());
        let simulated_err = sqlx::Error::Protocol("database or disk is full (SQLITE_FULL)".into());
        assert!(is_sqlite_full_error(&simulated_err));
        assert!(db.write_circuit_breaker().inspect_error(&simulated_err));
        assert!(db.writer().is_disk_full());

        let write_err = db
            .writer()
            .execute_checked(|pool| async move {
                sqlx::query("SELECT 1").execute(&pool).await.map(|_| ())
            })
            .await
            .expect_err("circuit-breaker must reject writes while open");
        assert!(matches!(write_err, DbError::DiskFull(_)));

        let begin_err = db
            .writer()
            .begin_immediate()
            .await
            .expect_err("begin_immediate must reject while disk-full breaker open");
        assert!(is_sqlite_full_error(&begin_err));

        // ReadPool must remain completely healthy while write circuit-breaker is open.
        let one: i64 = sqlx::query_scalar("SELECT 1")
            .fetch_one(db.read_pool())
            .await
            .expect("ReadPool must stay operational");
        assert_eq!(one, 1);

        db.writer().reset_disk_full();
        assert!(!db.writer().is_disk_full());
        let tx = db
            .writer()
            .begin_immediate()
            .await
            .expect("writes resume after reset");
        tx.rollback().await.expect("rollback");
    }

    #[tokio::test]
    async fn corrupt_database_is_safely_quarantined_with_wal_shm_and_recovery_marker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("db.sqlite");
        let wal_path = dir.path().join("db.sqlite-wal");
        let shm_path = dir.path().join("db.sqlite-shm");

        // Write non-SQLite garbage bytes to simulate severe corruption (SQLITE_NOTADB).
        std::fs::write(&db_path, b"THIS_IS_CORRUPT_USER_DATA_DO_NOT_DELETE")
            .expect("write corrupt db");
        std::fs::write(&wal_path, b"CORRUPT_WAL_BYTES").expect("write corrupt wal");
        std::fs::write(&shm_path, b"CORRUPT_SHM_BYTES").expect("write corrupt shm");

        let err = match DBService::new_at(dir.path()).await {
            Ok(_) => panic!("corrupt db must fail open and quarantine"),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains("DIMO_DB_CORRUPT_QUARANTINED"),
            "unexpected error: {err}"
        );
        assert!(!db_path.exists(), "corrupt db.sqlite must be moved aside");
        assert!(!wal_path.exists(), "corrupt -wal must be moved aside");
        assert!(!shm_path.exists(), "corrupt -shm must be moved aside");

        let marker_raw = std::fs::read_to_string(dir.path().join(DB_RECOVERY_MARKER_FILE))
            .expect("recovery marker file must exist");
        let marker: DbRecoveryMarker =
            serde_json::from_str(&marker_raw).expect("valid recovery marker JSON");
        assert_eq!(marker.kind, DbRecoveryKind::CorruptDatabase);
        let backup = PathBuf::from(marker.backup_path.expect("backup_path recorded"));
        assert!(
            backup.exists(),
            "quarantined backup must preserve original bytes"
        );
        assert_eq!(
            std::fs::read(&backup).expect("read backup"),
            b"THIS_IS_CORRUPT_USER_DATA_DO_NOT_DELETE"
        );

        // Also verify direct quarantine preserves sibling -wal and -shm files intact.
        let dir2 = tempfile::tempdir().expect("tempdir2");
        std::fs::write(dir2.path().join("db.sqlite"), b"MAIN_CORRUPT").expect("write main");
        std::fs::write(dir2.path().join("db.sqlite-wal"), b"WAL_CORRUPT").expect("write wal");
        std::fs::write(dir2.path().join("db.sqlite-shm"), b"SHM_CORRUPT").expect("write shm");
        let q = quarantine_corrupt_database(dir2.path(), "simulated SQLITE_CORRUPT")
            .expect("direct quarantine");
        assert_eq!(
            std::fs::read(q.backup_path.as_deref().expect("main backup")).expect("read main"),
            b"MAIN_CORRUPT"
        );
        assert_eq!(
            std::fs::read(q.wal_backup_path.as_deref().expect("wal backup")).expect("read wal"),
            b"WAL_CORRUPT"
        );
        assert_eq!(
            std::fs::read(q.shm_backup_path.as_deref().expect("shm backup")).expect("read shm"),
            b"SHM_CORRUPT"
        );

        // Next startup cleanly initializes a fresh database without touching the quarantine backup.
        let fresh = DBService::new_at(dir.path())
            .await
            .expect("fresh DBService after quarantine");
        let ok: i64 = sqlx::query_scalar("SELECT 1")
            .fetch_one(fresh.read_pool())
            .await
            .expect("fresh query");
        assert_eq!(ok, 1);
        assert!(backup.exists(), "quarantine backup must never be deleted");

        fresh.close_reader().await;
        fresh.write_pool().close().await;
    }

    #[derive(Debug)]
    struct MockDbErr {
        code: Option<&'static str>,
        message: &'static str,
    }

    impl std::fmt::Display for MockDbErr {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.message)
        }
    }

    impl std::error::Error for MockDbErr {}

    impl sqlx::error::DatabaseError for MockDbErr {
        fn message(&self) -> &str {
            self.message
        }
        fn code(&self) -> Option<std::borrow::Cow<'_, str>> {
            self.code.map(std::borrow::Cow::Borrowed)
        }
        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }
        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }
        fn kind(&self) -> sqlx::error::ErrorKind {
            sqlx::error::ErrorKind::Other
        }
    }

    #[test]
    fn is_sqlite_corrupt_error_requires_real_corrupt_codes_and_rejects_schema_or_vtab_errors() {
        let schema_err = sqlx::Error::Database(Box::new(MockDbErr {
            code: Some("1"),
            message: "malformed database schema (conversation_fts)",
        }));
        assert!(
            !is_sqlite_corrupt_error(&schema_err),
            "SQLITE_ERROR (1) malformed database schema must NOT trigger whole-DB quarantine"
        );

        let vtab_err = sqlx::Error::Database(Box::new(MockDbErr {
            code: Some("267"),
            message: "database disk image is malformed (SQLITE_CORRUPT_VTAB)",
        }));
        assert!(
            !is_sqlite_corrupt_error(&vtab_err),
            "rebuildable SQLITE_CORRUPT_VTAB (267) must NOT trigger whole-DB quarantine"
        );

        let corrupt = sqlx::Error::Database(Box::new(MockDbErr {
            code: Some("11"),
            message: "database disk image is malformed",
        }));
        assert!(is_sqlite_corrupt_error(&corrupt));

        let notadb = sqlx::Error::Database(Box::new(MockDbErr {
            code: Some("26"),
            message: "file is not a database",
        }));
        assert!(is_sqlite_corrupt_error(&notadb));

        let corrupt_seq = sqlx::Error::Database(Box::new(MockDbErr {
            code: Some("523"),
            message: "SQLITE_CORRUPT_SEQUENCE",
        }));
        assert!(is_sqlite_corrupt_error(&corrupt_seq));

        let corrupt_idx = sqlx::Error::Database(Box::new(MockDbErr {
            code: Some("779"),
            message: "SQLITE_CORRUPT_INDEX",
        }));
        assert!(is_sqlite_corrupt_error(&corrupt_idx));
    }

    #[tokio::test]
    async fn runtime_sqlite_full_trips_circuit_breaker_and_blocks_begin_immediate_tx() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path())
            .await
            .expect("open disk DBService");
        assert!(!db.writer().is_disk_full());

        sqlx::query("CREATE TABLE IF NOT EXISTS _disk_full_test (payload BLOB NOT NULL)")
            .execute(db.write_pool())
            .await
            .expect("create scratch table");
        let current_pages: i64 = sqlx::query_scalar("PRAGMA page_count")
            .fetch_one(db.write_pool())
            .await
            .expect("page_count");
        // Cap max_page_count tightly above current_pages so a large insert hits real SQLITE_FULL (13).
        let cap_sql = format!("PRAGMA max_page_count = {}", current_pages + 2);
        sqlx::query(&cap_sql)
            .execute(db.write_pool())
            .await
            .expect("set max_page_count");

        let err = crate::run_immediate_tx(db.write_pool(), |tx| {
            Box::pin(async move {
                sqlx::query("INSERT INTO _disk_full_test(payload) VALUES (zeroblob(1048576))")
                    .execute(&mut **tx)
                    .await
                    .map(|_| ())
            })
        })
        .await
        .expect_err("oversized insert inside run_immediate_tx must fail with SQLITE_FULL");
        assert!(is_sqlite_full_error(&err), "got {err}");

        assert!(
            db.writer().is_disk_full(),
            "runtime SQLITE_FULL must trip WriteCircuitBreaker"
        );

        let blocked = crate::begin_immediate_tx(db.write_pool())
            .await
            .expect_err("begin_immediate_tx must reject writes while circuit-breaker is open");
        assert!(is_sqlite_full_error(&blocked));

        // WritePool::acquire must also reject while circuit-breaker is open.
        let writer_blocked = db
            .writer()
            .acquire()
            .await
            .expect_err("WritePool::acquire must reject while circuit-breaker is open");
        assert!(is_sqlite_full_error(&writer_blocked));

        // ReadPool must stay operational while write circuit-breaker is open.
        let ok: i64 = sqlx::query_scalar("SELECT 1")
            .fetch_one(db.read_pool())
            .await
            .expect("ReadPool must stay operational when disk full");
        assert_eq!(ok, 1);

        db.close_reader().await;
        db.write_pool().close().await;
    }
}
