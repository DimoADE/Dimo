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

    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('artifact_revisions') ORDER BY cid")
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

    let fk_violations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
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

    let db = super::DBService::new_at(temp.path())
        .await
        .expect("DBService::new_at must recover corrupt conversation_fts before 20261115000000");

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

#[tokio::test]
async fn commit_fence_does_not_reuse_an_unobserved_writer_release() {
    use std::{future::ready, sync::mpsc};

    use tokio::sync::oneshot;

    let dir = tempfile::tempdir().unwrap();
    let db = super::DBService::new_at(dir.path()).await.unwrap();
    let fence = db.commit_fence();

    // Advance the generation while no watch receiver exists.
    let mut conn = db.write_pool().acquire().await.unwrap();
    sqlx::query("CREATE TABLE fence_probe (id INTEGER PRIMARY KEY)")
        .execute(&mut *conn)
        .await
        .unwrap();
    conn.return_to_pool().await;

    let mut conn = db.write_pool().acquire().await.unwrap();
    let before = fence.current_generation();
    let (entered_tx, entered_rx) = oneshot::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let mut entered_tx = Some(entered_tx);

    conn.lock_handle().await.unwrap().set_commit_hook(move || {
        if let Some(tx) = entered_tx.take() {
            let _ = tx.send(());
            return resume_rx.recv().is_ok();
        }
        true
    });

    let writer = tokio::spawn(async move {
        sqlx::query_scalar::<_, i64>("INSERT INTO fence_probe (id) VALUES (1) RETURNING id")
            .fetch_one(&mut *conn)
            .await
            .unwrap()
    });

    entered_rx.await.unwrap();

    let mut wait = std::pin::pin!(fence.wait_for_commit());
    let returned_early = tokio::select! {
        biased;
        () = &mut wait => true,
        () = ready(()) => false,
    };
    let during = fence.current_generation();

    // Always unblock SQLite before making assertions.
    resume_tx.send(()).unwrap();
    assert_eq!(writer.await.unwrap(), 1);
    assert_eq!(during, before);
    assert!(
        !returned_early,
        "fence accepted a previous release while SQLite was still committing"
    );

    wait.await;

    let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM fence_probe WHERE id = 1")
        .fetch_one(db.read_pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}
