//! Resumable, idempotent legacy checkpoint compactor and explicit SQLite database
//! compaction (`PRAGMA auto_vacuum = INCREMENTAL` + `VACUUM` with strict >2x disk guard).
//!
//! # Safety Invariants
//! - Full `VACUUM` NEVER runs automatically in the background; it is strictly opt-in
//!   via explicit user maintenance (`compact_database_now`).
//! - Before switching `auto_vacuum = INCREMENTAL` and running `VACUUM`, free disk space
//!   on the SQLite volume MUST strictly exceed `2 * db_size_bytes`.
//! - Legacy inline `before_snapshot_json` rows are ONLY replaced with compact Git-ref
//!   pointers AFTER the materialized Git tree is verified byte-for-byte and published.
//!   Missing workspaces, non-Git dirs, or incomplete snapshots are left 100% intact.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Instant,
};

use agents::checkpoint_ref::{CheckpointRef, LegacySnapshotPatchEntry};
use db::DBService;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};
use thiserror::Error;
use ts_rs::TS;
use uuid::Uuid;

const DEFAULT_BATCH_SIZE: i64 = 100;
const RAW_DIAGNOSTIC_TRIM_THRESHOLD_BYTES: i64 = 64 * 1024;
const BYTES_PER_GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Debug, Error)]
pub enum DatabaseMaintenanceError {
    #[error(
        "Insufficient free disk space to compact database: {available_gb:.2} GB available, need more than {required_gb:.2} GB (2x current {db_gb:.2} GB database size).",
        available_gb = (*available_bytes as f64) / BYTES_PER_GIB,
        required_gb = (*required_bytes as f64) / BYTES_PER_GIB,
        db_gb = (*db_size_bytes as f64) / BYTES_PER_GIB
    )]
    InsufficientDiskSpace {
        available_bytes: u64,
        required_bytes: u64,
        db_size_bytes: u64,
    },

    #[error("Unable to determine free disk space on database volume: {0}")]
    DiskSpaceUnavailable(String),

    #[error(transparent)]
    Database(#[from] sqlx::Error),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Summary produced by [`compact_legacy_checkpoints`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct CheckpointCompactionReport {
    pub rows_scanned: u64,
    pub rows_compacted: u64,
    pub bytes_reclaimed_estimate: u64,
    pub duplicate_events_pruned: u64,
    pub diagnostics_trimmed: u64,
    pub skipped_reasons: HashMap<String, u64>,
}

/// Options controlling [`compact_legacy_checkpoints`].
#[derive(Debug, Clone, Copy)]
pub struct CheckpointCompactorOptions {
    pub batch_size: i64,
    pub prune_duplicate_available_commands: bool,
    pub trim_oversized_raw_diagnostics: bool,
}

impl Default for CheckpointCompactorOptions {
    fn default() -> Self {
        Self {
            batch_size: DEFAULT_BATCH_SIZE,
            prune_duplicate_available_commands: true,
            trim_oversized_raw_diagnostics: true,
        }
    }
}

/// Live storage telemetry and compaction pre-flight safety metrics for Settings UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct DatabaseMaintenanceStats {
    pub db_size_bytes: u64,
    pub wal_size_bytes: u64,
    pub shm_size_bytes: u64,
    pub total_size_bytes: u64,
    pub page_count: i64,
    pub page_size: i64,
    pub freelist_count: i64,
    pub freelist_bytes: u64,
    pub auto_vacuum_mode: String,
    pub available_disk_bytes: Option<u64>,
    pub required_disk_bytes: u64,
    pub can_compact: bool,
    pub legacy_inline_checkpoint_rows: u64,
}

/// Before/after sizes and compaction metrics returned by explicit `database_compact_now`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct DatabaseCompactResult {
    pub before_db_size_bytes: u64,
    pub before_wal_size_bytes: u64,
    pub before_shm_size_bytes: u64,
    pub before_total_size_bytes: u64,
    pub after_db_size_bytes: u64,
    pub after_wal_size_bytes: u64,
    pub after_shm_size_bytes: u64,
    pub after_total_size_bytes: u64,
    pub bytes_reclaimed: u64,
    pub auto_vacuum_mode: String,
    pub compaction: CheckpointCompactionReport,
    pub duration_ms: u64,
}

#[derive(Debug)]
struct LegacyCheckpointRow {
    rowid: i64,
    id: Uuid,
    conversation_id: Uuid,
    turn_id: Option<Uuid>,
    ordinal: i64,
    before_snapshot_json: Option<String>,
    diff_summary_json: Option<String>,
}

/// Resumable, idempotent compactor that migrates oversized legacy inline
/// `conversation_checkpoints.before_snapshot_json` rows into private GC-immune Git
/// checkpoint refs (`refs/dimo/checkpoints/<session_hash>/...`), verifies the tree
/// byte-for-byte before replacing inline JSON, strips legacy `"before"` double-embedding
/// from `diff_summary_json`, and prunes duplicate `available_commands_updated` / oversized
/// raw diagnostic payloads.
pub async fn compact_legacy_checkpoints(
    read_pool: &SqlitePool,
    write_pool: &SqlitePool,
    options: CheckpointCompactorOptions,
) -> Result<CheckpointCompactionReport, sqlx::Error> {
    let mut report = CheckpointCompactionReport::default();

    if table_exists(read_pool, "conversation_checkpoints").await? {
        let batch_size = options.batch_size.max(1);
        let mut last_rowid: i64 = 0;
        let checkpoint_ref = CheckpointRef::new();

        loop {
            let rows = sqlx::query(
                r#"SELECT rowid, id, conversation_id, turn_id, ordinal, before_snapshot_json, diff_summary_json
                   FROM conversation_checkpoints
                   WHERE rowid > ?
                   ORDER BY rowid ASC
                   LIMIT ?"#,
            )
            .bind(last_rowid)
            .bind(batch_size)
            .fetch_all(read_pool)
            .await?;

            if rows.is_empty() {
                break;
            }

            let mut batch = Vec::with_capacity(rows.len());
            for row in rows {
                let rowid: i64 = row.try_get("rowid")?;
                last_rowid = rowid;
                batch.push(LegacyCheckpointRow {
                    rowid,
                    id: row.try_get("id")?,
                    conversation_id: row.try_get("conversation_id")?,
                    turn_id: row.try_get("turn_id")?,
                    ordinal: row.try_get("ordinal")?,
                    before_snapshot_json: row.try_get("before_snapshot_json")?,
                    diff_summary_json: row.try_get("diff_summary_json")?,
                });
            }

            for item in batch {
                let _ = item.rowid;
                report.rows_scanned = report.rows_scanned.saturating_add(1);
                compact_single_checkpoint_row(
                    read_pool,
                    write_pool,
                    &checkpoint_ref,
                    &item,
                    &mut report,
                )
                .await?;
            }
        }
    }

    if table_exists(read_pool, "conversation_events").await? {
        if options.prune_duplicate_available_commands {
            let (pruned, reclaimed) = prune_duplicate_available_commands(write_pool).await?;
            report.duplicate_events_pruned = pruned;
            report.bytes_reclaimed_estimate =
                report.bytes_reclaimed_estimate.saturating_add(reclaimed);
        }
        if options.trim_oversized_raw_diagnostics {
            let (trimmed, reclaimed) = trim_oversized_raw_diagnostics(write_pool).await?;
            report.diagnostics_trimmed = trimmed;
            report.bytes_reclaimed_estimate =
                report.bytes_reclaimed_estimate.saturating_add(reclaimed);
        }
    }

    Ok(report)
}

async fn compact_single_checkpoint_row(
    read_pool: &SqlitePool,
    write_pool: &SqlitePool,
    checkpoint_ref: &CheckpointRef,
    row: &LegacyCheckpointRow,
    report: &mut CheckpointCompactionReport,
) -> Result<(), sqlx::Error> {
    let mut row_modified = false;
    let mut bytes_saved = 0u64;

    // 1. Strip redundant `"before"` blob from legacy `diff_summary_json` (100% lossless).
    let mut new_diff_summary_json: Option<String> = None;
    if let Some(ref raw_diff) = row.diff_summary_json
        && let Ok(mut parsed) = serde_json::from_str::<serde_json::Value>(raw_diff)
        && let Some(obj) = parsed.as_object_mut()
        && obj.remove("before").is_some()
    {
        let compacted = parsed.to_string();
        if compacted.len() < raw_diff.len() {
            bytes_saved = bytes_saved.saturating_add((raw_diff.len() - compacted.len()) as u64);
            new_diff_summary_json = Some(compacted);
            row_modified = true;
        }
    }

    // 2. Inspect `before_snapshot_json` for legacy inline file arrays.
    let mut new_before_snapshot_json: Option<String> = None;
    let mut session_ref_updates: Vec<(Uuid, String, String)> = Vec::new();
    if let Some(ref raw_before) = row.before_snapshot_json {
        match serde_json::from_str::<serde_json::Value>(raw_before) {
            Ok(parsed) => {
                let Some(repos) = parsed.get("repos").and_then(serde_json::Value::as_array) else {
                    record_skip(report, "no_repos_array");
                    apply_row_update(
                        write_pool,
                        row.id,
                        new_before_snapshot_json.as_deref(),
                        new_diff_summary_json.as_deref(),
                        &[],
                        row.conversation_id,
                        row.ordinal,
                    )
                    .await?;
                    if row_modified {
                        report.rows_compacted = report.rows_compacted.saturating_add(1);
                        report.bytes_reclaimed_estimate =
                            report.bytes_reclaimed_estimate.saturating_add(bytes_saved);
                    }
                    return Ok(());
                };

                let has_inline_files = repos.iter().any(|r| {
                    r.get("files")
                        .and_then(serde_json::Value::as_array)
                        .is_some()
                });

                if !has_inline_files {
                    if !row_modified {
                        record_skip(report, "already_compact");
                    }
                } else {
                    match migrate_repos_to_git_refs(
                        read_pool,
                        checkpoint_ref,
                        row,
                        repos,
                        &mut session_ref_updates,
                    )
                    .await
                    {
                        Ok(compact_repos) => {
                            let compact_value = serde_json::json!({
                                "version": 3,
                                "ordinal": row.ordinal,
                                "repos": compact_repos,
                            })
                            .to_string();
                            if compact_value.len() < raw_before.len() {
                                bytes_saved = bytes_saved.saturating_add(
                                    (raw_before.len() - compact_value.len()) as u64,
                                );
                            }
                            new_before_snapshot_json = Some(compact_value);
                            row_modified = true;
                        }
                        Err(reason) => {
                            record_skip(report, reason);
                        }
                    }
                }
            }
            Err(_) => {
                record_skip(report, "invalid_json");
            }
        }
    } else if !row_modified {
        record_skip(report, "empty_snapshot");
    }

    if row_modified {
        apply_row_update(
            write_pool,
            row.id,
            new_before_snapshot_json.as_deref(),
            new_diff_summary_json.as_deref(),
            &session_ref_updates,
            row.conversation_id,
            row.ordinal,
        )
        .await?;
        report.rows_compacted = report.rows_compacted.saturating_add(1);
        report.bytes_reclaimed_estimate =
            report.bytes_reclaimed_estimate.saturating_add(bytes_saved);
    }

    Ok(())
}

async fn apply_row_update(
    write_pool: &SqlitePool,
    checkpoint_id: Uuid,
    new_before: Option<&str>,
    new_diff_summary: Option<&str>,
    session_ref_updates: &[(Uuid, String, String)],
    conversation_id: Uuid,
    ordinal: i64,
) -> Result<(), sqlx::Error> {
    if new_before.is_none() && new_diff_summary.is_none() {
        return Ok(());
    }
    match (new_before, new_diff_summary) {
        (Some(before), Some(diff)) => {
            sqlx::query(
                "UPDATE conversation_checkpoints \
                 SET before_snapshot_json = ?, diff_summary_json = ? \
                 WHERE id = ?",
            )
            .bind(before)
            .bind(diff)
            .bind(checkpoint_id)
            .execute(write_pool)
            .await?;
        }
        (Some(before), None) => {
            sqlx::query(
                "UPDATE conversation_checkpoints SET before_snapshot_json = ? WHERE id = ?",
            )
            .bind(before)
            .bind(checkpoint_id)
            .execute(write_pool)
            .await?;
        }
        (None, Some(diff)) => {
            sqlx::query("UPDATE conversation_checkpoints SET diff_summary_json = ? WHERE id = ?")
                .bind(diff)
                .bind(checkpoint_id)
                .execute(write_pool)
                .await?;
        }
        (None, None) => {}
    }

    if !session_ref_updates.is_empty() && table_exists(write_pool, "session_checkpoints").await? {
        for (repo_id, git_ref_name, commit_oid) in session_ref_updates {
            let _ = sqlx::query(
                "UPDATE session_checkpoints \
                 SET git_ref_name = COALESCE(NULLIF(git_ref_name, ''), ?), \
                     commit_oid = COALESCE(NULLIF(commit_oid, ''), ?) \
                 WHERE session_id = ? AND ordinal = ? AND repo_id = ?",
            )
            .bind(git_ref_name)
            .bind(commit_oid)
            .bind(conversation_id)
            .bind(ordinal)
            .bind(repo_id)
            .execute(write_pool)
            .await;
        }
    }
    Ok(())
}

async fn migrate_repos_to_git_refs(
    read_pool: &SqlitePool,
    checkpoint_ref: &CheckpointRef,
    row: &LegacyCheckpointRow,
    repos: &[serde_json::Value],
    session_ref_updates: &mut Vec<(Uuid, String, String)>,
) -> Result<Vec<serde_json::Value>, &'static str> {
    let repo_paths = resolve_conversation_repo_paths(read_pool, row.conversation_id)
        .await
        .map_err(|_| "workspace_lookup_failed")?;
    if repo_paths.is_empty() {
        return Err("workspace_missing");
    }

    let target_ref = match row.turn_id {
        Some(turn_id) => CheckpointRef::turn_ref_name(row.conversation_id, turn_id),
        None => CheckpointRef::turn_ordinal_ref_name(row.conversation_id, row.ordinal as i32),
    };

    let mut compact_repos = Vec::with_capacity(repos.len());
    for repo_val in repos {
        let repo_id_str = repo_val
            .get("repoId")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing_repo_id")?;
        let repo_id = Uuid::parse_str(repo_id_str).map_err(|_| "invalid_repo_id")?;
        let before_head = repo_val
            .get("beforeHeadCommit")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or("missing_before_head_commit")?;

        let repo_path = repo_paths
            .get(&Some(repo_id))
            .or_else(|| repo_paths.get(&None))
            .ok_or("workspace_missing")?;
        if !repo_path.is_dir() {
            return Err("workspace_missing");
        }
        if !repo_path.join(".git").exists() {
            return Err("not_a_git_repo");
        }

        let files_val = repo_val.get("files").ok_or("missing_files_array")?;
        let diffs: Vec<utils::diff::Diff> =
            serde_json::from_value(files_val.clone()).map_err(|_| "legacy_v1_summary_only")?;

        let entries = build_patch_entries_from_diffs(&diffs)?;

        // First check if `session_checkpoints` already has a commit OID whose tree matches
        // every inline entry byte-for-byte.
        let existing_oid: Option<String> = if table_exists(read_pool, "session_checkpoints")
            .await
            .unwrap_or(false)
        {
            sqlx::query_scalar(
                "SELECT commit_oid FROM session_checkpoints \
                 WHERE session_id = ? AND ordinal = ? AND repo_id = ? \
                 LIMIT 1",
            )
            .bind(row.conversation_id)
            .bind(row.ordinal)
            .bind(repo_id)
            .fetch_optional(read_pool)
            .await
            .ok()
            .flatten()
            .flatten()
            .filter(|s: &String| !s.trim().is_empty())
        } else {
            None
        };

        let (commit_oid, tree_oid) = if let Some(ref oid) = existing_oid
            && checkpoint_ref
                .verify_commit_matches_entries(repo_path, oid, &entries)
                .await
                .unwrap_or(false)
            && let Ok(tree_oid) = checkpoint_ref.alias_ref(repo_path, &target_ref, oid).await
        {
            (oid.clone(), tree_oid)
        } else {
            let msg = format!(
                "dimo compacted checkpoint {} turn-{}",
                row.conversation_id, row.ordinal
            );
            let materialized = checkpoint_ref
                .materialize_from_base_and_entries(
                    repo_path,
                    before_head,
                    &target_ref,
                    &msg,
                    &entries,
                )
                .await
                .map_err(|err| match err {
                    agents::checkpoint_ref::CheckpointRefError::NotAGitRepository(_) => {
                        "not_a_git_repo"
                    }
                    agents::checkpoint_ref::CheckpointRefError::CheckpointNotFound(_) => {
                        "base_commit_missing"
                    }
                    _ => "materialize_failed",
                })?;
            (materialized.commit_oid, materialized.tree_oid)
        };

        session_ref_updates.push((repo_id, target_ref.clone(), commit_oid.clone()));
        compact_repos.push(serde_json::json!({
            "repoId": repo_id,
            "beforeHeadCommit": before_head,
            "gitRef": target_ref,
            "commitOid": commit_oid,
            "treeOid": tree_oid,
            "captureStatus": "compacted",
        }));
    }

    Ok(compact_repos)
}

fn build_patch_entries_from_diffs(
    diffs: &[utils::diff::Diff],
) -> Result<Vec<LegacySnapshotPatchEntry>, &'static str> {
    let mut entries = Vec::with_capacity(diffs.len());
    for diff in diffs {
        if diff.content_omitted {
            return Err("omitted_inline_content");
        }
        let path = git::GitService::diff_path(diff);
        if path.trim().is_empty() {
            continue;
        }
        match diff.change {
            utils::diff::DiffChangeKind::Deleted => {
                entries.push(LegacySnapshotPatchEntry {
                    path,
                    old_path: diff.old_path.clone(),
                    deleted: true,
                    content: None,
                });
            }
            _ => {
                let Some(ref new_content) = diff.new_content else {
                    return Err("omitted_inline_content");
                };
                entries.push(LegacySnapshotPatchEntry {
                    path,
                    old_path: diff.old_path.clone(),
                    deleted: false,
                    content: Some(new_content.as_bytes().to_vec()),
                });
            }
        }
    }
    Ok(entries)
}

async fn resolve_conversation_repo_paths(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<HashMap<Option<Uuid>, PathBuf>, sqlx::Error> {
    let mut paths = HashMap::new();
    let Some(session) = db::models::session::Session::find_by_id(pool, conversation_id).await?
    else {
        return Ok(paths);
    };
    let Some(workspace) =
        db::models::workspace::Workspace::find_by_id(pool, session.workspace_id).await?
    else {
        return Ok(paths);
    };
    if let Some(ref container_ref) = workspace.container_ref {
        let p = PathBuf::from(container_ref);
        if p.is_dir() {
            paths.insert(None, p);
        }
    }
    let members =
        db::models::workspace_repo::WorkspaceRepo::find_repos_with_target_branch_for_workspace(
            pool,
            workspace.id,
        )
        .await?;
    for member in &members {
        if let Some(repo_path) = workspace.repo_path_for_workspace_repo(member) {
            paths.insert(Some(member.repo.id), repo_path);
        } else if let Some(ref container_ref) = workspace.container_ref {
            paths.insert(Some(member.repo.id), PathBuf::from(container_ref));
        }
    }
    Ok(paths)
}

async fn prune_duplicate_available_commands(pool: &SqlitePool) -> Result<(u64, u64), sqlx::Error> {
    let est_bytes: i64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(LENGTH(normalized_json) + COALESCE(LENGTH(raw_json), 0)), 0)
           FROM conversation_events e
           WHERE e.event_kind = 'available_commands_updated'
             AND e.sequence < (
                 SELECT MAX(e2.sequence)
                 FROM conversation_events e2
                 WHERE e2.conversation_id = e.conversation_id
                   AND e2.event_kind = 'available_commands_updated'
             )"#,
    )
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let res = sqlx::query(
        r#"DELETE FROM conversation_events
           WHERE event_kind = 'available_commands_updated'
             AND sequence < (
                 SELECT MAX(e2.sequence)
                 FROM conversation_events e2
                 WHERE e2.conversation_id = conversation_events.conversation_id
                   AND e2.event_kind = 'available_commands_updated'
             )"#,
    )
    .execute(pool)
    .await?;

    Ok((res.rows_affected(), est_bytes.max(0) as u64))
}

async fn trim_oversized_raw_diagnostics(pool: &SqlitePool) -> Result<(u64, u64), sqlx::Error> {
    let est_bytes: i64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(LENGTH(raw_json)), 0)
           FROM conversation_events
           WHERE event_kind = 'raw_diagnostic_recorded'
             AND raw_json IS NOT NULL
             AND LENGTH(raw_json) > ?"#,
    )
    .bind(RAW_DIAGNOSTIC_TRIM_THRESHOLD_BYTES)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let res = sqlx::query(
        r#"UPDATE conversation_events
           SET raw_json = NULL
           WHERE event_kind = 'raw_diagnostic_recorded'
             AND raw_json IS NOT NULL
             AND LENGTH(raw_json) > ?"#,
    )
    .bind(RAW_DIAGNOSTIC_TRIM_THRESHOLD_BYTES)
    .execute(pool)
    .await?;

    Ok((res.rows_affected(), est_bytes.max(0) as u64))
}

fn record_skip(report: &mut CheckpointCompactionReport, reason: &str) {
    let entry = report
        .skipped_reasons
        .entry(reason.to_string())
        .or_insert(0);
    *entry = entry.saturating_add(1);
}

/// Collects current SQLite file sizes (`db.sqlite` + `-wal` + `-shm`), `freelist_count`,
/// `auto_vacuum` mode, free disk space on the DB volume, and pending legacy inline checkpoint count.
pub async fn collect_database_maintenance_stats(
    db: &DBService,
    runtime_root: Option<&Path>,
    disk_space_override: Option<u64>,
) -> Result<DatabaseMaintenanceStats, DatabaseMaintenanceError> {
    let pool = db.reader().as_pool();
    let page_count: i64 = sqlx::query_scalar("PRAGMA page_count")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    let page_size: i64 = sqlx::query_scalar("PRAGMA page_size")
        .fetch_one(pool)
        .await
        .unwrap_or(4096);
    let freelist_count: i64 = sqlx::query_scalar("PRAGMA freelist_count")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    let auto_vacuum_code: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(pool)
        .await
        .unwrap_or(0);

    let db_path = resolve_db_file_path(pool, runtime_root).await;
    let sizes = measure_sqlite_files(db_path.as_deref(), page_count, page_size);

    let available_disk_bytes = match disk_space_override {
        Some(bytes) => Some(bytes),
        None => db_path
            .as_deref()
            .and_then(|p| p.parent())
            .or(runtime_root)
            .and_then(|dir| available_disk_space_bytes(dir).ok()),
    };

    let required_disk_bytes = sizes
        .db_size_bytes
        .saturating_add(sizes.wal_size_bytes)
        .saturating_mul(2);
    let can_compact = available_disk_bytes.is_some_and(|free| free > required_disk_bytes);

    let legacy_inline_checkpoint_rows: u64 =
        if table_exists(pool, "conversation_checkpoints").await? {
            let count: i64 = sqlx::query_scalar(
                r#"SELECT COUNT(*)
                   FROM conversation_checkpoints
                   WHERE before_snapshot_json LIKE '%"files":[%'
                      OR diff_summary_json LIKE '%"before":%'"#,
            )
            .fetch_one(pool)
            .await
            .unwrap_or(0);
            count.max(0) as u64
        } else {
            0
        };

    Ok(DatabaseMaintenanceStats {
        db_size_bytes: sizes.db_size_bytes,
        wal_size_bytes: sizes.wal_size_bytes,
        shm_size_bytes: sizes.shm_size_bytes,
        total_size_bytes: sizes.total_size_bytes(),
        page_count,
        page_size,
        freelist_count,
        freelist_bytes: (freelist_count.max(0) as u64).saturating_mul(page_size.max(0) as u64),
        auto_vacuum_mode: format_auto_vacuum_mode(auto_vacuum_code),
        available_disk_bytes,
        required_disk_bytes,
        can_compact,
        legacy_inline_checkpoint_rows,
    })
}

/// Explicitly compacts the SQLite database on user demand:
/// 1. Strictly enforces **free disk space > 2× (current DB file size + WAL file size)**.
/// 2. Runs resumable, lossless [`compact_legacy_checkpoints`].
/// 3. Executes `PRAGMA wal_checkpoint(TRUNCATE)`, `PRAGMA auto_vacuum = INCREMENTAL`,
///    `VACUUM`, and a final `PRAGMA wal_checkpoint(TRUNCATE)` on a single `WritePool` connection.
///
/// **NEVER** call this automatically in the background!
pub async fn compact_database_now(
    db: &DBService,
    runtime_root: Option<&Path>,
    disk_space_override: Option<u64>,
) -> Result<DatabaseCompactResult, DatabaseMaintenanceError> {
    let started = Instant::now();
    let before = collect_database_maintenance_stats(db, runtime_root, disk_space_override).await?;

    let available_bytes = before.available_disk_bytes.ok_or_else(|| {
        DatabaseMaintenanceError::DiskSpaceUnavailable(
            "could not inspect free space on the database volume".to_string(),
        )
    })?;
    let required_bytes = before
        .db_size_bytes
        .saturating_add(before.wal_size_bytes)
        .saturating_mul(2);
    if available_bytes <= required_bytes {
        return Err(DatabaseMaintenanceError::InsufficientDiskSpace {
            available_bytes,
            required_bytes,
            db_size_bytes: before.db_size_bytes,
        });
    }

    let compaction = compact_legacy_checkpoints(
        db.reader().as_pool(),
        db.writer().as_pool(),
        CheckpointCompactorOptions::default(),
    )
    .await?;

    // Acquire a single dedicated connection from WritePool so `PRAGMA auto_vacuum = INCREMENTAL`
    // and `VACUUM` execute back-to-back on the same SQLite connection outside any transaction.
    let mut conn = db.writer().as_pool().acquire().await?;
    let _: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut *conn)
        .await?;
    sqlx::query("PRAGMA auto_vacuum = INCREMENTAL")
        .execute(&mut *conn)
        .await?;
    sqlx::query("VACUUM").execute(&mut *conn).await?;
    let _: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut *conn)
        .await?;
    let auto_vacuum_code: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(&mut *conn)
        .await
        .unwrap_or(2);
    drop(conn);

    let after = collect_database_maintenance_stats(db, runtime_root, disk_space_override).await?;
    let bytes_reclaimed = before
        .total_size_bytes
        .saturating_sub(after.total_size_bytes);

    Ok(DatabaseCompactResult {
        before_db_size_bytes: before.db_size_bytes,
        before_wal_size_bytes: before.wal_size_bytes,
        before_shm_size_bytes: before.shm_size_bytes,
        before_total_size_bytes: before.total_size_bytes,
        after_db_size_bytes: after.db_size_bytes,
        after_wal_size_bytes: after.wal_size_bytes,
        after_shm_size_bytes: after.shm_size_bytes,
        after_total_size_bytes: after.total_size_bytes,
        bytes_reclaimed,
        auto_vacuum_mode: format_auto_vacuum_mode(auto_vacuum_code),
        compaction,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

struct SqliteFileSizes {
    db_size_bytes: u64,
    wal_size_bytes: u64,
    shm_size_bytes: u64,
}

impl SqliteFileSizes {
    fn total_size_bytes(&self) -> u64 {
        self.db_size_bytes
            .saturating_add(self.wal_size_bytes)
            .saturating_add(self.shm_size_bytes)
    }
}

fn measure_sqlite_files(
    db_path: Option<&Path>,
    page_count: i64,
    page_size: i64,
) -> SqliteFileSizes {
    let fallback_db = (page_count.max(0) as u64).saturating_mul(page_size.max(0) as u64);
    let Some(path) = db_path else {
        return SqliteFileSizes {
            db_size_bytes: fallback_db,
            wal_size_bytes: 0,
            shm_size_bytes: 0,
        };
    };
    let db_size_bytes = std::fs::metadata(path)
        .map(|m| m.len())
        .unwrap_or(fallback_db);
    let wal_size_bytes = sidecar_file_size(path, "-wal");
    let shm_size_bytes = sidecar_file_size(path, "-shm");
    SqliteFileSizes {
        db_size_bytes,
        wal_size_bytes,
        shm_size_bytes,
    }
}

fn sidecar_file_size(db_path: &Path, suffix: &str) -> u64 {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    std::fs::metadata(PathBuf::from(os))
        .map(|m| m.len())
        .unwrap_or(0)
}

async fn resolve_db_file_path(pool: &SqlitePool, db_dir: Option<&Path>) -> Option<PathBuf> {
    if let Ok(rows) = sqlx::query("PRAGMA database_list").fetch_all(pool).await {
        for row in rows {
            let name: String = row.try_get("name").unwrap_or_default();
            let file: String = row.try_get("file").unwrap_or_default();
            if name == "main" && !file.is_empty() {
                return Some(PathBuf::from(file));
            }
        }
    }
    db_dir.map(|dir| dir.join("db.sqlite"))
}

fn format_auto_vacuum_mode(code: i64) -> String {
    match code {
        1 => "FULL".to_string(),
        2 => "INCREMENTAL".to_string(),
        _ => "NONE".to_string(),
    }
}

async fn table_exists(pool: &SqlitePool, name: &str) -> Result<bool, sqlx::Error> {
    let exists: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?)",
    )
    .bind(name)
    .fetch_one(pool)
    .await?;
    Ok(exists != 0)
}

/// Queries free bytes available to the calling user on the filesystem containing `path`.
pub fn available_disk_space_bytes(path: &Path) -> std::io::Result<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDiskFreeSpaceExW(
                lpDirectoryName: *const u16,
                lpFreeBytesAvailableToCaller: *mut u64,
                lpTotalNumberOfBytes: *mut u64,
                lpTotalNumberOfFreeBytes: *mut u64,
            ) -> i32;
        }

        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let wide: Vec<u16> = target
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free_available: u64 = 0;
        let mut total_bytes: u64 = 0;
        let mut total_free: u64 = 0;
        // SAFETY: `wide` is null-terminated UTF-16 and all three out-pointers are valid stack u64s.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_available,
                &mut total_bytes,
                &mut total_free,
            )
        };
        if ok == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(free_available)
        }
    }

    #[cfg(unix)]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};

        #[repr(C)]
        struct StatVfs {
            f_bsize: u64,
            f_frsize: u64,
            f_blocks: u64,
            f_bfree: u64,
            f_bavail: u64,
            f_files: u64,
            f_ffree: u64,
            f_favail: u64,
            f_fsid: u64,
            f_flag: u64,
            f_namemax: u64,
            _padding: [u64; 16],
        }

        unsafe extern "C" {
            fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> std::ffi::c_int;
        }

        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let c_path = CString::new(target.as_os_str().as_bytes())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        let mut stat = std::mem::MaybeUninit::<StatVfs>::zeroed();
        // SAFETY: `c_path` is NUL-terminated and `stat` is a properly aligned zeroed buffer.
        let rc = unsafe { statvfs(c_path.as_ptr(), stat.as_mut_ptr()) };
        if rc != 0 {
            Err(std::io::Error::last_os_error())
        } else {
            // SAFETY: `statvfs` returned 0 and populated the struct.
            let stat = unsafe { stat.assume_init() };
            let block_size = if stat.f_frsize > 0 {
                stat.f_frsize
            } else {
                stat.f_bsize
            };
            Ok(stat.f_bavail.saturating_mul(block_size))
        }
    }

    #[cfg(not(any(windows, unix)))]
    {
        let _ = path;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "disk space check unsupported on this platform",
        ))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod wal_disk_guard_tests {
    use super::*;

    #[tokio::test]
    async fn compact_database_disk_guard_accounts_for_wal_size_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(dir.path()).await.expect("open db");

        // Create a sizeable uncheckpointed WAL so `wal_size_bytes > 0` while keeping db small.
        sqlx::query("CREATE TABLE IF NOT EXISTS wal_probe (id INTEGER PRIMARY KEY, payload TEXT)")
            .execute(db.writer().as_pool())
            .await
            .expect("create wal_probe");
        let blob = "W".repeat(32 * 1024);
        for i in 0..8i64 {
            sqlx::query("INSERT INTO wal_probe (id, payload) VALUES (?, ?)")
                .bind(i)
                .bind(&blob)
                .execute(db.writer().as_pool())
                .await
                .expect("insert wal row");
        }

        let probe = collect_database_maintenance_stats(&db, Some(dir.path()), Some(u64::MAX))
            .await
            .expect("collect stats");
        assert!(
            probe.wal_size_bytes > 0,
            "expected non-empty WAL file for disk-guard test"
        );
        let expected_required = probe
            .db_size_bytes
            .saturating_add(probe.wal_size_bytes)
            .saturating_mul(2);
        assert_eq!(probe.required_disk_bytes, expected_required);

        // Offer free space strictly above `2 * db_size_bytes` yet below `2 * (db + wal)`.
        let between_db_and_db_plus_wal = probe.db_size_bytes.saturating_mul(2).saturating_add(1);
        assert!(between_db_and_db_plus_wal < expected_required);

        let stats_low = collect_database_maintenance_stats(
            &db,
            Some(dir.path()),
            Some(between_db_and_db_plus_wal),
        )
        .await
        .expect("stats with tight disk");
        assert!(
            !stats_low.can_compact,
            "can_compact must be false when free disk space <= 2 * (db + wal)"
        );

        let err = compact_database_now(&db, Some(dir.path()), Some(between_db_and_db_plus_wal))
            .await
            .expect_err("compact_database_now must reject insufficient disk when WAL is large");
        assert!(
            matches!(
                err,
                DatabaseMaintenanceError::InsufficientDiskSpace {
                    required_bytes,
                    ..
                } if required_bytes == expected_required
            ),
            "expected InsufficientDiskSpace with required_bytes == 2*(db+wal), got {err:?}"
        );
    }
}
