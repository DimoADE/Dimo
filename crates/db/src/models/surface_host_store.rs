//! SQLite repository backing Host surface, artifact, and agent management operation queries.

use std::collections::HashMap;

use api_types::AgentId;
use sqlx::sqlite::SqlitePoolOptions;
use uuid::Uuid;

use crate::{
    DBService, DbPool,
    models::{
        agent_management::{
            AgentManagementRepositoryError, AgentMembershipRepository, InstallationOperationRecord,
            InstallationOperationRepository, NewInstallationOperation, RegistrySnapshotRepository,
            SessionDefaultRecord, SessionDefaultRepository,
        },
        conversation::DbConversationSummary,
        conversation_turn::{ConversationTurnRecord, CreateConversationTurn},
        session::{CreateSession, Session, SessionError},
        workspace::Workspace,
        workspace_repo::{RepoWithTargetBranch, WorkspaceRepo},
    },
};

/// Rollback-relevant fields from `agent_installation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInstallationRollbackState {
    pub active_operation: Option<String>,
    pub current_lock_id: Option<String>,
    pub rollback_lock_id: Option<String>,
}

/// Active operation markers from `agent_installation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInstallationActiveOperation {
    pub active_operation: Option<String>,
    pub active_operation_id: Option<String>,
}

/// Persisted lifecycle and active-operation snapshot from `agent_installation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInstallationStatusSnapshot {
    pub lifecycle: String,
    pub active_operation: Option<String>,
    pub active_operation_id: Option<String>,
}

/// Typed SQLite repository for Host surface, local history import, and agent management queries.
#[derive(Clone, Debug)]
pub struct SurfaceHostStore {
    pool: DbPool,
}

impl SurfaceHostStore {
    /// Construct a store backed by the canonical writer pool of `db`.
    pub fn new(db: &DBService) -> Self {
        Self {
            pool: db.writer().as_pool().clone(),
        }
    }

    /// Construct a store directly from a SQLite pool handle.
    pub fn from_pool(pool: &DbPool) -> Self {
        Self { pool: pool.clone() }
    }

    /// Borrow the underlying SQLite pool for upper-crate services that still accept `&DbPool`.
    pub fn pool(&self) -> &DbPool {
        &self.pool
    }

    /// Clone the underlying SQLite pool for upper-crate services that own a `DbPool`.
    pub fn cloned_pool(&self) -> DbPool {
        self.pool.clone()
    }

    /// Build a `RegistrySnapshotRepository` backed by this store's pool.
    pub fn registry_snapshot_repository(&self) -> RegistrySnapshotRepository {
        RegistrySnapshotRepository::new(self.pool.clone())
    }

    // ── Agent Session Defaults ──────────────────────────────────────────────

    pub async fn list_session_defaults(
        &self,
        agent_id: &AgentId,
    ) -> Result<Vec<SessionDefaultRecord>, AgentManagementRepositoryError> {
        SessionDefaultRepository::new(self.pool.clone())
            .list_for_agent(agent_id)
            .await
    }

    pub async fn replace_session_defaults(
        &self,
        agent_id: &AgentId,
        defaults: &[SessionDefaultRecord],
    ) -> Result<(), AgentManagementRepositoryError> {
        SessionDefaultRepository::new(self.pool.clone())
            .replace_for_agent(agent_id, defaults)
            .await
    }

    // ── Agent Settings & Membership ─────────────────────────────────────────

    pub async fn load_agent_configured_env(
        &self,
        agent_id: &str,
    ) -> Result<HashMap<String, String>, sqlx::Error> {
        let raw = sqlx::query_scalar::<_, Option<String>>(
            "SELECT env_json FROM agent_setting WHERE agent_type = ?",
        )
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await?
        .flatten();
        Ok(raw
            .and_then(|json| serde_json::from_str::<HashMap<String, String>>(&json).ok())
            .unwrap_or_default())
    }

    pub async fn reorder_agent_memberships(
        &self,
        order: &[AgentId],
    ) -> Result<(), AgentManagementRepositoryError> {
        AgentMembershipRepository::new(self.pool.clone())
            .reorder(order)
            .await
    }

    pub async fn delete_non_builtin_agent_membership(
        &self,
        agent_id: &str,
    ) -> Result<u64, sqlx::Error> {
        let result =
            sqlx::query("DELETE FROM agent_membership WHERE agent_id = ? AND built_in = 0")
                .bind(agent_id)
                .execute(&self.pool)
                .await?;
        Ok(result.rows_affected())
    }

    // ── Agent Installation Operations & Lifecycle ───────────────────────────

    pub async fn enqueue_installation_operation(
        &self,
        operation: NewInstallationOperation,
    ) -> Result<InstallationOperationRecord, AgentManagementRepositoryError> {
        InstallationOperationRepository::new(self.pool.clone())
            .enqueue(operation)
            .await
    }

    pub async fn mark_installation_operation_running(
        &self,
        id: Uuid,
        host_instance_id: &str,
    ) -> Result<(), AgentManagementRepositoryError> {
        InstallationOperationRepository::new(self.pool.clone())
            .mark_running(id, host_instance_id)
            .await
    }

    pub async fn find_installation_operation(
        &self,
        id: Uuid,
    ) -> Result<Option<InstallationOperationRecord>, AgentManagementRepositoryError> {
        InstallationOperationRepository::new(self.pool.clone())
            .find(id)
            .await
    }

    pub async fn find_active_installation_operation(
        &self,
        agent_id: &AgentId,
    ) -> Result<Option<InstallationOperationRecord>, AgentManagementRepositoryError> {
        InstallationOperationRepository::new(self.pool.clone())
            .active_for_agent(agent_id)
            .await
    }

    pub async fn finish_installation_operation(
        &self,
        id: Uuid,
        status: &str,
    ) -> Result<(), AgentManagementRepositoryError> {
        InstallationOperationRepository::new(self.pool.clone())
            .finish(id, status)
            .await
    }

    pub async fn recover_interrupted_operations(
        &self,
        current_host_instance_id: &str,
    ) -> Result<Vec<Uuid>, AgentManagementRepositoryError> {
        InstallationOperationRepository::new(self.pool.clone())
            .recover_interrupted(current_host_instance_id)
            .await
    }

    pub async fn list_install_component_paths(
        &self,
        agent_id: &str,
    ) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar::<_, String>(
            r#"SELECT absolute_path FROM agent_install_component
               WHERE lock_id IN (
                 SELECT id FROM agent_install_lock WHERE agent_id = ?
               )"#,
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_acp_adapter_component_paths(
        &self,
        agent_id: &str,
    ) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar::<_, String>(
            r#"SELECT component.absolute_path
               FROM agent_install_component component
               JOIN agent_install_lock lock ON lock.id = component.lock_id
               WHERE lock.agent_id = ?
                 AND component.component_kind = 'acp_adapter'"#,
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_active_installation_operation_kind(
        &self,
        agent_id: &str,
    ) -> Result<Option<String>, sqlx::Error> {
        Ok(sqlx::query_scalar::<_, Option<String>>(
            "SELECT active_operation FROM agent_installation WHERE agent_id = ?",
        )
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await?
        .flatten())
    }

    pub async fn find_installation_active_operation(
        &self,
        agent_id: &str,
    ) -> Result<Option<AgentInstallationActiveOperation>, sqlx::Error> {
        let row = sqlx::query_as::<_, (Option<String>, Option<String>)>(
            r#"SELECT active_operation, active_operation_id
               FROM agent_installation
               WHERE agent_id = ?"#,
        )
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(
            |(active_operation, active_operation_id)| AgentInstallationActiveOperation {
                active_operation,
                active_operation_id,
            },
        ))
    }

    pub async fn find_installation_rollback_state(
        &self,
        agent_id: &str,
    ) -> Result<Option<AgentInstallationRollbackState>, sqlx::Error> {
        let row = sqlx::query_as::<_, (Option<String>, Option<String>, Option<String>)>(
            r#"SELECT active_operation, current_lock_id, rollback_lock_id
               FROM agent_installation
               WHERE agent_id = ?"#,
        )
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(
            row.map(|(active_operation, current_lock_id, rollback_lock_id)| {
                AgentInstallationRollbackState {
                    active_operation,
                    current_lock_id,
                    rollback_lock_id,
                }
            }),
        )
    }

    pub async fn find_installation_status_snapshot(
        &self,
        agent_id: &str,
    ) -> Result<Option<AgentInstallationStatusSnapshot>, sqlx::Error> {
        let row = sqlx::query_as::<_, (String, Option<String>, Option<String>)>(
            r#"SELECT lifecycle, active_operation, active_operation_id
               FROM agent_installation
               WHERE agent_id = ?"#,
        )
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(
            row.map(|(lifecycle, active_operation, active_operation_id)| {
                AgentInstallationStatusSnapshot {
                    lifecycle,
                    active_operation,
                    active_operation_id,
                }
            }),
        )
    }

    pub async fn complete_installation_operation_succeeded(
        &self,
        agent_id: &str,
        operation_id: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"UPDATE agent_installation
               SET lifecycle = CASE
                     WHEN lifecycle IN ('queued', 'installing', 'updating', 'repairing')
                       THEN CASE WHEN current_lock_id IS NULL THEN 'uninstalled' ELSE 'ready' END
                     ELSE lifecycle
                   END,
                   active_operation = NULL,
                   active_operation_id = NULL,
                   updated_at = CURRENT_TIMESTAMP
               WHERE agent_id = ? AND active_operation_id = ?"#,
        )
        .bind(agent_id)
        .bind(operation_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn complete_installation_operation_failed(
        &self,
        agent_id: &str,
        operation_id: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"UPDATE agent_installation
               SET lifecycle = 'needs_repair',
                   active_operation = NULL,
                   active_operation_id = NULL,
                   updated_at = CURRENT_TIMESTAMP
               WHERE agent_id = ? AND active_operation_id = ?"#,
        )
        .bind(agent_id)
        .bind(operation_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn clear_cancelled_installation_operation(
        &self,
        agent_id: &str,
        operation_id: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"UPDATE agent_installation
               SET lifecycle = CASE
                     WHEN current_lock_id IS NULL THEN 'uninstalled'
                     ELSE 'ready'
                   END,
                   active_operation = NULL,
                   active_operation_id = NULL,
                   updated_at = CURRENT_TIMESTAMP
               WHERE agent_id = ? AND active_operation_id = ?"#,
        )
        .bind(agent_id)
        .bind(operation_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn clear_stale_installation_operation(
        &self,
        agent_id: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"UPDATE agent_installation
               SET lifecycle = CASE
                     WHEN current_lock_id IS NULL THEN 'uninstalled'
                     ELSE 'ready'
                   END,
                   active_operation = NULL,
                   active_operation_id = NULL,
                   updated_at = CURRENT_TIMESTAMP
               WHERE agent_id = ?"#,
        )
        .bind(agent_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn swap_installation_rollback_lock(
        &self,
        agent_id: &str,
    ) -> Result<u64, sqlx::Error> {
        let result = sqlx::query(
            r#"UPDATE agent_installation
               SET current_lock_id = rollback_lock_id,
                   rollback_lock_id = current_lock_id,
                   lifecycle = 'ready',
                   updated_at = CURRENT_TIMESTAMP
               WHERE agent_id = ? AND rollback_lock_id IS NOT NULL"#,
        )
        .bind(agent_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn clear_uninstalled_agent_state(
        &self,
        agent_id: &str,
        clear_data: bool,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE agent_membership SET enabled = 0, updated_at = CURRENT_TIMESTAMP WHERE agent_id = ?",
        )
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            r#"UPDATE agent_installation
               SET current_lock_id = NULL,
                   rollback_lock_id = NULL,
                   lifecycle = 'uninstalled',
                   active_operation = NULL,
                   active_operation_id = NULL,
                   updated_at = CURRENT_TIMESTAMP
               WHERE agent_id = ?"#,
        )
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            r#"DELETE FROM agent_install_component
               WHERE lock_id IN (SELECT id FROM agent_install_lock WHERE agent_id = ?)"#,
        )
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM agent_install_lock WHERE agent_id = ?")
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM agent_installation WHERE agent_id = ?")
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM agent_probe WHERE agent_id = ?")
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM agent_capability_catalog WHERE agent_type = ?")
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;
        if clear_data {
            sqlx::query("DELETE FROM agent_session_default WHERE agent_id = ?")
                .bind(agent_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM agent_diagnostic WHERE agent_id = ?")
                .bind(agent_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM agent_config_binding WHERE agent_id = ?")
                .bind(agent_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM agent_install_operation WHERE agent_id = ?")
                .bind(agent_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                r#"UPDATE agent_setting
                   SET enabled = 0,
                       installed_version = NULL,
                       env_json = NULL,
                       config_json = NULL,
                       auto_approve_mode = 'off',
                       runtime_cli_path = NULL,
                       runtime_cli_version = NULL,
                       runtime_cli_revision = NULL,
                       runtime_acp_path = NULL,
                       runtime_acp_version = NULL,
                       runtime_acp_revision = NULL,
                       updated_at = datetime('now')
                   WHERE agent_type = ?"#,
            )
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                r#"UPDATE agent_setting
                   SET enabled = 0,
                       installed_version = NULL,
                       runtime_acp_path = NULL,
                       runtime_acp_version = NULL,
                       runtime_acp_revision = NULL,
                       updated_at = datetime('now')
                   WHERE agent_type = ?"#,
            )
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    // ── Workspace, Session & Imported History Persistence ───────────────────

    pub async fn find_workspace_by_id(&self, id: Uuid) -> Result<Option<Workspace>, sqlx::Error> {
        Workspace::find_by_id(&self.pool, id).await
    }

    pub async fn find_repos_with_target_branch_for_workspace(
        &self,
        workspace_id: Uuid,
    ) -> Result<Vec<RepoWithTargetBranch>, sqlx::Error> {
        WorkspaceRepo::find_repos_with_target_branch_for_workspace(&self.pool, workspace_id).await
    }

    pub async fn find_conversation_by_external_id(
        &self,
        external_session_id: &str,
        agent_id: &AgentId,
    ) -> Result<Option<DbConversationSummary>, sqlx::Error> {
        DbConversationSummary::find_by_external_id(&self.pool, external_session_id, agent_id).await
    }

    pub async fn bind_conversation_external_id(
        &self,
        conversation_id: Uuid,
        external_session_id: &str,
        agent_id: &AgentId,
    ) -> Result<(), sqlx::Error> {
        DbConversationSummary::bind_external_id(
            &self.pool,
            conversation_id,
            external_session_id,
            agent_id,
        )
        .await
    }

    pub async fn create_session(
        &self,
        data: &CreateSession,
        id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Session, SessionError> {
        Session::create(&self.pool, data, id, workspace_id).await
    }

    pub async fn update_session_agent_metadata(
        &self,
        id: Uuid,
        external_session_id: Option<&str>,
        agent_id: Option<&AgentId>,
    ) -> Result<(), sqlx::Error> {
        Session::update_agent_metadata(&self.pool, id, external_session_id, agent_id).await
    }

    pub async fn create_pending_conversation_turn(
        &self,
        id: Uuid,
        input: CreateConversationTurn<'_>,
    ) -> Result<ConversationTurnRecord, sqlx::Error> {
        ConversationTurnRecord::create_pending(&self.pool, id, input).await
    }

    // ── Test Fixtures ───────────────────────────────────────────────────────

    /// Create an in-memory SQLite store with all migrations applied for unit tests.
    pub async fn in_memory_migrated_for_tests() -> Result<Self, sqlx::Error> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    /// Seed an installed Codex membership, lock, and installation row for unit tests.
    pub async fn seed_installed_codex_for_tests(&self, lock_id: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"INSERT OR IGNORE INTO agent_membership
               (agent_id, source, built_in, retired, enabled, position)
               VALUES ('codex', 'built_in_profile', 1, 0, 1, 0)"#,
        )
        .execute(&self.pool)
        .await?;
        sqlx::query(
            r#"INSERT INTO agent_install_lock
               (id, agent_id, registry_version, platform, distribution_kind, resolved_json, created_at)
               VALUES (?, 'codex', '1.0.0', 'windows-x86_64', 'npx', '{}', CURRENT_TIMESTAMP)"#,
        )
        .bind(lock_id)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            r#"INSERT INTO agent_installation
               (agent_id, ownership, lifecycle, current_lock_id, rollback_lock_id, updated_at)
               VALUES ('codex', 'external', 'ready', ?, NULL, CURRENT_TIMESTAMP)
               ON CONFLICT(agent_id) DO UPDATE SET
                 lifecycle = 'ready',
                 current_lock_id = excluded.current_lock_id"#,
        )
        .bind(lock_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
