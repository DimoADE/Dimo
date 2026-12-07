//! SQLite repository backing Host agent catalog, management, and native/Pi queries.

use std::path::Path;

use serde_json::Value;
use sqlx::{
    FromRow, Row,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use thiserror::Error;

use crate::DbPool;

/// Row returned from `agent_diagnostic` for Host management diagnostics.
#[derive(Debug, Clone, FromRow)]
pub struct AgentDiagnosticRow {
    pub id: String,
    pub operation_kind: String,
    pub severity: String,
    pub message: String,
    pub redacted_output: Option<String>,
    pub created_at: String,
    pub read_at: Option<String>,
}

/// Installed component record joined from `agent_installation` and `agent_install_component`.
#[derive(Debug, Clone, FromRow)]
pub struct InstalledComponentRow {
    pub component_kind: String,
    pub absolute_path: String,
    pub version: String,
    pub ownership: String,
}

/// Probe lifecycle and authentication columns from `agent_probe`.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct AgentProbeAuthStateRow {
    pub lifecycle: String,
    pub authentication: String,
    pub authentication_required: bool,
}

/// Provider row read from an external CC Switch SQLite database.
#[derive(Debug, Clone)]
pub struct CcSwitchProviderRow {
    pub id: String,
    pub name: String,
    pub settings_config: Value,
    pub meta: Value,
}

/// Error returned while reading an external CC Switch SQLite database.
#[derive(Debug, Error)]
pub enum CcSwitchReadError {
    #[error("failed to open CC Switch database: {0}")]
    Open(#[source] sqlx::Error),
    #[error("failed to query CC Switch providers: {0}")]
    Query(#[source] sqlx::Error),
}

// ---------------------------------------------------------------------------
// Agent settings & environment (`agent_setting`)
// ---------------------------------------------------------------------------

/// List non-null `env_json` documents from `agent_setting`, optionally filtered by `agent_type`.
pub async fn list_agent_env_documents(
    pool: &DbPool,
    agent_type: Option<&str>,
) -> Result<Vec<String>, sqlx::Error> {
    let documents = if let Some(agent_type) = agent_type {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT env_json FROM agent_setting WHERE agent_type = ?",
        )
        .bind(agent_type)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT env_json FROM agent_setting WHERE env_json IS NOT NULL",
        )
        .fetch_all(pool)
        .await?
    };
    Ok(documents.into_iter().flatten().collect())
}

/// Read the raw `env_json` document for a specific `agent_type`, if present and non-null.
pub async fn find_agent_env_json(
    pool: &DbPool,
    agent_type: &str,
) -> Result<Option<String>, sqlx::Error> {
    let raw = sqlx::query_scalar::<_, Option<String>>(
        "SELECT env_json FROM agent_setting WHERE agent_type = ?",
    )
    .bind(agent_type)
    .fetch_optional(pool)
    .await?;
    Ok(raw.flatten())
}

/// Insert or update `env_json` for a specific `agent_type`.
pub async fn upsert_agent_env_json(
    pool: &DbPool,
    agent_type: &str,
    env_json: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO agent_setting (agent_type, env_json)
           VALUES (?, ?)
           ON CONFLICT(agent_type) DO UPDATE SET env_json = excluded.env_json"#,
    )
    .bind(agent_type)
    .bind(env_json)
    .execute(pool)
    .await?;
    Ok(())
}

/// Ensure a row exists in `agent_setting` and update `env_json` and `updated_at`.
/// Returns the number of rows affected by the update.
pub async fn update_agent_env_json_with_timestamp(
    pool: &DbPool,
    agent_type: &str,
    env_json: &str,
) -> Result<u64, sqlx::Error> {
    crate::models::agent_setting::AgentSetting::ensure_row(pool, agent_type).await?;
    let result = sqlx::query(
        "UPDATE agent_setting SET env_json = ?, updated_at = CURRENT_TIMESTAMP WHERE agent_type = ?",
    )
    .bind(env_json)
    .bind(agent_type)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

// ---------------------------------------------------------------------------
// Agent membership, installation, and capability catalog
// ---------------------------------------------------------------------------

/// Check whether an `agent_membership` row exists for `agent_id`.
pub async fn agent_membership_exists(pool: &DbPool, agent_id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM agent_membership WHERE agent_id = ?)",
    )
    .bind(agent_id)
    .fetch_one(pool)
    .await
}

/// Check whether `agent_id` is enabled, not retired, and has an active installation lock.
pub async fn is_installed_enabled_agent(
    pool: &DbPool,
    agent_id: &str,
) -> Result<bool, sqlx::Error> {
    let count = sqlx::query_scalar::<_, i64>(
        r#"SELECT COUNT(*)
           FROM agent_membership membership
           JOIN agent_installation installation
             ON installation.agent_id = membership.agent_id
           WHERE membership.agent_id = ?
             AND membership.enabled = 1
             AND membership.retired = 0
             AND installation.current_lock_id IS NOT NULL"#,
    )
    .bind(agent_id)
    .fetch_one(pool)
    .await?;
    Ok(count > 0)
}

/// Fetch all `controls_json` documents from `agent_capability_catalog`.
pub async fn list_capability_catalog_controls(pool: &DbPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar::<_, String>("SELECT controls_json FROM agent_capability_catalog")
        .fetch_all(pool)
        .await
}

/// List all installed components for `agent_id`'s current lock, ordered by `component_kind`.
pub async fn list_installed_components(
    pool: &DbPool,
    agent_id: &str,
) -> Result<Vec<InstalledComponentRow>, sqlx::Error> {
    sqlx::query_as::<_, InstalledComponentRow>(
        r#"SELECT component.component_kind, component.absolute_path,
                  component.version, component.ownership
           FROM agent_installation installation
           JOIN agent_install_component component
             ON component.lock_id = installation.current_lock_id
           WHERE installation.agent_id = ?
           ORDER BY component.component_kind"#,
    )
    .bind(agent_id)
    .fetch_all(pool)
    .await
}

/// List installed component absolute paths for `agent_id`, prioritizing `agent_runtime` first.
pub async fn list_installed_component_paths_prioritizing_runtime(
    pool: &DbPool,
    agent_id: &str,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        r#"SELECT component.absolute_path
           FROM agent_installation installation
           JOIN agent_install_component component
             ON component.lock_id = installation.current_lock_id
           WHERE installation.agent_id = ?
           ORDER BY CASE component.component_kind WHEN 'agent_runtime' THEN 0 ELSE 1 END"#,
    )
    .bind(agent_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Agent probe & diagnostics
// ---------------------------------------------------------------------------

/// Read the recorded `authentication` value from `agent_probe` for `agent_id`.
pub async fn find_recorded_authentication(
    pool: &DbPool,
    agent_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, String>("SELECT authentication FROM agent_probe WHERE agent_id = ?")
        .bind(agent_id)
        .fetch_optional(pool)
        .await
}

/// Read the lifecycle and authentication state from `agent_probe` for `agent_id`.
pub async fn find_agent_probe_auth_state(
    pool: &DbPool,
    agent_id: &str,
) -> Result<Option<AgentProbeAuthStateRow>, sqlx::Error> {
    sqlx::query_as::<_, AgentProbeAuthStateRow>(
        "SELECT lifecycle, authentication, authentication_required FROM agent_probe WHERE agent_id = ?",
    )
    .bind(agent_id)
    .fetch_optional(pool)
    .await
}

/// List recent diagnostic entries for `agent_id`, newest first.
pub async fn list_agent_diagnostics(
    pool: &DbPool,
    agent_id: &str,
    limit: i64,
) -> Result<Vec<AgentDiagnosticRow>, sqlx::Error> {
    sqlx::query_as::<_, AgentDiagnosticRow>(
        r#"SELECT id, operation_kind, severity, message, redacted_output, created_at, read_at
           FROM agent_diagnostic
           WHERE agent_id = ?
           ORDER BY created_at DESC, id DESC
           LIMIT ?"#,
    )
    .bind(agent_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Mark all unread diagnostic rows for `agent_id` as read.
pub async fn mark_agent_diagnostics_read(pool: &DbPool, agent_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"UPDATE agent_diagnostic
           SET read_at = COALESCE(read_at, CURRENT_TIMESTAMP)
           WHERE agent_id = ? AND read_at IS NULL"#,
    )
    .bind(agent_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Delete all diagnostic rows for `agent_id`.
pub async fn clear_agent_diagnostics(pool: &DbPool, agent_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM agent_diagnostic WHERE agent_id = ?")
        .bind(agent_id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// External SQLite import reader (CC Switch)
// ---------------------------------------------------------------------------

/// Read provider rows for `app_type` from a read-only external CC Switch SQLite database.
pub async fn read_cc_switch_providers(
    path: &Path,
    app_type: &str,
) -> Result<Vec<CcSwitchProviderRow>, CcSwitchReadError> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .read_only(true);
    let pool = sqlx::SqlitePool::connect_with(options)
        .await
        .map_err(CcSwitchReadError::Open)?;
    let result = sqlx::query(
        "SELECT id, name, settings_config, meta FROM providers WHERE app_type = ?1 ORDER BY name, id",
    )
    .bind(app_type)
    .fetch_all(&pool)
    .await;
    pool.close().await;
    let rows = result.map_err(CcSwitchReadError::Query)?;
    let mut providers = Vec::with_capacity(rows.len());
    for row in rows {
        let settings_config = parse_json_object(row.try_get::<String, _>("settings_config").ok());
        let meta = parse_json_object(row.try_get::<String, _>("meta").ok());
        providers.push(CcSwitchProviderRow {
            id: row.try_get::<String, _>("id").unwrap_or_default(),
            name: row.try_get::<String, _>("name").unwrap_or_default(),
            settings_config,
            meta,
        });
    }
    Ok(providers)
}

fn parse_json_object(raw: Option<String>) -> Value {
    raw.and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Object(Default::default()))
}

// ---------------------------------------------------------------------------
// In-memory test fixture pools (for Host unit tests without direct sqlx usage)
// ---------------------------------------------------------------------------

/// Create a minimal in-memory SQLite pool seeded with `agent_installation` and `agent_probe` rows.
pub async fn create_test_agent_probe_pool(
    agent_id: &str,
    lifecycle: &str,
    authentication: &str,
    authentication_required: i64,
) -> Result<DbPool, sqlx::Error> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(":memory:")
        .await?;
    sqlx::raw_sql(
        r#"CREATE TABLE agent_installation (
             agent_id TEXT PRIMARY KEY,
             lifecycle TEXT NOT NULL,
             current_lock_id TEXT
           );
           CREATE TABLE agent_probe (
             agent_id TEXT PRIMARY KEY,
             lifecycle TEXT NOT NULL,
             authentication TEXT NOT NULL,
             detail_json TEXT NOT NULL,
             probed_at TEXT NOT NULL,
             runtime_available INTEGER NOT NULL DEFAULT 0,
             acp_handshake INTEGER NOT NULL DEFAULT 0,
             authentication_required INTEGER NOT NULL DEFAULT 0,
             observation_generation INTEGER NOT NULL DEFAULT 0
           );
           CREATE TABLE agent_setting (
             agent_type TEXT PRIMARY KEY,
             env_json TEXT
           );
           CREATE TABLE agent_capability_catalog (
             agent_type TEXT NOT NULL,
             fingerprint TEXT NOT NULL,
             generation INTEGER NOT NULL,
             controls_json TEXT NOT NULL,
             retrieved_at TEXT NOT NULL,
             refresh_error_code TEXT,
             PRIMARY KEY (agent_type, fingerprint)
           );"#,
    )
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO agent_installation VALUES (?, ?, 'lock-1')")
        .bind(agent_id)
        .bind(lifecycle)
        .execute(&pool)
        .await?;
    sqlx::query(
        r#"INSERT INTO agent_probe
           VALUES (?, ?, ?, '{}', '2026-08-01T00:00:00Z', 1, 1, ?, 1)"#,
    )
    .bind(agent_id)
    .bind(lifecycle)
    .bind(authentication)
    .bind(authentication_required)
    .execute(&pool)
    .await?;
    Ok(pool)
}

/// Create a minimal in-memory SQLite pool seeded with `agent_installation` and `agent_install_component` rows.
pub async fn create_test_agent_lock_pool(
    agent_id: &str,
    components: &[(&str, &Path)],
) -> Result<DbPool, sqlx::Error> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(":memory:")
        .await?;
    sqlx::query(
        "CREATE TABLE agent_installation (agent_id TEXT PRIMARY KEY, current_lock_id TEXT)",
    )
    .execute(&pool)
    .await?;
    sqlx::query(
        "CREATE TABLE agent_install_component (
             lock_id TEXT NOT NULL,
             component_kind TEXT NOT NULL,
             absolute_path TEXT NOT NULL
           )",
    )
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO agent_installation VALUES (?, 'lock-1')")
        .bind(agent_id)
        .execute(&pool)
        .await?;
    for (kind, path) in components {
        sqlx::query("INSERT INTO agent_install_component VALUES ('lock-1', ?, ?)")
            .bind(*kind)
            .bind(path.display().to_string())
            .execute(&pool)
            .await?;
    }
    Ok(pool)
}

/// Create a minimal in-memory SQLite pool seeded with an `agent_setting` row.
pub async fn create_test_agent_setting_pool(
    agent_type: &str,
    env_json: &str,
) -> Result<DbPool, sqlx::Error> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::query(
        r#"CREATE TABLE agent_setting (
            agent_type TEXT PRIMARY KEY,
            env_json TEXT,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )"#,
    )
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO agent_setting (agent_type, env_json) VALUES (?, ?)")
        .bind(agent_type)
        .bind(env_json)
        .execute(&pool)
        .await?;
    Ok(pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn agent_setting_and_probe_helpers_round_trip() {
        let pool = create_test_agent_setting_pool("pi", r#"{"A":"1"}"#)
            .await
            .expect("setting pool");
        assert_eq!(
            find_agent_env_json(&pool, "pi").await.expect("find"),
            Some(r#"{"A":"1"}"#.to_string())
        );
        assert_eq!(
            list_agent_env_documents(&pool, Some("pi"))
                .await
                .expect("list filtered"),
            vec![r#"{"A":"1"}"#.to_string()]
        );
        assert_eq!(
            list_agent_env_documents(&pool, None)
                .await
                .expect("list all"),
            vec![r#"{"A":"1"}"#.to_string()]
        );

        let updated = update_agent_env_json_with_timestamp(&pool, "pi", r#"{"A":"2"}"#)
            .await
            .expect("update with timestamp");
        assert_eq!(updated, 1);
        assert_eq!(
            find_agent_env_json(&pool, "pi").await.expect("find"),
            Some(r#"{"A":"2"}"#.to_string())
        );

        upsert_agent_env_json(&pool, "codex", r#"{"CODEX_HOME":"/tmp"}"#)
            .await
            .expect("upsert");
        assert_eq!(
            find_agent_env_json(&pool, "codex")
                .await
                .expect("find codex"),
            Some(r#"{"CODEX_HOME":"/tmp"}"#.to_string())
        );

        let probe_pool =
            create_test_agent_probe_pool("claude_code", "needs_auth", "not_logged_in", 1)
                .await
                .expect("probe pool");
        assert_eq!(
            find_recorded_authentication(&probe_pool, "claude_code")
                .await
                .expect("recorded auth"),
            Some("not_logged_in".to_string())
        );
        assert_eq!(
            find_agent_probe_auth_state(&probe_pool, "claude_code")
                .await
                .expect("probe state"),
            Some(AgentProbeAuthStateRow {
                lifecycle: "needs_auth".to_string(),
                authentication: "not_logged_in".to_string(),
                authentication_required: true,
            })
        );
    }

    #[tokio::test]
    async fn lock_pool_prioritizes_agent_runtime_first() {
        let acp = Path::new("/opt/agent-acp");
        let runtime = Path::new("/opt/agent-cli");
        let pool = create_test_agent_lock_pool(
            "codex",
            &[("acp_adapter", acp), ("agent_runtime", runtime)],
        )
        .await
        .expect("lock pool");
        let paths = list_installed_component_paths_prioritizing_runtime(&pool, "codex")
            .await
            .expect("paths");
        assert_eq!(
            paths,
            vec![runtime.display().to_string(), acp.display().to_string()]
        );
    }

    #[tokio::test]
    async fn read_cc_switch_providers_reads_external_sqlite_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("cc-switch.db");
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let pool = sqlx::SqlitePool::connect_with(options).await.expect("open");
        sqlx::query(
            "CREATE TABLE providers (id TEXT, app_type TEXT, name TEXT, settings_config TEXT, meta TEXT)",
        )
        .execute(&pool)
        .await
        .expect("create table");
        sqlx::query("INSERT INTO providers VALUES ('p1', 'claude', 'Alpha', '{\"env\":{\"ANTHROPIC_BASE_URL\":\"https://a.test\"}}', '{}')")
            .execute(&pool)
            .await
            .expect("insert");
        pool.close().await;

        let rows = read_cc_switch_providers(&db_path, "claude")
            .await
            .expect("read cc switch");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "p1");
        assert_eq!(rows[0].name, "Alpha");
        assert_eq!(
            rows[0].settings_config["env"]["ANTHROPIC_BASE_URL"],
            "https://a.test"
        );
    }
}
