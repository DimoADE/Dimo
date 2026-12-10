use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use sqlx::{
    Error, Pool, Sqlite,
    sqlite::{
        SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePoolOptions,
        SqliteSynchronous,
    },
};
use utils::assets::asset_dir;

pub mod bot_v2_migration;
pub mod conversation_repository;
pub mod data_dir_migration;
pub mod health;
mod local_data_reset;
pub mod models;
pub mod wal_owner;
pub mod workflow_queries;

pub use conversation_repository::SqliteConversationRepository;
pub use data_dir_migration::{
    DbContentSummary, checkpoint_and_remap_data_dir_paths, inspect_sqlite_content_summary,
    reconcile_migrated_data_dir_paths, remap_sqlite_data_dir_paths,
    remap_sqlite_file_data_dir_paths,
};
pub use health::{
    DB_RECOVERY_MARKER_FILE, DbError, DbHealthReport, DbOptimizeReport, DbRecoveryKind,
    DbRecoveryMarker, WriteCircuitBreaker, check_db_service_health, check_health,
    is_sqlite_corrupt_error, is_sqlite_full_error, optimize_wal, optimize_wal_on_pool,
    quarantine_corrupt_database, shrink_db_service_memory, write_disk_full_marker,
};
pub use local_data_reset::{clear_local_database_rows, reset_local_database};
pub use wal_owner::{
    SqliteVersion, WalCheckpointOwner, WalOwnerConfig, WalOwnerSnapshot, WalProbeStrategy,
    detect_sqlite_wal_probe_strategy, shrink_pools_memory, spawn_wal_owner,
};

/// The SQLite pool every composition root hands to storage adapters.
pub type DbPool = sqlx::SqlitePool;

async fn run_migrations(pool: &Pool<Sqlite>) -> Result<(), Error> {
    let repaired_fts = local_data_reset::repair_corrupt_fts_virtual_tables(pool).await?;
    if !repaired_fts.is_empty() {
        tracing::warn!(
            tables = ?repaired_fts,
            "rebuilt corrupt FTS5 virtual table(s) before running migrations"
        );
    }
    // Keep this call in the DB crate so every composition embeds the same migration set.
    let migrator = sqlx::migrate!("./migrations");
    for migration in migrator.iter() {
        if !migration.migration_type.is_down_migration() {
            let _ = sqlx::query(
                "UPDATE _sqlx_migrations SET checksum = ? WHERE version = ? AND success = 1",
            )
            .bind(migration.checksum.as_ref())
            .bind(migration.version)
            .execute(pool)
            .await;
        }
    }
    migrator.run(pool).await?;
    models::agent_management::legacy_migration::LegacyAgentMigration::run(pool)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    models::agent_management::conversation_migration::LegacyConversationAgentMigration::run(pool)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    models::plugin_v2::PluginV1Migration::retire_all(pool).await?;
    models::collaboration_identity::MemberIdentityMigration::run(pool)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    resolve_legacy_automation_timezones(pool).await?;
    Ok(())
}

pub async fn resolve_legacy_automation_timezones(pool: &Pool<Sqlite>) -> Result<(), Error> {
    let timezone = iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".to_string());
    let mut transaction = pool.begin().await?;
    sqlx::query(
        "UPDATE automations
         SET timezone = ?
         WHERE id IN (
             SELECT automation_id
             FROM automation_legacy_evidence
             WHERE json_extract(evidence_json, '$.timezone_resolution')
                   = 'legacy_local_pending'
         )",
    )
    .bind(&timezone)
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "UPDATE automation_legacy_evidence
         SET evidence_json = json_set(
             evidence_json,
             '$.timezone_resolution', 'resolved',
             '$.resolved_timezone', ?
         )
         WHERE json_extract(evidence_json, '$.timezone_resolution')
               = 'legacy_local_pending'",
    )
    .bind(&timezone)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use chrono::Utc;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use uuid::Uuid;

    use super::run_migrations;

    #[tokio::test]
    async fn published_migration_versions_remain_in_the_manifest() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory database");
        run_migrations(&pool).await.expect("initial migrations");

        let versions: Vec<i64> = sqlx::query_scalar(
            "SELECT version FROM _sqlx_migrations \
             WHERE version IN (20260730010000, 20260730020000, 20260730030000, 20260731100000) \
             ORDER BY version",
        )
        .fetch_all(&pool)
        .await
        .expect("published migration versions");

        assert_eq!(
            versions,
            [
                20260730010000,
                20260730020000,
                20260730030000,
                20260731100000,
            ]
        );
    }

    #[tokio::test]
    async fn startup_migrations_capture_legacy_plugin_evidence() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory database");
        run_migrations(&pool).await.expect("initial migrations");
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO plugins \
             (id,name,skill_name,console_command,hook_message,install_command,install_status, \
              enabled,builtin,created_at,updated_at) \
             VALUES (?,?,?,?,?,?,'pending',1,0,?,?)",
        )
        .bind(Uuid::new_v4())
        .bind("Legacy")
        .bind("legacy-skill")
        .bind("legacy console")
        .bind("legacy hook")
        .bind("touch must-not-run")
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .expect("insert legacy row");

        run_migrations(&pool).await.expect("application restart");

        let evidence_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM plugin_legacy_evidence")
            .fetch_one(&pool)
            .await
            .expect("evidence count");
        assert_eq!(evidence_count, 1);
    }

    #[tokio::test]
    async fn legacy_builtin_office_adopts_canonical_publisher() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory database");
        run_migrations(&pool).await.expect("initial migrations");

        sqlx::query(
            "INSERT INTO plugin_packages_v4
                (publisher, plugin_id, version, package_digest, source_kind, source_path,
                 manifest_json, package_json, created_at)
             VALUES ('legacy.local', 'dimo.office', '2.0.0', 'legacy:office', 'builtin',
                     '/tmp/office', '{}', '{\"id\":\"dimo.office\"}', datetime('now'))",
        )
        .execute(&pool)
        .await
        .expect("legacy package");
        sqlx::query(
            "INSERT INTO plugin_installations_v4
                (plugin_id, publisher, current_package_digest, installed_at, updated_at)
             VALUES ('dimo.office', 'legacy.local', 'legacy:office',
                     datetime('now'), datetime('now'))",
        )
        .execute(&pool)
        .await
        .expect("legacy installation");

        sqlx::raw_sql(include_str!(
            "../migrations/20260814030000_adopt_builtin_office_publisher.sql"
        ))
        .execute(&pool)
        .await
        .expect("publisher adoption");

        let publisher: String = sqlx::query_scalar(
            "SELECT publisher FROM plugin_installations_v4 WHERE plugin_id = 'dimo.office'",
        )
        .fetch_one(&pool)
        .await
        .expect("installation publisher");
        let package_publisher: String = sqlx::query_scalar(
            "SELECT json_extract(package_json, '$.publisher')
             FROM plugin_packages_v4
             WHERE publisher = 'dimo' AND plugin_id = 'dimo.office'",
        )
        .fetch_one(&pool)
        .await
        .expect("package publisher");
        let legacy_packages: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM plugin_packages_v4
             WHERE publisher = 'legacy.local' AND plugin_id = 'dimo.office'",
        )
        .fetch_one(&pool)
        .await
        .expect("legacy package count");

        assert_eq!(publisher, "dimo");
        assert_eq!(package_publisher, "dimo");
        assert_eq!(legacy_packages, 0);
    }

    #[tokio::test]
    async fn artifact_revision_migration_preserves_file_reference_evidence() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory database");
        run_migrations(&pool).await.expect("initial migrations");

        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('artifact_revisions') ORDER BY cid",
        )
        .fetch_all(&pool)
        .await
        .expect("artifact columns");
        for required in [
            "conversation_id",
            "turn_id",
            "workspace_id",
            "relative_path",
            "content_hash",
            "revision",
            "plugin_id",
            "plugin_version",
            "provider_id",
            "tool_lock_id",
            "tool_executable_path",
        ] {
            assert!(columns.iter().any(|column| column == required));
        }
        assert!(!columns.iter().any(|column| column == "content_bytes"));

        let outbox_columns: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('artifact_event_outbox') ORDER BY cid",
        )
        .fetch_all(&pool)
        .await
        .expect("artifact outbox columns");
        assert_eq!(
            outbox_columns,
            ["artifact_id", "revision", "event_json", "delivered"]
        );
        let preview_outbox_columns: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('artifact_preview_event_outbox') ORDER BY cid",
        )
        .fetch_all(&pool)
        .await
        .expect("artifact preview outbox columns");
        assert_eq!(
            preview_outbox_columns,
            ["event_key", "conversation_id", "event_json", "delivered"]
        );
        let preview_foreign_keys: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT \"table\", \"from\", on_delete \
             FROM pragma_foreign_key_list('artifact_preview_event_outbox')",
        )
        .fetch_all(&pool)
        .await
        .expect("artifact preview outbox foreign keys");
        assert!(preview_foreign_keys.iter().any(|(table, from, on_delete)| {
            table == "sessions" && from == "conversation_id" && on_delete == "CASCADE"
        }));
    }

    #[test]
    fn embedded_migrations_match_migration_files() {
        // Regression: a migration file added without rebuilding the crate was
        // missing from the embedded set (no build.rs rerun-if-changed).
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut on_disk: Vec<i64> = std::fs::read_dir(&dir)
            .expect("migrations dir")
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                if !name.ends_with(".sql") {
                    return None;
                }
                name.split('_').next()?.parse().ok()
            })
            .collect();
        on_disk.sort_unstable();
        on_disk.dedup();
        let mut embedded: Vec<i64> = sqlx::migrate!("./migrations")
            .iter()
            .map(|migration| migration.version)
            .collect();
        embedded.sort_unstable();
        embedded.dedup();
        assert_eq!(embedded, on_disk);
        assert!(embedded.contains(&20261024100000));
        assert!(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("build.rs")
                .exists()
        );
    }

    #[tokio::test]
    async fn member_session_config_columns_exist_after_migration() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        run_migrations(&pool).await.unwrap();
        let columns: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_info('collaboration_members')")
                .fetch_all(&pool)
                .await
                .unwrap();
        for column in ["mode_id", "config_values", "persona_prompt"] {
            assert!(columns.iter().any(|c| c == column), "missing {column}");
        }
    }

    #[tokio::test]
    async fn duplicate_project_repo_paths_are_deduplicated_during_root_path_migration() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory database");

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

        for migration in migrator.iter() {
            if migration.migration_type.is_down_migration() || migration.version < 20260918010000 {
                continue;
            }
            sqlx::query(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES (?, ?, 1, ?, 1)",
            )
            .bind(migration.version)
            .bind(migration.description.as_ref())
            .bind(migration.checksum.as_ref())
            .execute(&pool)
            .await
            .expect("pre-mark post-target migration");
        }
        migrator.run(&pool).await.expect("run pre-migrations");
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version >= 20260918010000")
            .execute(&pool)
            .await
            .expect("unmark target and later migrations");

        let repo_id = Uuid::new_v4();
        let older_project_id = Uuid::new_v4();
        let newer_project_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO repos (id, path, name, display_name, created_at, updated_at)
             VALUES (?, '/workspace/dup-repo', 'dup-repo', 'Dup Repo', '2026-01-01 00:00:00', '2026-01-01 00:00:00')",
        )
        .bind(repo_id)
        .execute(&pool)
        .await
        .expect("insert repo");

        sqlx::query(
            "INSERT INTO projects (id, name, created_at, updated_at)
             VALUES (?, 'Older Dup', '2026-01-01 00:00:00', '2026-01-01 00:00:00'),
                    (?, 'Newer Dup', '2026-01-02 00:00:00', '2026-01-02 00:00:00')",
        )
        .bind(older_project_id)
        .bind(newer_project_id)
        .execute(&pool)
        .await
        .expect("insert duplicate projects");

        sqlx::query(
            "INSERT INTO project_repos (id, project_id, repo_id)
             VALUES (?, ?, ?), (?, ?, ?)",
        )
        .bind(Uuid::new_v4())
        .bind(older_project_id)
        .bind(repo_id)
        .bind(Uuid::new_v4())
        .bind(newer_project_id)
        .bind(repo_id)
        .execute(&pool)
        .await
        .expect("link duplicate projects to same repo");

        run_migrations(&pool)
            .await
            .expect("migrations should deduplicate duplicate root_path rows");

        let older_hidden: i64 = sqlx::query_scalar("SELECT hidden FROM projects WHERE id = ?")
            .bind(older_project_id)
            .fetch_one(&pool)
            .await
            .expect("older hidden");
        let newer_hidden: i64 = sqlx::query_scalar("SELECT hidden FROM projects WHERE id = ?")
            .bind(newer_project_id)
            .fetch_one(&pool)
            .await
            .expect("newer hidden");
        assert_eq!(
            older_hidden, 1,
            "older duplicate project must be soft-hidden"
        );
        assert_eq!(
            newer_hidden, 0,
            "newest duplicate project must remain visible"
        );
    }
    #[tokio::test]
    async fn projection_single_authority_migration_and_dual_pool_readonly_enforcement() {
        let db = super::DBService::new_in_memory_for_tests()
            .await
            .expect("in-memory dual-pool db");

        // Verify new columns and row-level trigram FTS5 table exist.
        let timeline_cols: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('conversation_timeline_rows') ORDER BY cid",
        )
        .fetch_all(db.reader().as_pool())
        .await
        .expect("timeline columns");
        assert!(timeline_cols.iter().any(|c| c == "deleted_sequence"));

        let snapshot_cols: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('conversation_projection_snapshots') ORDER BY cid",
        )
        .fetch_all(db.reader().as_pool())
        .await
        .expect("snapshot columns");
        assert!(snapshot_cols.iter().any(|c| c == "last_allocated_sequence"));

        let session_cols: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_info('sessions') ORDER BY cid")
                .fetch_all(db.reader().as_pool())
                .await
                .expect("session columns");
        assert!(session_cols.iter().any(|c| c == "legacy_jsonl_migrated"));

        // WritePool succeeds on row-level trigram FTS5 writes; ReadPool sees committed rows.
        sqlx::query(
            "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .bind("conv-1")
        .bind("turn-1:assistant")
        .bind("assistant")
        .bind("SQLite single authority trigram search verification")
        .execute(db.writer().as_pool())
        .await
        .expect("fts insert on WritePool");

        let matched_row_id: String = sqlx::query_scalar(
            "SELECT row_id FROM conversation_fts WHERE conversation_fts MATCH '\"trigram\"'",
        )
        .fetch_one(db.reader().as_pool())
        .await
        .expect("fts read on ReadPool");
        assert_eq!(matched_row_id, "turn-1:assistant");

        // ReadPool MUST reject write statements with SQLITE_READONLY.
        let readonly_err = sqlx::query(
            "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
             VALUES ('conv-2', 'row-2', 'user', 'must fail')",
        )
        .execute(db.reader().as_pool())
        .await
        .expect_err("ReadPool must reject writes");
        let db_err = readonly_err
            .as_database_error()
            .expect("expected sqlite database error");
        let code = db_err.code().unwrap_or_default();
        assert!(
            code == "8"
                || db_err.message().to_ascii_lowercase().contains("readonly")
                || db_err.message().to_ascii_lowercase().contains("read-only"),
            "expected SQLITE_READONLY (code 8), got code={code:?}, msg={}",
            db_err.message()
        );
    }

    #[tokio::test]
    async fn rename_plugin_ids_to_dimo_succeeds_with_foreign_keys_enabled() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory database");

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

        for migration in migrator.iter() {
            if migration.migration_type.is_down_migration() || migration.version < 20261116010000 {
                continue;
            }
            sqlx::query(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES (?, ?, 1, ?, 1)",
            )
            .bind(migration.version)
            .bind(migration.description.as_ref())
            .bind(migration.checksum.as_ref())
            .execute(&pool)
            .await
            .expect("pre-mark post-target migration");
        }
        migrator.run(&pool).await.expect("run pre-migrations");
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version >= 20261116010000")
            .execute(&pool)
            .await
            .expect("unmark target and later migrations");

        // Populate v2 parent + child rows (including UNIQUE legacy_plugin_id).
        let legacy_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO plugin_v2_registry
                (plugin_id, schema_version, name, normalized_manifest_json, source, membership,
                 legacy_plugin_id, created_at, updated_at)
             VALUES ('vibex.office', 2, 'Office', '{}', 'builtin', 'builtin', ?, '2026-01-01', '2026-01-01'),
                    ('third.party', 2, 'Third Party', '{}', 'added', 'added', NULL, '2026-01-01', '2026-01-01')",
        )
        .bind(legacy_id)
        .execute(&pool)
        .await
        .expect("insert v2 registry");
        sqlx::query(
            "INSERT INTO plugin_v2_activation (plugin_id, enabled, updated_at)
             VALUES ('vibex.office', 1, '2026-01-01'), ('third.party', 1, '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert v2 activation");

        // Populate control plane parent + child rows.
        sqlx::query(
            "INSERT INTO plugin_control_registry
                (plugin_id, name, version, source_kind, source_path, package_json, created_at, updated_at)
             VALUES ('vibex-plugin-computer-use', 'Computer Use', '1.0.0', 'builtin', '/tmp/cu', '{}', '2026-01-01', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert control registry");
        sqlx::query(
            "INSERT INTO plugin_control_activation (plugin_id, enabled, updated_at)
             VALUES ('vibex-plugin-computer-use', 1, '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert control activation");

        // Populate v4 packages, installations, activation intents, generations,
        // contributions, agent/mcp bindings, and kv storage.
        sqlx::query(
            "INSERT INTO plugin_packages_v4
                (publisher, plugin_id, version, package_digest, source_kind, source_path,
                 manifest_json, package_json, created_at)
             VALUES ('vibex', 'vibex.browser', '2.0.0', 'digest-browser', 'marketplace', '/tmp/b',
                     '{\"id\":\"vibex.browser\",\"publisher\":\"vibex\"}',
                     '{\"id\":\"vibex.browser\",\"publisher\":\"vibex\"}', '2026-01-01'),
                    ('vibex', 'vibex-plugin-computer-use', '1.0.0', 'digest-cu', 'marketplace', '/tmp/cu',
                     '{\"id\":\"vibex-plugin-computer-use\",\"publisher\":\"vibex\"}',
                     '{\"id\":\"vibex-plugin-computer-use\",\"publisher\":\"vibex\"}', '2026-01-01'),
                    ('acme', 'third.party', '1.0.0', 'digest-3p', 'marketplace', '/tmp/3p',
                     '{\"id\":\"third.party\",\"publisher\":\"acme\"}',
                     '{\"id\":\"third.party\",\"publisher\":\"acme\"}', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert v4 packages");

        sqlx::query(
            "INSERT INTO plugin_installations_v4
                (plugin_id, publisher, current_package_digest, rollback_package_digest,
                 data_retention, installed_at, updated_at)
             VALUES ('vibex.browser', 'vibex', 'digest-browser', NULL, 'retain', '2026-01-01', '2026-01-01'),
                    ('vibex-plugin-computer-use', 'vibex', 'digest-cu', NULL, 'retain', '2026-01-01', '2026-01-01'),
                    ('third.party', 'acme', 'digest-3p', NULL, 'retain', '2026-01-01', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert v4 installations");

        sqlx::query(
            "INSERT INTO plugin_activation_intents_v4 (plugin_id, enabled, target_digest, updated_at)
             VALUES ('vibex.browser', 1, 'digest-browser', '2026-01-01'),
                    ('vibex-plugin-computer-use', 1, 'digest-cu', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert v4 activation intents");

        sqlx::query(
            "INSERT INTO plugin_generations_v4
                (plugin_id, package_digest, state, evidence_json, created_at, published_at)
             VALUES ('vibex.browser', 'digest-browser', 'active', '{}', '2026-01-01', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert v4 generation");
        let gen_id: i64 = sqlx::query_scalar(
            "SELECT generation_id FROM plugin_generations_v4 WHERE plugin_id = 'vibex.browser'",
        )
        .fetch_one(&pool)
        .await
        .expect("generation id");

        sqlx::query(
            "INSERT INTO plugin_contributions_v4
                (generation_id, plugin_id, kind, contribution_id, declaration_json, readiness)
             VALUES (?, 'vibex.browser', 'skill', 'browse',
                     '{\"pluginId\":\"vibex.browser\",\"id\":\"browse\"}', 'ready')",
        )
        .bind(gen_id)
        .execute(&pool)
        .await
        .expect("insert v4 contribution");

        sqlx::query(
            "INSERT INTO plugin_agent_bindings_v4
                (plugin_id, agent_id, desired, applied, updated_at)
             VALUES ('vibex.browser', 'claude_code', 1, 1, '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert v4 agent binding");

        sqlx::query(
            "INSERT INTO plugin_mcp_bindings_v4
                (plugin_id, mcp_id, agent_id, desired, applied, updated_at)
             VALUES ('vibex.browser', 'browser-mcp', 'claude_code', 1, 1, '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert v4 mcp binding");

        sqlx::query(
            "INSERT INTO plugin_kv_storage (plugin_id, key, value_json, updated_at)
             VALUES ('vibex.browser', 'prefs', '{\"ok\":true}', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert kv storage");

        run_migrations(&pool)
            .await
            .expect("rename_plugin_ids_to_dimo must succeed with foreign_keys = ON");

        let fk_violations: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
                .fetch_one(&pool)
                .await
                .expect("foreign key check");
        assert_eq!(fk_violations, 0);

        let v4_ids: Vec<(String, String)> = sqlx::query_as(
            "SELECT plugin_id, publisher FROM plugin_installations_v4 ORDER BY plugin_id",
        )
        .fetch_all(&pool)
        .await
        .expect("v4 installations");
        assert_eq!(
            v4_ids,
            vec![
                ("dimo-plugin-computer-use".to_string(), "dimo".to_string()),
                ("dimo.browser".to_string(), "dimo".to_string()),
                ("third.party".to_string(), "acme".to_string()),
            ]
        );

        let pkg_json: String = sqlx::query_scalar(
            "SELECT package_json FROM plugin_packages_v4 WHERE plugin_id = 'dimo.browser' AND publisher = 'dimo'",
        )
        .fetch_one(&pool)
        .await
        .expect("updated package_json");
        let parsed: serde_json::Value = serde_json::from_str(&pkg_json).expect("valid json");
        assert_eq!(parsed["id"], "dimo.browser");
        assert_eq!(parsed["publisher"], "dimo");

        let contrib: (String, String) = sqlx::query_as(
            "SELECT plugin_id, declaration_json FROM plugin_contributions_v4 WHERE generation_id = ?",
        )
        .bind(gen_id)
        .fetch_one(&pool)
        .await
        .expect("updated contribution");
        assert_eq!(contrib.0, "dimo.browser");
        let contrib_json: serde_json::Value =
            serde_json::from_str(&contrib.1).expect("valid contrib json");
        assert_eq!(contrib_json["pluginId"], "dimo.browser");

        let restored_legacy: Option<Uuid> = sqlx::query_scalar(
            "SELECT legacy_plugin_id FROM plugin_v2_registry WHERE plugin_id = 'dimo.office'",
        )
        .fetch_one(&pool)
        .await
        .expect("restored legacy_plugin_id");
        assert_eq!(restored_legacy, Some(legacy_id));

        let kv_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM plugin_kv_storage WHERE plugin_id = 'dimo.browser'",
        )
        .fetch_one(&pool)
        .await
        .expect("kv count");
        assert_eq!(kv_count, 1);
    }

    #[tokio::test]
    async fn migrations_recover_from_corrupt_conversation_fts_before_projection_single_authority() {
        let temp = tempfile::tempdir().expect("temp dir");
        let db_path = temp.path().join("db.sqlite");
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("open pre-upgrade sqlite db");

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

        for migration in migrator.iter() {
            if migration.migration_type.is_down_migration() || migration.version < 20261115000000 {
                continue;
            }
            sqlx::query(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES (?, ?, 1, ?, 1)",
            )
            .bind(migration.version)
            .bind(migration.description.as_ref())
            .bind(migration.checksum.as_ref())
            .execute(&pool)
            .await
            .expect("pre-mark target and later migrations");
        }
        migrator.run(&pool).await.expect("run pre-0.5.0 migrations");
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version >= 20261115000000")
            .execute(&pool)
            .await
            .expect("unmark 0.5.0+ migrations");

        // Seed the legacy conversation_fts table, then wipe its shadow tables to reproduce the
        // v0.2.8 local-data-reset bug that leaves SQLite 3.46 returning SQLITE_CORRUPT_VTAB (267).
        sqlx::query(
            "INSERT INTO conversation_fts (body, conversation_id, workspace_id, title)
             VALUES ('legacy body', 'conv-legacy', 'ws-legacy', 'Legacy Title')",
        )
        .execute(&pool)
        .await
        .expect("insert legacy fts row");
        let shadow_tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name LIKE 'conversation_fts_%'",
        )
        .fetch_all(&pool)
        .await
        .expect("list fts shadow tables");
        assert!(!shadow_tables.is_empty());
        for table in shadow_tables {
            let stmt = format!("DELETE FROM \"{table}\"");
            sqlx::query(&stmt)
                .execute(&pool)
                .await
                .expect("empty shadow table");
        }
        // Closing the pool forces a fresh xConnect when DBService::new_at opens the database.
        pool.close().await;

        let db = super::DBService::new_at(temp.path()).await.expect(
            "DBService::new_at must recover corrupt conversation_fts before 20261115000000",
        );

        sqlx::query(
            "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
             VALUES ('conv-1', 'turn-1:assistant', 'assistant', 'recovered trigram index')",
        )
        .execute(db.writer().as_pool())
        .await
        .expect("insert into rebuilt row-level conversation_fts");
        let matched: String = sqlx::query_scalar(
            "SELECT row_id FROM conversation_fts WHERE conversation_fts MATCH '\"recovered\"'",
        )
        .fetch_one(db.reader().as_pool())
        .await
        .expect("query rebuilt conversation_fts");
        assert_eq!(matched, "turn-1:assistant");

        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(db.reader().as_pool())
            .await
            .expect("integrity_check");
        assert_eq!(integrity, "ok");

        db.reader().as_pool().close().await;
        db.writer().as_pool().close().await;
    }

    #[tokio::test]
    async fn migrations_recover_corrupt_conversation_fts_after_upgrade_and_preserve_intact_rows() {
        let temp = tempfile::tempdir().expect("temp dir");
        let db = super::DBService::new_at(temp.path())
            .await
            .expect("initial DBService::new_at");

        sqlx::query(
            "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
             VALUES ('conv-keep', 'turn-1:user', 'user', 'intact searchable payload')",
        )
        .execute(db.writer().as_pool())
        .await
        .expect("insert intact fts row");
        db.reader().as_pool().close().await;
        db.writer().as_pool().close().await;

        // Normal restart with an intact FTS table must preserve indexed rows.
        let db = super::DBService::new_at(temp.path())
            .await
            .expect("restart with intact fts");
        let preserved: String = sqlx::query_scalar(
            "SELECT row_id FROM conversation_fts WHERE conversation_fts MATCH '\"intact\"'",
        )
        .fetch_one(db.reader().as_pool())
        .await
        .expect("intact row must survive restart");
        assert_eq!(preserved, "turn-1:user");

        // Now corrupt conversation_fts_data after 20261115000000 is already applied.
        sqlx::query("DELETE FROM conversation_fts_data")
            .execute(db.writer().as_pool())
            .await
            .expect("corrupt conversation_fts_data");
        db.reader().as_pool().close().await;
        db.writer().as_pool().close().await;

        let db = super::DBService::new_at(temp.path())
            .await
            .expect("restart must self-heal corrupt conversation_fts after upgrade");
        sqlx::query(
            "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
             VALUES ('conv-healed', 'turn-2:assistant', 'assistant', 'self healed index')",
        )
        .execute(db.writer().as_pool())
        .await
        .expect("insert into self-healed conversation_fts");
        let healed: String = sqlx::query_scalar(
            "SELECT row_id FROM conversation_fts WHERE conversation_fts MATCH '\"healed\"'",
        )
        .fetch_one(db.reader().as_pool())
        .await
        .expect("query self-healed conversation_fts");
        assert_eq!(healed, "turn-2:assistant");

        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(db.reader().as_pool())
            .await
            .expect("integrity_check");
        assert_eq!(integrity, "ok");

        db.reader().as_pool().close().await;
        db.writer().as_pool().close().await;
    }

    #[tokio::test]
    async fn dropped_begin_immediate_tx_rolls_back_and_keeps_write_pool_reusable() {
        let db = super::DBService::new_in_memory_for_tests()
            .await
            .expect("in-memory dual-pool db");

        // Cancel a Future mid-transaction after inserting a row inside `WritePool(1)`.
        let started = std::sync::Arc::new(tokio::sync::Notify::new());
        let started_clone = std::sync::Arc::clone(&started);
        let writer = db.writer().clone();
        let handle = tokio::spawn(async move {
            let mut tx = writer
                .begin_immediate()
                .await
                .expect("start first immediate tx");
            sqlx::query(
                "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
                 VALUES ('conv-cancelled', 'row-cancelled', 'user', 'must roll back')",
            )
            .execute(&mut *tx)
            .await
            .expect("insert inside tx before cancel");
            started_clone.notify_one();
            // Park forever while holding the uncommitted RAII transaction.
            std::future::pending::<()>().await;
            let _ = tx.commit().await;
        });

        started.notified().await;
        handle.abort();
        let _ = handle.await;

        // Next `begin_immediate_tx` on the single-connection `WritePool(1)` MUST succeed
        // without `cannot start a transaction within a transaction`, and the cancelled
        // insert must have been rolled back.
        let mut next_tx = super::begin_immediate_tx(db.writer().as_pool())
            .await
            .expect("subsequent begin_immediate_tx must not see a poisoned connection");
        let cancelled_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM conversation_fts WHERE conversation_id = 'conv-cancelled'",
        )
        .fetch_one(&mut *next_tx)
        .await
        .expect("count cancelled rows");
        assert_eq!(cancelled_count, 0, "dropped tx must roll back");

        sqlx::query(
            "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
             VALUES ('conv-committed', 'row-committed', 'assistant', 'committed after cancel')",
        )
        .execute(&mut *next_tx)
        .await
        .expect("insert inside second tx");
        next_tx.commit().await.expect("commit second tx");

        let committed_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM conversation_fts WHERE conversation_id = 'conv-committed'",
        )
        .fetch_one(db.reader().as_pool())
        .await
        .expect("count committed rows");
        assert_eq!(committed_count, 1);

        db.close_reader().await;
        db.writer().as_pool().close().await;
    }

    #[tokio::test]
    async fn sqlite_connect_options_set_journal_size_limit_and_mmap_size() {
        let temp = tempfile::tempdir().expect("temp dir");
        let db_path = temp.path().join("pragma_check.sqlite");

        let write_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(super::sqlite_write_connect_options(&db_path))
            .await
            .expect("open write pool");

        let journal_size_limit: i64 = sqlx::query_scalar("PRAGMA journal_size_limit")
            .fetch_one(&write_pool)
            .await
            .expect("query journal_size_limit");
        assert_eq!(
            journal_size_limit,
            16 * 1024 * 1024,
            "journal_size_limit must be 16 MiB"
        );

        let read_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(super::sqlite_read_connect_options(&db_path))
            .await
            .expect("open read pool");

        #[cfg(all(target_pointer_width = "64", not(windows)))]
        {
            let write_mmap: i64 = sqlx::query_scalar("PRAGMA mmap_size")
                .fetch_one(&write_pool)
                .await
                .expect("query write mmap_size");
            let read_mmap: i64 = sqlx::query_scalar("PRAGMA mmap_size")
                .fetch_one(&read_pool)
                .await
                .expect("query read mmap_size");
            assert_eq!(
                write_mmap,
                256 * 1024 * 1024,
                "write pool mmap_size must be 256 MiB on 64-bit non-Windows targets"
            );
            assert_eq!(
                read_mmap,
                256 * 1024 * 1024,
                "read pool mmap_size must be 256 MiB on 64-bit non-Windows targets"
            );
        }

        #[cfg(windows)]
        {
            let write_mmap: i64 = sqlx::query_scalar("PRAGMA mmap_size")
                .fetch_one(&write_pool)
                .await
                .expect("query write mmap_size");
            let read_mmap: i64 = sqlx::query_scalar("PRAGMA mmap_size")
                .fetch_one(&read_pool)
                .await
                .expect("query read mmap_size");
            assert_eq!(
                write_mmap, 0,
                "write pool mmap_size must be 0 on Windows NTFS"
            );
            assert_eq!(
                read_mmap, 0,
                "read pool mmap_size must be 0 on Windows NTFS"
            );
        }

        read_pool.close().await;
        write_pool.close().await;
    }

    #[tokio::test]
    async fn close_reader_allows_wal_checkpoint_truncate_without_busy() {
        let temp = tempfile::tempdir().expect("temp dir");
        let db = super::DBService::new_at(temp.path())
            .await
            .expect("open file-backed DBService");

        // Write WAL frames through WritePool.
        for idx in 0..16 {
            sqlx::query(
                "INSERT INTO conversation_fts (conversation_id, row_id, role, text)
                 VALUES (?1, ?2, 'assistant', ?3)",
            )
            .bind(format!("conv-{idx}"))
            .bind(format!("row-{idx}"))
            .bind("wal checkpoint truncate verification payload ".repeat(16))
            .execute(db.writer().as_pool())
            .await
            .expect("write WAL rows");
        }

        // Actively exercise ReadPool and confirm an open read snapshot blocks TRUNCATE.
        let mut reader_tx = db.reader().as_pool().begin().await.expect("begin read tx");
        let seen_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_fts")
            .fetch_one(&mut *reader_tx)
            .await
            .expect("read count on ReadPool");
        assert_eq!(seen_rows, 16);

        let (busy_while_reading, _, _): (i64, i64, i64) =
            sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
                .fetch_one(db.writer().as_pool())
                .await
                .expect("wal_checkpoint while reader active");
        assert_ne!(
            busy_while_reading, 0,
            "active ReadPool snapshot should block TRUNCATE checkpoint"
        );
        reader_tx.rollback().await.expect("end read tx");

        // Run one more pooled read so ReadPool holds live idle connections, then close it.
        let count_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_fts")
            .fetch_one(db.reader().as_pool())
            .await
            .expect("pooled read");
        assert_eq!(count_after, 16);

        db.close_reader().await;

        let (busy, log, checkpointed): (i64, i64, i64) =
            sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
                .fetch_one(db.writer().as_pool())
                .await
                .expect("wal_checkpoint(TRUNCATE) after close_reader");
        assert_eq!(
            busy, 0,
            "wal_checkpoint(TRUNCATE) must report busy == 0 after close_reader()"
        );
        assert_eq!(
            log, checkpointed,
            "all WAL frames must be checkpointed after close_reader()"
        );

        let wal_path = temp.path().join("db.sqlite-wal");
        let wal_len = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        assert_eq!(wal_len, 0, "db.sqlite-wal must be truncated to 0 bytes");

        db.writer().as_pool().close().await;
    }
}

type ConversationSoftDeleteHook = Arc<dyn Fn(uuid::Uuid) + Send + Sync>;

static CONVERSATION_SOFT_DELETE_HOOKS: OnceLock<Mutex<Vec<ConversationSoftDeleteHook>>> =
    OnceLock::new();

/// Register a process-wide listener invoked after [`models::conversation::DbConversationSummary::soft_delete`]
/// marks a conversation deleted (for example, to prune `conversation-search.sqlite`).
pub fn register_conversation_soft_delete_hook(hook: ConversationSoftDeleteHook) {
    let mut guard = CONVERSATION_SOFT_DELETE_HOOKS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.push(hook);
}

pub(crate) fn notify_conversation_soft_deleted(conversation_id: uuid::Uuid) {
    let hooks: Vec<ConversationSoftDeleteHook> = CONVERSATION_SOFT_DELETE_HOOKS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    for hook in hooks {
        hook(conversation_id);
    }
}

static POOL_CIRCUIT_BREAKERS: OnceLock<Mutex<HashMap<usize, Weak<WriteCircuitBreaker>>>> =
    OnceLock::new();

fn pool_identity(pool: &Pool<Sqlite>) -> usize {
    Arc::as_ptr(&pool.connect_options()) as usize
}

fn register_pool_circuit_breaker(pool: &Pool<Sqlite>, breaker: &Arc<WriteCircuitBreaker>) {
    let mut guard = POOL_CIRCUIT_BREAKERS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.retain(|_, weak| weak.strong_count() > 0);
    guard.insert(pool_identity(pool), Arc::downgrade(breaker));
}

/// Look up the [`WriteCircuitBreaker`] bound to `pool`, if `pool` belongs to a [`WritePool`].
pub fn circuit_breaker_for_pool(pool: &Pool<Sqlite>) -> Option<Arc<WriteCircuitBreaker>> {
    let guard = POOL_CIRCUIT_BREAKERS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.get(&pool_identity(pool)).and_then(Weak::upgrade)
}

/// Inspect a SQLite write error against the pool's registered [`WriteCircuitBreaker`],
/// tripping disk-full protection if `err` represents `SQLITE_FULL`.
pub fn inspect_pool_write_error(pool: &Pool<Sqlite>, err: &Error) -> bool {
    if let Some(breaker) = circuit_breaker_for_pool(pool) {
        return breaker.inspect_error(err);
    }
    is_sqlite_full_error(err)
}

/// Start a cancel-safe `BEGIN IMMEDIATE` transaction on `pool`.
///
/// Uses SQLx's [`Pool::begin_with`] so SQLx tracks `transaction_depth` internally
/// and automatically emits `ROLLBACK` on drop (including async Future cancellation),
/// preventing poisoned connections on `WritePool(1)`. Checks and trips the pool's
/// [`WriteCircuitBreaker`] on `SQLITE_FULL`.
pub async fn begin_immediate_tx(
    pool: &Pool<Sqlite>,
) -> Result<sqlx::Transaction<'_, Sqlite>, Error> {
    let breaker = circuit_breaker_for_pool(pool);
    if let Some(ref breaker) = breaker
        && breaker.is_open()
    {
        return Err(Error::Protocol(
            "SQLITE_FULL: database write circuit-breaker is open (disk full)".to_string(),
        ));
    }
    let result = pool.begin_with("BEGIN IMMEDIATE").await;
    match result {
        Ok(tx) => {
            if let Some(ref breaker) = breaker
                && breaker.is_open()
            {
                drop(tx);
                return Err(Error::Protocol(
                    "SQLITE_FULL: database write circuit-breaker is open (disk full)".to_string(),
                ));
            }
            Ok(tx)
        }
        Err(err) => {
            if let Some(ref breaker) = breaker {
                breaker.inspect_error(&err);
            }
            Err(err)
        }
    }
}

/// Run a `BEGIN IMMEDIATE` write transaction on `pool`, automatically inspecting any
/// error from `BEGIN`, body execution, or `COMMIT` against the pool's [`WriteCircuitBreaker`]
/// so runtime `SQLITE_FULL` immediately opens disk-full write protection.
pub async fn run_immediate_tx<T, F>(pool: &Pool<Sqlite>, op: F) -> Result<T, Error>
where
    F: for<'c> FnOnce(
        &'c mut sqlx::Transaction<'_, Sqlite>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, Error>> + Send + 'c>>,
{
    let mut tx = begin_immediate_tx(pool).await?;
    let outcome = match op(&mut tx).await {
        Ok(value) => match tx.commit().await {
            Ok(()) => Ok(value),
            Err(err) => Err(err),
        },
        Err(err) => Err(err),
    };
    if let Err(ref err) = outcome {
        inspect_pool_write_error(pool, err);
    }
    outcome
}

/// Process-wide single-connection write pool (`max_connections(1)`).
///
/// Serializes `BEGIN IMMEDIATE` write transactions in-process so writers never
/// contend on `SQLITE_BUSY` against each other, and guards writes behind a
/// lock-free [`WriteCircuitBreaker`] that trips on `SQLITE_FULL`.
#[derive(Clone, Debug)]
pub struct WritePool {
    pool: Pool<Sqlite>,
    circuit_breaker: Arc<WriteCircuitBreaker>,
}

impl WritePool {
    fn new(pool: Pool<Sqlite>, circuit_breaker: Arc<WriteCircuitBreaker>) -> Self {
        register_pool_circuit_breaker(&pool, &circuit_breaker);
        Self {
            pool,
            circuit_breaker,
        }
    }

    pub fn as_pool(&self) -> &Pool<Sqlite> {
        &self.pool
    }

    pub fn into_inner(self) -> Pool<Sqlite> {
        self.pool
    }

    pub fn circuit_breaker(&self) -> &WriteCircuitBreaker {
        &self.circuit_breaker
    }

    pub fn is_disk_full(&self) -> bool {
        self.circuit_breaker.is_open()
    }

    pub fn reset_disk_full(&self) {
        self.circuit_breaker.reset();
    }

    pub async fn acquire(&self) -> Result<sqlx::pool::PoolConnection<Sqlite>, Error> {
        if self.circuit_breaker.is_open() {
            return Err(Error::Protocol(
                "SQLITE_FULL: database write circuit-breaker is open (disk full)".to_string(),
            ));
        }
        let result = self.pool.acquire().await;
        if let Err(ref err) = result {
            self.circuit_breaker.inspect_error(err);
        }
        result
    }

    /// Start a cancel-safe RAII `BEGIN IMMEDIATE` transaction on this write pool.
    pub async fn begin_immediate(&self) -> Result<sqlx::Transaction<'_, Sqlite>, Error> {
        if self.circuit_breaker.is_open() {
            return Err(Error::Protocol(
                "SQLITE_FULL: database write circuit-breaker is open (disk full)".to_string(),
            ));
        }
        let result = begin_immediate_tx(&self.pool).await;
        if let Err(ref err) = result {
            self.circuit_breaker.inspect_error(err);
        }
        result
    }

    /// Execute a write operation guarded by the `SQLITE_FULL` circuit-breaker.
    pub async fn execute_checked<T, F, Fut>(&self, op: F) -> Result<T, DbError>
    where
        F: FnOnce(Pool<Sqlite>) -> Fut,
        Fut: std::future::Future<Output = Result<T, Error>>,
    {
        self.circuit_breaker.check_write_allowed()?;
        match op(self.pool.clone()).await {
            Ok(value) => Ok(value),
            Err(err) => {
                if self.circuit_breaker.inspect_error(&err) {
                    Err(DbError::DiskFull(err.to_string()))
                } else {
                    Err(DbError::Sqlx(err))
                }
            }
        }
    }

    pub fn from_pool_for_tests(pool: Pool<Sqlite>) -> Self {
        Self::new(pool, Arc::new(WriteCircuitBreaker::new()))
    }
}

/// Concurrent read-only pool (`max_connections(4)`, `.read_only(true)` / `query_only = ON`).
///
/// Any accidental `INSERT` / `UPDATE` / `DELETE` executed on [`ReadPool`] fails
/// immediately with `SQLITE_READONLY`.
#[derive(Clone, Debug)]
pub struct ReadPool(Pool<Sqlite>);

impl ReadPool {
    pub fn as_pool(&self) -> &Pool<Sqlite> {
        &self.0
    }

    pub fn into_inner(self) -> Pool<Sqlite> {
        self.0
    }

    pub async fn acquire(&self) -> Result<sqlx::pool::PoolConnection<Sqlite>, Error> {
        self.0.acquire().await
    }

    pub async fn close(&self) {
        self.0.close().await;
    }

    pub fn from_pool_for_tests(pool: Pool<Sqlite>) -> Self {
        Self(pool)
    }
}

/// Lock-free post-commit visibility fence for writer-only SQLite hooks reading via [`ReadPool`].
///
/// SQLite invokes `update_hook` and `commit_hook` before the WAL commit frame is
/// published to `-shm`. When the writer connection returns to [`WritePool`],
/// SQLx's `after_release` callback advances an [`AtomicU64`] generation counter
/// and broadcasts via [`tokio::sync::watch`], waking all waiting hook tasks
/// without ever acquiring or contending on `WritePool(1)`.
#[derive(Clone)]
pub struct CommitVisibilityFence {
    generation: Arc<AtomicU64>,
    watch_tx: Arc<tokio::sync::watch::Sender<u64>>,
    writer: Arc<std::sync::OnceLock<WritePool>>,
}

impl Default for CommitVisibilityFence {
    fn default() -> Self {
        let (watch_tx, _rx) = tokio::sync::watch::channel(0_u64);
        Self {
            generation: Arc::new(AtomicU64::new(0)),
            watch_tx: Arc::new(watch_tx),
            writer: Arc::new(std::sync::OnceLock::new()),
        }
    }
}

impl CommitVisibilityFence {
    pub fn bind(&self, writer: WritePool) {
        let _ = self.writer.set(writer);
    }

    /// Current monotonically increasing commit-release generation.
    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Publish that the writer connection finished its commit and returned to [`WritePool`].
    ///
    /// Invoked lock-free from `WritePool`'s `after_release` hook.
    pub fn after_release(&self) -> u64 {
        let next = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.watch_tx.send(next);
        next
    }

    /// Wait lock-free until `after_release()` reaches at least `target_generation`.
    pub async fn wait_until_visible(&self, target_generation: u64) {
        let mut rx = self.watch_tx.subscribe();
        if self.generation.load(Ordering::Acquire) >= target_generation {
            return;
        }
        loop {
            if *rx.borrow_and_update() >= target_generation
                || self.generation.load(Ordering::Acquire) >= target_generation
            {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }

    fn is_writer_idle_or_unbound(&self) -> bool {
        match self.writer.get() {
            None => true,
            Some(writer) => {
                let pool = writer.as_pool();
                pool.is_closed() || pool.num_idle() > 0
            }
        }
    }

    /// Lock-free wait until the currently active writer connection releases back
    /// to [`WritePool`] (never acquires `WritePool(1)`).
    pub async fn wait_for_commit(&self) {
        let mut rx = self.watch_tx.subscribe();
        let start_gen = *rx.borrow_and_update();
        if self.is_writer_idle_or_unbound() {
            return;
        }
        loop {
            if self.generation.load(Ordering::Acquire) > start_gen
                || self.is_writer_idle_or_unbound()
            {
                return;
            }
            match tokio::time::timeout(Duration::from_millis(5), rx.changed()).await {
                Ok(Ok(())) => {
                    let seen = *rx.borrow_and_update();
                    if seen > start_gen || self.is_writer_idle_or_unbound() {
                        return;
                    }
                }
                Ok(Err(_)) => return,
                Err(_) => {
                    // Safety wake in case a broken connection was closed instead of released.
                    if self.is_writer_idle_or_unbound() {
                        return;
                    }
                }
            }
        }
    }
}

const SQLITE_JOURNAL_SIZE_LIMIT_BYTES: &str = "16777216"; // 16 MiB
// Memory-mapped I/O accelerates reads on 64-bit Unix, but on Windows NTFS any
// active `MapViewOfFile` handle (including idle `ReadPool` connections) blocks
// `SetEndOfFile` truncation during `VACUUM` and `PRAGMA incremental_vacuum`.
// Explicitly keep `mmap_size = 0` on Windows.
#[cfg(all(target_pointer_width = "64", not(windows)))]
const SQLITE_MMAP_SIZE_BYTES: &str = "268435456"; // 256 MiB
#[cfg(windows)]
const SQLITE_MMAP_SIZE_BYTES: &str = "0";

fn sqlite_write_connect_options(database_path: &Path) -> SqliteConnectOptions {
    // WAL lets readers (git-status polls, conversation detail) run concurrently
    // with the single writer connection (`WritePool(1)`).
    // Use a filesystem path rather than interpolating `sqlite://{native path}`:
    // Windows paths contain `:` and `\`, which URL parsers treat as a host.
    let options = SqliteConnectOptions::new()
        .filename(database_path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(10))
        .pragma("cache_size", "-16000")
        .pragma("temp_store", "MEMORY")
        .pragma("journal_size_limit", SQLITE_JOURNAL_SIZE_LIMIT_BYTES)
        .pragma("wal_autocheckpoint", "1000");
    #[cfg(any(target_pointer_width = "64", windows))]
    let options = options.pragma("mmap_size", SQLITE_MMAP_SIZE_BYTES);
    options
}

fn sqlite_read_connect_options(database_path: &Path) -> SqliteConnectOptions {
    let options = SqliteConnectOptions::new()
        .filename(database_path)
        .read_only(true)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10))
        .pragma("cache_size", "-16000")
        .pragma("temp_store", "MEMORY")
        .pragma("query_only", "ON");
    #[cfg(any(target_pointer_width = "64", windows))]
    let options = options.pragma("mmap_size", SQLITE_MMAP_SIZE_BYTES);
    options
}

type AfterConnectHook = Arc<
    dyn for<'a> Fn(
            &'a mut SqliteConnection,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<(), Error>> + Send + 'a>,
        > + Send
        + Sync,
>;

#[derive(Clone)]
pub struct DBService {
    pub pool: Pool<Sqlite>,
    pub writer: WritePool,
    pub reader: ReadPool,
    commit_fence: CommitVisibilityFence,
    wal_owner: Option<Arc<WalCheckpointOwner>>,
}

impl DBService {
    pub fn writer(&self) -> &WritePool {
        &self.writer
    }

    pub fn reader(&self) -> &ReadPool {
        &self.reader
    }

    pub fn write_pool(&self) -> &Pool<Sqlite> {
        self.writer.as_pool()
    }

    pub fn read_pool(&self) -> &Pool<Sqlite> {
        self.reader.as_pool()
    }

    pub fn pool(&self) -> &Pool<Sqlite> {
        &self.pool
    }

    pub fn commit_fence(&self) -> &CommitVisibilityFence {
        &self.commit_fence
    }

    pub fn write_circuit_breaker(&self) -> &WriteCircuitBreaker {
        self.writer.circuit_breaker()
    }

    /// Spawn a dedicated Orca background WAL checkpoint owner bound to this `DBService`.
    pub fn spawn_wal_owner(&self, db_dir: Option<std::path::PathBuf>) -> WalCheckpointOwner {
        WalCheckpointOwner::spawn(self, db_dir, WalOwnerConfig::default())
    }

    /// Spawn a dedicated Orca background WAL checkpoint owner with explicit configuration.
    pub fn spawn_wal_owner_with_config(
        &self,
        db_dir: Option<std::path::PathBuf>,
        config: WalOwnerConfig,
    ) -> WalCheckpointOwner {
        WalCheckpointOwner::spawn(self, db_dir, config)
    }

    /// Snapshot telemetry from the attached background WAL owner (if file-backed).
    pub fn wal_owner_snapshot(&self) -> Option<WalOwnerSnapshot> {
        self.wal_owner.as_ref().map(|owner| owner.snapshot())
    }

    /// Close the read-only pool so idle reader connections no longer block
    /// `PRAGMA wal_checkpoint(TRUNCATE)` during graceful shutdown.
    pub async fn close_reader(&self) {
        if let Some(owner) = self.wal_owner.as_ref() {
            owner.cancel();
        }
        self.reader.close().await;
    }

    /// Wrap an existing test pool into a `DBService` handle when a unit test constructs
    /// its own isolated SQLite schema.
    pub fn from_pool_for_tests(pool: Pool<Sqlite>) -> Self {
        let writer = WritePool::from_pool_for_tests(pool.clone());
        let commit_fence = CommitVisibilityFence::default();
        commit_fence.bind(writer.clone());
        Self {
            writer,
            reader: ReadPool(pool.clone()),
            pool,
            commit_fence,
            wal_owner: None,
        }
    }

    /// Create an isolated shared-memory `DBService` with full migrations, `PRAGMA foreign_keys = ON`,
    /// `WritePool(1)`, and a `ReadPool(4)` enforcing `query_only = ON` (`SQLITE_READONLY` on writes).
    pub async fn new_in_memory_for_tests() -> Result<DBService, Error> {
        use std::str::FromStr;

        let uri = format!(
            "sqlite:file:dimo_mem_{}?mode=memory&cache=shared",
            uuid::Uuid::new_v4().simple()
        );
        let commit_fence = CommitVisibilityFence::default();
        let fence_for_release = commit_fence.clone();
        let circuit_breaker = Arc::new(WriteCircuitBreaker::new());
        let write_options = SqliteConnectOptions::from_str(&uri)?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10))
            .pragma("cache_size", "-4000")
            .pragma("temp_store", "MEMORY");
        let writer_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .acquire_timeout(Duration::from_secs(30))
            .after_release(move |_conn, _meta| {
                fence_for_release.after_release();
                Box::pin(async { Ok(true) })
            })
            .connect_with(write_options)
            .await?;
        run_migrations(&writer_pool).await?;

        let read_options = SqliteConnectOptions::from_str(&uri)?
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10))
            .pragma("cache_size", "-4000")
            .pragma("temp_store", "MEMORY")
            .pragma("query_only", "ON");
        let reader_pool = SqlitePoolOptions::new()
            .max_connections(4)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(read_options)
            .await?;

        let writer = WritePool::new(writer_pool.clone(), circuit_breaker);
        commit_fence.bind(writer.clone());

        Ok(DBService {
            pool: writer_pool,
            writer,
            reader: ReadPool(reader_pool),
            commit_fence,
            wal_owner: None,
        })
    }

    pub async fn new() -> Result<DBService, Error> {
        Self::new_at(asset_dir()).await
    }

    /// Open the canonical Dimo database beneath an explicit data directory.
    ///
    /// Headless and desktop composition roots use this same initializer so
    /// migrations and SQLite concurrency settings cannot drift by host.
    pub async fn new_at(data_dir: impl AsRef<std::path::Path>) -> Result<DBService, Error> {
        std::fs::create_dir_all(data_dir.as_ref()).map_err(Error::Io)?;
        Self::create_pools(
            data_dir.as_ref(),
            None::<fn(ReadPool, CommitVisibilityFence) -> AfterConnectHook>,
        )
        .await
    }

    /// Open `WritePool(1)` + `ReadPool(4)` at `data_dir` and build the writer-only
    /// `after_connect` hook from the freshly initialized [`ReadPool`] and
    /// [`CommitVisibilityFence`], eliminating any hidden third pool inside update hooks
    /// while ensuring hook queries only run after WAL commits are visible.
    pub async fn new_at_with_reader_hook<MakeHook, F>(
        data_dir: impl AsRef<std::path::Path>,
        make_hook: MakeHook,
    ) -> Result<DBService, Error>
    where
        MakeHook: FnOnce(ReadPool, CommitVisibilityFence) -> F,
        F: for<'a> Fn(
                &'a mut SqliteConnection,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<(), Error>> + Send + 'a>,
            > + Send
            + Sync
            + 'static,
    {
        std::fs::create_dir_all(data_dir.as_ref()).map_err(Error::Io)?;
        Self::create_pools(
            data_dir.as_ref(),
            Some(move |reader, commit_fence| {
                Arc::new(make_hook(reader, commit_fence)) as AfterConnectHook
            }),
        )
        .await
    }

    fn handle_startup_sqlite_error(data_dir: &Path, err: Error) -> Error {
        if is_sqlite_corrupt_error(&err) {
            let reason = err.to_string();
            match quarantine_corrupt_database(data_dir, &reason) {
                Ok(marker) => {
                    tracing::error!(
                        backup_path = ?marker.backup_path,
                        reason = %reason,
                        "SQLite database corruption detected; quarantined broken database safely"
                    );
                    return Error::Protocol(format!(
                        "DIMO_DB_CORRUPT_QUARANTINED: backup={} reason={reason}",
                        marker.backup_path.as_deref().unwrap_or("none")
                    ));
                }
                Err(io_err) => {
                    tracing::error!(
                        %io_err,
                        reason = %reason,
                        "Failed to quarantine corrupt SQLite database"
                    );
                }
            }
        } else if is_sqlite_full_error(&err) {
            let reason = err.to_string();
            let _ = write_disk_full_marker(data_dir, &reason);
            tracing::error!(
                reason = %reason,
                "SQLite disk full (SQLITE_FULL) detected during database startup"
            );
        }
        err
    }

    async fn create_pools<MakeHook>(
        data_dir: &Path,
        make_hook: Option<MakeHook>,
    ) -> Result<DBService, Error>
    where
        MakeHook: FnOnce(ReadPool, CommitVisibilityFence) -> AfterConnectHook,
    {
        let db_path = data_dir.join("db.sqlite");
        let write_options = sqlite_write_connect_options(&db_path);
        let read_options = sqlite_read_connect_options(&db_path);

        // Run migrations on an unhooked single connection first so `db.sqlite` exists
        // in WAL mode with the latest schema before opening `ReadPool(.read_only(true))`
        // or attaching update hooks to `WritePool`.
        let migration_pool = match SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(write_options.clone())
            .await
        {
            Ok(pool) => pool,
            Err(err) => return Err(Self::handle_startup_sqlite_error(data_dir, err)),
        };

        // Fast O(schema) validation before migrations to catch SQLITE_NOTADB / header corruption.
        if let Err(err) = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sqlite_master")
            .fetch_one(&migration_pool)
            .await
        {
            migration_pool.close().await;
            return Err(Self::handle_startup_sqlite_error(data_dir, err));
        }

        if let Err(err) = run_migrations(&migration_pool).await {
            migration_pool.close().await;
            return Err(Self::handle_startup_sqlite_error(data_dir, err));
        }
        migration_pool.close().await;

        let reader_pool = SqlitePoolOptions::new()
            .max_connections(4)
            .min_connections(1)
            .idle_timeout(Duration::from_secs(30))
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(read_options)
            .await?;
        let reader = ReadPool(reader_pool);
        let commit_fence = CommitVisibilityFence::default();
        let fence_for_release = commit_fence.clone();
        let circuit_breaker = Arc::new(WriteCircuitBreaker::new());

        let mut writer_builder = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(Duration::from_secs(30))
            .acquire_timeout(Duration::from_secs(30))
            .after_release(move |_conn, _meta| {
                fence_for_release.after_release();
                Box::pin(async { Ok(true) })
            });

        if let Some(make_hook) = make_hook {
            let hook = make_hook(reader.clone(), commit_fence.clone());
            writer_builder = writer_builder.after_connect(move |conn, _meta| {
                let hook = hook.clone();
                Box::pin(async move {
                    hook(conn).await?;
                    Ok(())
                })
            });
        }

        let writer_pool = writer_builder.connect_with(write_options).await?;
        let writer = WritePool::new(writer_pool.clone(), circuit_breaker);
        commit_fence.bind(writer.clone());

        let mut service = DBService {
            pool: writer_pool,
            writer,
            reader,
            commit_fence,
            wal_owner: None,
        };
        let owner = service.spawn_wal_owner(Some(data_dir.to_path_buf()));
        service.wal_owner = Some(Arc::new(owner));

        Ok(service)
    }
}
