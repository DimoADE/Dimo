//! SQLite repository backing Host collaboration domain queries.

use std::str::FromStr;

use api_types::AgentId;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use uuid::Uuid;

use crate::{
    DBService, DbPool,
    models::session::{CreateSession, Session, SessionError},
};

pub type CollaborationHostStoreError = sqlx::Error;

/// Resolved workspace and project owning an active conversation session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConversationLocation {
    pub workspace_id: Uuid,
    pub project_id: Uuid,
}

/// Typed SQLite repository for Host collaboration domain queries.
#[derive(Clone, Debug)]
pub struct CollaborationHostStore {
    pool: DbPool,
}

impl CollaborationHostStore {
    /// Construct a store backed by the canonical writer pool of `db`.
    pub fn new(db: &DBService) -> Self {
        Self {
            pool: db.writer().as_pool().clone(),
        }
    }

    /// Construct a store directly from a SQLite pool handle.
    pub fn from_pool(pool: DbPool) -> Self {
        Self { pool }
    }

    /// Borrow the underlying SQLite pool for upper-crate services that still accept `&DbPool`.
    pub fn pool(&self) -> &DbPool {
        &self.pool
    }

    /// Clone the underlying SQLite pool for upper-crate controllers that own a `DbPool`.
    pub fn cloned_pool(&self) -> DbPool {
        self.pool.clone()
    }

    // ── Collaboration Host Queries ──────────────────────────────────────────

    /// List distinct active non-direct group thread IDs that include `member_id`.
    pub async fn list_active_group_thread_ids_for_member(
        &self,
        member_id: &str,
    ) -> Result<Vec<String>, CollaborationHostStoreError> {
        sqlx::query_scalar(
            r#"SELECT DISTINCT thread_id
               FROM collaboration_thread_members
               WHERE member_id = ? AND status = 'active' AND thread_id NOT LIKE 'direct:%'"#,
        )
        .bind(member_id)
        .fetch_all(&self.pool)
        .await
    }

    /// Resolve the owning workspace and project for a non-deleted conversation session.
    pub async fn locate_conversation(
        &self,
        conversation_id: Uuid,
    ) -> Result<Option<ConversationLocation>, CollaborationHostStoreError> {
        let located = sqlx::query_as::<_, (Uuid, Uuid)>(
            r#"SELECT s.workspace_id, w.project_id
               FROM sessions s
               JOIN workspaces w ON w.id = s.workspace_id
               WHERE s.id = ? AND s.deleted_at IS NULL
               LIMIT 1"#,
        )
        .bind(conversation_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(
            located.map(|(workspace_id, project_id)| ConversationLocation {
                workspace_id,
                project_id,
            }),
        )
    }

    /// Return the first enabled, non-retired agent ID ordered by position.
    pub async fn first_enabled_agent_id(
        &self,
    ) -> Result<Option<String>, CollaborationHostStoreError> {
        sqlx::query_scalar::<_, String>(
            r#"SELECT agent_id FROM agent_membership
               WHERE enabled = 1 AND retired = 0
               ORDER BY position ASC, agent_id ASC LIMIT 1"#,
        )
        .fetch_optional(&self.pool)
        .await
    }

    /// Return all enabled, non-retired agent IDs ordered by position.
    pub async fn list_enabled_agent_ids(&self) -> Result<Vec<String>, CollaborationHostStoreError> {
        let rows = sqlx::query_as::<_, (String,)>(
            r#"SELECT agent_id FROM agent_membership
               WHERE enabled = 1 AND retired = 0
               ORDER BY position ASC, agent_id ASC"#,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(agent_id,)| agent_id).collect())
    }

    // ── Session & Collaboration State Inspection ────────────────────────────

    pub async fn find_sessions_by_workspace_id(
        &self,
        workspace_id: Uuid,
    ) -> Result<Vec<Session>, CollaborationHostStoreError> {
        Session::find_by_workspace_id(&self.pool, workspace_id).await
    }

    pub async fn find_space_member_conversation_id(
        &self,
        space_id: &str,
        conversation_id: &str,
    ) -> Result<Option<String>, CollaborationHostStoreError> {
        sqlx::query_scalar(
            "SELECT conversation_id FROM collaboration_space_members WHERE space_id = ? AND conversation_id = ?",
        )
        .bind(space_id)
        .bind(conversation_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn find_session_status(
        &self,
        session_id: Uuid,
    ) -> Result<String, CollaborationHostStoreError> {
        sqlx::query_scalar("SELECT status FROM sessions WHERE id = ?")
            .bind(session_id)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn find_session_agent_id(
        &self,
        session_id: Uuid,
    ) -> Result<Option<String>, CollaborationHostStoreError> {
        sqlx::query_scalar("SELECT agent_id FROM sessions WHERE id = ?")
            .bind(session_id)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn count_space_messages(
        &self,
        space_id: &str,
    ) -> Result<i64, CollaborationHostStoreError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM collaboration_space_messages WHERE space_id = ?")
            .bind(space_id)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn count_conversation_turns(&self) -> Result<i64, CollaborationHostStoreError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_turns")
            .fetch_one(&self.pool)
            .await
    }

    pub async fn count_sessions(&self) -> Result<i64, CollaborationHostStoreError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM sessions")
            .fetch_one(&self.pool)
            .await
    }

    pub async fn count_collaboration_spaces(&self) -> Result<i64, CollaborationHostStoreError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM collaboration_spaces")
            .fetch_one(&self.pool)
            .await
    }

    pub async fn count_space_agent_members(
        &self,
        space_id: &str,
    ) -> Result<i64, CollaborationHostStoreError> {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM collaboration_space_members WHERE space_id = ? AND kind = 'agent'",
        )
        .bind(space_id)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn count_conversation_inputs(
        &self,
        conversation_id: Uuid,
    ) -> Result<i64, CollaborationHostStoreError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_inputs WHERE conversation_id = ?")
            .bind(conversation_id)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn list_thread_member_bindings(
        &self,
        member_id: &str,
    ) -> Result<Vec<(String, String)>, CollaborationHostStoreError> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT thread_id, conversation_id FROM collaboration_thread_members WHERE member_id = ?",
        )
        .bind(member_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_thread_kind(
        &self,
        thread_id: &str,
    ) -> Result<String, CollaborationHostStoreError> {
        sqlx::query_scalar("SELECT kind FROM collaboration_threads WHERE id = ?")
            .bind(thread_id)
            .fetch_one(&self.pool)
            .await
    }

    // ── Test Fixtures & Seeding ─────────────────────────────────────────────

    pub async fn in_memory_migrated_pool_for_tests() -> Result<DbPool, CollaborationHostStoreError>
    {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&pool)
            .await?;
        Ok(pool)
    }

    pub async fn in_memory_migrated_for_tests() -> Result<Self, CollaborationHostStoreError> {
        Ok(Self::from_pool(
            Self::in_memory_migrated_pool_for_tests().await?,
        ))
    }

    pub async fn seed_workspace_and_session_for_tests(
        &self,
        id: Uuid,
        workspace_id: Uuid,
        title: &str,
    ) -> Result<Session, SessionError> {
        sqlx::query(
            "INSERT OR IGNORE INTO workspaces (id, project_id, task_id, branch, name)
             VALUES (?, ?, ?, 'main', 'ws')",
        )
        .bind(workspace_id)
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .execute(&self.pool)
        .await?;
        Session::create(
            &self.pool,
            &CreateSession {
                executor: None,
                agent_id: Some(AgentId::parse("codex").expect("valid default test agent id")),
                provider_instance_id: None,
                task_id: None,
                name: Some(title.to_string()),
                initial_prompt: None,
                status: None,
            },
            id,
            workspace_id,
        )
        .await
    }

    pub async fn insert_space_message_for_tests(
        &self,
        id: &str,
        space_id: &str,
        seq: i64,
        envelope_json: &str,
        created_at: &str,
        origin: &str,
    ) -> Result<(), CollaborationHostStoreError> {
        sqlx::query(
            "INSERT INTO collaboration_space_messages (id, space_id, seq, envelope_json, created_at, origin)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(space_id)
        .bind(seq)
        .bind(envelope_json)
        .bind(created_at)
        .bind(origin)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn insert_conversation_event_for_tests(
        &self,
        conversation_id: Uuid,
        sequence: i64,
        event_kind: &str,
        normalized_json: &str,
    ) -> Result<(), CollaborationHostStoreError> {
        sqlx::query(
            r#"INSERT INTO conversation_events
               (id, conversation_id, sequence, source, event_kind, normalized_json)
               VALUES (?, ?, ?, 'acp', ?, ?)"#,
        )
        .bind(Uuid::new_v4())
        .bind(conversation_id)
        .bind(sequence)
        .bind(event_kind)
        .bind(normalized_json)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_space_delivery_receipt_state_for_tests(
        &self,
        space_message_id: &str,
        receipt_state: &str,
    ) -> Result<(), CollaborationHostStoreError> {
        sqlx::query(
            r#"UPDATE collaboration_space_deliveries
               SET receipt_state = ?
               WHERE space_message_id = ?"#,
        )
        .bind(receipt_state)
        .bind(space_message_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
