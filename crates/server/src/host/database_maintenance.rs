//! Explicit on-demand SQLite database storage telemetry and lossless compaction commands.
//!
//! # Safety Redlines
//! - Full `VACUUM` + `PRAGMA auto_vacuum = INCREMENTAL` NEVER runs automatically in the
//!   background. It executes strictly when explicitly invoked by the user via
//!   `database_compact_now`.
//! - Enforces free disk space > 2x current DB file size before compaction.
//! - Zero direct database driver queries in the host layer (Architecture Invariant I2).

use std::path::Path;

use application::ApplicationError;
use conversations::{
    DatabaseCompactResult, DatabaseMaintenanceError, DatabaseMaintenanceStats,
    collect_database_maintenance_stats, compact_database_now,
};
use db::DBService;
use serde_json::Value;

use crate::domains::{ServerApplicationDomains, internal_error, serialize};

pub(crate) async fn database_maintenance_stats(
    domains: &ServerApplicationDomains,
) -> Result<Value, ApplicationError> {
    let stats =
        stats_with_disk_override(domains.db_service(), Some(&domains.runtime_root), None).await?;
    serialize(stats)
}

pub(crate) async fn database_compact_now(
    domains: &ServerApplicationDomains,
) -> Result<Value, ApplicationError> {
    let result =
        compact_with_disk_override(domains.db_service(), Some(&domains.runtime_root), None).await?;
    serialize(result)
}

pub(crate) async fn stats_with_disk_override(
    db: &DBService,
    runtime_root: Option<&Path>,
    disk_space_override: Option<u64>,
) -> Result<DatabaseMaintenanceStats, ApplicationError> {
    collect_database_maintenance_stats(db, runtime_root, disk_space_override)
        .await
        .map_err(map_maintenance_error)
}

pub(crate) async fn compact_with_disk_override(
    db: &DBService,
    runtime_root: Option<&Path>,
    disk_space_override: Option<u64>,
) -> Result<DatabaseCompactResult, ApplicationError> {
    compact_database_now(db, runtime_root, disk_space_override)
        .await
        .map_err(map_maintenance_error)
}

fn map_maintenance_error(error: DatabaseMaintenanceError) -> ApplicationError {
    match error {
        DatabaseMaintenanceError::InsufficientDiskSpace { .. } => {
            ApplicationError::bad_request(error.to_string())
        }
        other => internal_error(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn database_compact_now_rejects_low_disk_and_enables_incremental_auto_vacuum() {
        let temp = tempfile::tempdir().expect("tempdir");
        let db = DBService::new_at(temp.path())
            .await
            .expect("open file-backed sqlite db");

        let stats = stats_with_disk_override(&db, Some(temp.path()), None)
            .await
            .expect("read stats");
        assert!(stats.db_size_bytes > 0);
        assert_eq!(stats.required_disk_bytes, stats.db_size_bytes * 2);

        // Simulated free disk <= 2x DB size must fail with a structured bad-request message.
        let low_disk = stats.db_size_bytes * 2;
        let err = compact_with_disk_override(&db, Some(temp.path()), Some(low_disk))
            .await
            .expect_err("must reject when free disk <= 2x db size");
        let msg = err.to_string();
        assert!(
            msg.contains("Insufficient free disk space") && msg.contains("GB"),
            "error must report exact GB needed: {msg}"
        );

        // Simulated free disk > 2x DB size must succeed and switch auto_vacuum to INCREMENTAL.
        let ample_disk = stats.db_size_bytes * 4 + 1024 * 1024;
        let result = compact_with_disk_override(&db, Some(temp.path()), Some(ample_disk))
            .await
            .expect("compaction should succeed when free disk > 2x db size");
        assert_eq!(result.auto_vacuum_mode, "INCREMENTAL");
        assert_eq!(result.before_db_size_bytes, stats.db_size_bytes);

        let after_stats = stats_with_disk_override(&db, Some(temp.path()), Some(ample_disk))
            .await
            .expect("stats after compact");
        assert_eq!(after_stats.auto_vacuum_mode, "INCREMENTAL");
        assert!(after_stats.can_compact);
    }
}
