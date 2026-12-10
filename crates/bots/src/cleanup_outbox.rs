//! Durable two-phase filesystem deletion outbox (`fs_cleanup_outbox`) for Bot,
//! Group, and Worktree directories.
//!
//! Records a durable `deleting` entry before mutating DB/filesystem state so
//! Windows `ERROR_SHARING_VIOLATION` or transiently locked files never leave
//! broken half-deleted DB records or untracked orphan directories. Pending
//! entries are retried safely on startup inside canonical allowed roots.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use sqlx::{FromRow, SqlitePool};
use uuid::Uuid;

use crate::error::BotResult;

const MAX_CLEANUP_RETRY_ATTEMPTS: i64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupResourceKind {
    Bot,
    Group,
    Worktree,
}

impl CleanupResourceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bot => "bot",
            Self::Group => "group",
            Self::Worktree => "worktree",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct CleanupOutboxEntry {
    pub id: String,
    pub resource_kind: String,
    pub resource_id: String,
    pub target_path: String,
    pub state: String,
    pub attempts: i64,
    pub last_error: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CleanupRetryReport {
    pub attempted: usize,
    pub completed: usize,
    pub deferred: usize,
    pub abandoned: usize,
}

async fn table_exists(pool: &SqlitePool) -> BotResult<bool> {
    let exists: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'fs_cleanup_outbox')",
    )
    .fetch_one(pool)
    .await?;
    Ok(exists != 0)
}

async fn ensure_outbox_table(write_pool: &SqlitePool) -> BotResult<()> {
    if table_exists(write_pool).await? {
        return Ok(());
    }
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS fs_cleanup_outbox (
            id            TEXT PRIMARY KEY NOT NULL,
            resource_kind TEXT NOT NULL CHECK (resource_kind IN ('bot', 'group', 'worktree')),
            resource_id   TEXT NOT NULL,
            target_path   TEXT NOT NULL,
            state         TEXT NOT NULL DEFAULT 'deleting'
                          CHECK (state IN ('deleting', 'pending_retry', 'completed', 'abandoned')),
            attempts      INTEGER NOT NULL DEFAULT 0,
            last_error    TEXT,
            created_at    TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
            updated_at    TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
        )",
    )
    .execute(write_pool)
    .await?;
    Ok(())
}

/// Phase 1: durably record a `deleting` intent before deleting DB rows or directories.
pub async fn begin_deleting(
    write_pool: &SqlitePool,
    kind: CleanupResourceKind,
    resource_id: &str,
    target_path: &Path,
) -> BotResult<String> {
    ensure_outbox_table(write_pool).await?;
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO fs_cleanup_outbox (id, resource_kind, resource_id, target_path, state)
         VALUES (?, ?, ?, ?, 'deleting')",
    )
    .bind(&id)
    .bind(kind.as_str())
    .bind(resource_id)
    .bind(target_path.to_string_lossy().as_ref())
    .execute(write_pool)
    .await?;
    Ok(id)
}

/// Roll back a `deleting` outbox entry if the database deletion itself did not proceed.
pub async fn cancel_deleting(write_pool: &SqlitePool, entry_id: &str) -> BotResult<()> {
    if !table_exists(write_pool).await? {
        return Ok(());
    }
    sqlx::query("DELETE FROM fs_cleanup_outbox WHERE id = ?")
        .bind(entry_id)
        .execute(write_pool)
        .await?;
    Ok(())
}

/// Phase 2: attempt to remove `target_path`. If the directory is transiently locked
/// (e.g. Windows `ERROR_SHARING_VIOLATION`), transition the outbox row to `pending_retry`
/// instead of failing the already-committed database delete.
pub async fn finalize_or_defer_directory_removal(
    write_pool: &SqlitePool,
    entry_id: &str,
    target_path: &Path,
) -> BotResult<bool> {
    match remove_dir_if_exists(target_path) {
        Ok(()) => {
            sqlx::query(
                "UPDATE fs_cleanup_outbox
                 SET state = 'completed',
                     last_error = NULL,
                     updated_at = datetime('now', 'subsec')
                 WHERE id = ?",
            )
            .bind(entry_id)
            .execute(write_pool)
            .await?;
            Ok(true)
        }
        Err(err) => {
            let msg = err.to_string();
            tracing::warn!(
                entry_id,
                path = %target_path.display(),
                error = %msg,
                "directory removal deferred to fs_cleanup_outbox (locked or sharing violation)"
            );
            sqlx::query(
                "UPDATE fs_cleanup_outbox
                 SET state = 'pending_retry',
                     attempts = attempts + 1,
                     last_error = ?,
                     updated_at = datetime('now', 'subsec')
                 WHERE id = ?",
            )
            .bind(&msg)
            .bind(entry_id)
            .execute(write_pool)
            .await?;
            Ok(false)
        }
    }
}

/// List currently pending (`deleting` or `pending_retry`) cleanup outbox entries on `read_pool`.
pub async fn list_pending_cleanups(
    read_pool: &SqlitePool,
    kind: Option<CleanupResourceKind>,
) -> BotResult<Vec<CleanupOutboxEntry>> {
    if !table_exists(read_pool).await? {
        return Ok(Vec::new());
    }
    let rows =
        match kind {
            Some(k) => sqlx::query_as::<_, CleanupOutboxEntry>(
                "SELECT id, resource_kind, resource_id, target_path, state, attempts, last_error
                 FROM fs_cleanup_outbox
                 WHERE resource_kind = ? AND state IN ('deleting', 'pending_retry')
                 ORDER BY created_at ASC",
            )
            .bind(k.as_str())
            .fetch_all(read_pool)
            .await?,
            None => sqlx::query_as::<_, CleanupOutboxEntry>(
                "SELECT id, resource_kind, resource_id, target_path, state, attempts, last_error
                 FROM fs_cleanup_outbox
                 WHERE state IN ('deleting', 'pending_retry')
                 ORDER BY created_at ASC",
            )
            .fetch_all(read_pool)
            .await?,
        };
    Ok(rows)
}

/// Startup reconciliation for deferred filesystem deletions.
///
/// Fast-gated on `read_pool`: when zero pending rows exist, returns immediately
/// without touching `write_pool`. Every target path is re-validated against
/// `allowed_roots` before deletion.
pub async fn retry_pending_cleanups(
    read_pool: &SqlitePool,
    write_pool: &SqlitePool,
    kind: CleanupResourceKind,
    allowed_roots: &[PathBuf],
) -> BotResult<CleanupRetryReport> {
    let mut report = CleanupRetryReport::default();
    if !table_exists(read_pool).await? {
        return Ok(report);
    }
    let has_pending: i64 = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM fs_cleanup_outbox
             WHERE resource_kind = ? AND state IN ('deleting', 'pending_retry')
             LIMIT 1
         )",
    )
    .bind(kind.as_str())
    .fetch_one(read_pool)
    .await?;
    if has_pending == 0 {
        return Ok(report);
    }

    let canonical_roots: Vec<PathBuf> = allowed_roots
        .iter()
        .filter_map(|root| fs::canonicalize(root).ok())
        .collect();

    let entries = list_pending_cleanups(read_pool, Some(kind)).await?;
    for entry in entries {
        report.attempted += 1;
        let path = PathBuf::from(&entry.target_path);
        if !path.exists() {
            sqlx::query(
                "UPDATE fs_cleanup_outbox
                 SET state = 'completed', last_error = NULL, updated_at = datetime('now', 'subsec')
                 WHERE id = ?",
            )
            .bind(&entry.id)
            .execute(write_pool)
            .await?;
            report.completed += 1;
            continue;
        }

        let allowed = fs::canonicalize(&path).ok().is_some_and(|canonical| {
            canonical_roots
                .iter()
                .any(|root| canonical.starts_with(root) && canonical != *root)
        });
        if !allowed {
            sqlx::query(
                "UPDATE fs_cleanup_outbox
                 SET state = 'abandoned',
                     last_error = 'target path is outside allowed managed roots',
                     updated_at = datetime('now', 'subsec')
                 WHERE id = ?",
            )
            .bind(&entry.id)
            .execute(write_pool)
            .await?;
            report.abandoned += 1;
            continue;
        }

        match remove_dir_if_exists(&path) {
            Ok(()) => {
                sqlx::query(
                    "UPDATE fs_cleanup_outbox
                     SET state = 'completed', last_error = NULL, updated_at = datetime('now', 'subsec')
                     WHERE id = ?",
                )
                .bind(&entry.id)
                .execute(write_pool)
                .await?;
                report.completed += 1;
            }
            Err(err) => {
                let next_attempts = entry.attempts + 1;
                let next_state = if next_attempts >= MAX_CLEANUP_RETRY_ATTEMPTS {
                    report.abandoned += 1;
                    "abandoned"
                } else {
                    report.deferred += 1;
                    "pending_retry"
                };
                sqlx::query(
                    "UPDATE fs_cleanup_outbox
                     SET state = ?, attempts = ?, last_error = ?, updated_at = datetime('now', 'subsec')
                     WHERE id = ?",
                )
                .bind(next_state)
                .bind(next_attempts)
                .bind(err.to_string())
                .bind(&entry.id)
                .execute(write_pool)
                .await?;
            }
        }
    }

    Ok(report)
}

fn remove_dir_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;

    async fn test_pool() -> SqlitePool {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(true);
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn outbox_records_deleting_and_retries_pending_directory_safely() {
        let pool = test_pool().await;
        let root = tempfile::tempdir().expect("root");
        let bot_dir = root.path().join("bot-locked");
        fs::create_dir_all(&bot_dir).expect("create bot dir");
        fs::write(bot_dir.join("SOUL.md"), "hello").expect("write file");

        let entry_id = begin_deleting(&pool, CleanupResourceKind::Bot, "bot-1", &bot_dir)
            .await
            .expect("begin_deleting");
        let pending = list_pending_cleanups(&pool, Some(CleanupResourceKind::Bot))
            .await
            .expect("list pending");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, entry_id);
        assert_eq!(pending[0].state, "deleting");

        // Retry cleans up the directory and marks completed.
        let report = retry_pending_cleanups(
            &pool,
            &pool,
            CleanupResourceKind::Bot,
            &[root.path().to_path_buf()],
        )
        .await
        .expect("retry");
        assert_eq!(report.attempted, 1);
        assert_eq!(report.completed, 1);
        assert!(!bot_dir.exists());

        // Subsequent startup scan is a fast no-op.
        let noop = retry_pending_cleanups(
            &pool,
            &pool,
            CleanupResourceKind::Bot,
            &[root.path().to_path_buf()],
        )
        .await
        .expect("noop retry");
        assert_eq!(noop.attempted, 0);
    }

    #[tokio::test]
    async fn outbox_refuses_and_abandons_path_outside_allowed_roots() {
        let pool = test_pool().await;
        let managed = tempfile::tempdir().expect("managed root");
        let outside = tempfile::tempdir().expect("outside dir");
        fs::write(outside.path().join("important.txt"), "keep").expect("write file");

        let _entry_id = begin_deleting(&pool, CleanupResourceKind::Group, "grp-1", outside.path())
            .await
            .expect("begin_deleting");

        let report = retry_pending_cleanups(
            &pool,
            &pool,
            CleanupResourceKind::Group,
            &[managed.path().to_path_buf()],
        )
        .await
        .expect("retry");
        assert_eq!(report.abandoned, 1);
        assert!(
            outside.path().exists(),
            "outside directory must NEVER be deleted"
        );
    }
}
