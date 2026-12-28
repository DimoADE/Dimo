//! SQLite repository backing Host conversation, product, and workspace parity queries.

use std::collections::HashSet;

use api_types::AgentId;
use sqlx::{Sqlite, pool::PoolConnection};
use uuid::Uuid;

use crate::{
    DBService, DbPool,
    models::{
        agent_management::{
            AgentManagementRepositoryError, SessionDefaultRecord, SessionDefaultRepository,
        },
        attention::{self, AttentionDismissal, AttentionScope, AttentionSessionRow},
        conversation::{ConversationAgentBindingRecord, DbConversationSummary},
        conversation_event::ConversationEventRecord,
        conversation_turn::ConversationTurnRecord,
        conversation_usage::ConversationUsageSnapshotRecord,
        execution_process::ExecutionProcess,
        image::TaskImage,
        merge::{Merge, PrMerge},
        project_repo::ProjectRepo,
        repo::{Repo, RepoError, UpdateRepo},
        scratch::{
            CreateScratch, Scratch, ScratchError, ScratchType, ScratchUpdateOutcome, UpdateScratch,
        },
        session::{CreateSession, Session, SessionError, SessionStatus},
        tag::{CreateTag, Tag, UpdateTag},
        task::{CreateTask, Task, TaskRelationships, TaskStatus},
        workspace::{CreateWorkspace, Workspace, WorkspaceError},
        workspace_repo::{CreateWorkspaceRepoMember, RepoWithTargetBranch, WorkspaceRepo},
    },
};

/// Persisted attention-inbox rows fetched together for the Host attention command.
#[derive(Debug, Clone)]
pub struct AttentionInboxSources {
    pub pending_contexts: Vec<AttentionSessionRow>,
    pub failed_last_turns: Vec<AttentionSessionRow>,
    pub sessions_in_review: Vec<AttentionSessionRow>,
}

/// Typed SQLite repository for Host conversation, product, and workspace parity operations.
#[derive(Clone, Debug)]
pub struct WorkspaceHostStore {
    writer: DbPool,
    reader: DbPool,
}

impl WorkspaceHostStore {
    /// Construct a store backed by the canonical writer and read-only pools of `db`.
    pub fn new(db: &DBService) -> Self {
        Self {
            writer: db.writer().as_pool().clone(),
            reader: db.reader().as_pool().clone(),
        }
    }

    /// Construct a store directly from a single SQLite pool handle.
    pub fn from_pool(pool: &DbPool) -> Self {
        Self {
            writer: pool.clone(),
            reader: pool.clone(),
        }
    }

    /// Borrow the underlying writer SQLite pool for upper-crate services that still accept `&DbPool`.
    pub fn pool(&self) -> &DbPool {
        &self.writer
    }

    /// Clone the underlying writer SQLite pool for upper-crate controllers that own a `DbPool`.
    pub fn cloned_pool(&self) -> DbPool {
        self.writer.clone()
    }

    /// Borrow the read-only SQLite pool for upper-crate read-only queries.
    pub fn read_pool(&self) -> &DbPool {
        &self.reader
    }

    /// Clone the read-only SQLite pool for upper-crate read-only services.
    pub fn cloned_read_pool(&self) -> DbPool {
        self.reader.clone()
    }

    /// Acquire a single read-only SQLite connection for upper-crate FTS or streaming queries.
    pub async fn acquire(&self) -> Result<PoolConnection<Sqlite>, sqlx::Error> {
        self.reader.acquire().await
    }

    // ── Workspace & WorkspaceRepo ───────────────────────────────────────────

    pub async fn find_workspace_by_id(&self, id: Uuid) -> Result<Option<Workspace>, sqlx::Error> {
        Workspace::find_by_id(&self.reader, id).await
    }

    pub async fn create_workspace(
        &self,
        data: &CreateWorkspace,
        id: Uuid,
        task_id: Uuid,
    ) -> Result<Workspace, WorkspaceError> {
        Workspace::create(&self.writer, data, id, task_id).await
    }

    pub async fn update_workspace(
        &self,
        workspace_id: Uuid,
        archived: Option<bool>,
        pinned: Option<bool>,
        name: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        Workspace::update(&self.writer, workspace_id, archived, pinned, name).await
    }

    pub async fn touch_workspace(&self, workspace_id: Uuid) -> Result<(), sqlx::Error> {
        Workspace::touch(&self.writer, workspace_id).await
    }

    pub async fn update_workspace_branch_name(
        &self,
        workspace_id: Uuid,
        new_branch_name: &str,
    ) -> Result<(), WorkspaceError> {
        Workspace::update_branch_name(&self.writer, workspace_id, new_branch_name).await
    }

    pub async fn find_workspace_parent_task(
        &self,
        workspace: &Workspace,
    ) -> Result<Option<Task>, sqlx::Error> {
        workspace.parent_task(&self.reader).await
    }

    pub async fn find_repos_for_workspace(
        &self,
        workspace_id: Uuid,
    ) -> Result<Vec<Repo>, sqlx::Error> {
        WorkspaceRepo::find_repos_for_workspace(&self.reader, workspace_id).await
    }

    pub async fn find_repos_with_target_branch_for_workspace(
        &self,
        workspace_id: Uuid,
    ) -> Result<Vec<RepoWithTargetBranch>, sqlx::Error> {
        WorkspaceRepo::find_repos_with_target_branch_for_workspace(&self.reader, workspace_id).await
    }

    pub async fn find_workspace_repos(
        &self,
        workspace_id: Uuid,
    ) -> Result<Vec<WorkspaceRepo>, sqlx::Error> {
        WorkspaceRepo::find_by_workspace_id(&self.reader, workspace_id).await
    }

    pub async fn find_workspace_repo(
        &self,
        workspace_id: Uuid,
        repo_id: Uuid,
    ) -> Result<Option<WorkspaceRepo>, sqlx::Error> {
        WorkspaceRepo::find_by_workspace_and_repo_id(&self.reader, workspace_id, repo_id).await
    }

    pub async fn update_workspace_repo_target_branch(
        &self,
        workspace_id: Uuid,
        repo_id: Uuid,
        new_target_branch: &str,
    ) -> Result<(), sqlx::Error> {
        WorkspaceRepo::update_target_branch(&self.writer, workspace_id, repo_id, new_target_branch)
            .await
    }

    pub async fn create_workspace_repo_members(
        &self,
        workspace_id: Uuid,
        members: &[CreateWorkspaceRepoMember],
    ) -> Result<Vec<WorkspaceRepo>, sqlx::Error> {
        WorkspaceRepo::create_many_members(&self.writer, workspace_id, members).await
    }

    pub async fn find_reusable_non_worktree_workspace_id(
        &self,
        project_id: Uuid,
        repos: &[CreateWorkspaceRepoMember],
    ) -> Result<Option<Uuid>, sqlx::Error> {
        WorkspaceRepo::find_reusable_non_worktree_workspace_id(&self.reader, project_id, repos)
            .await
    }

    // ── Repo & ProjectRepo ──────────────────────────────────────────────────

    pub async fn find_repo_by_id(&self, id: Uuid) -> Result<Option<Repo>, sqlx::Error> {
        Repo::find_by_id(&self.reader, id).await
    }

    pub async fn update_repo(&self, id: Uuid, payload: &UpdateRepo) -> Result<Repo, RepoError> {
        Repo::update(&self.writer, id, payload).await
    }

    pub async fn find_project_repos_by_repo_id(
        &self,
        repo_id: Uuid,
    ) -> Result<Vec<ProjectRepo>, sqlx::Error> {
        ProjectRepo::find_by_repo_id(&self.reader, repo_id).await
    }

    // ── Task & TaskImage ────────────────────────────────────────────────────

    pub async fn find_task_by_id(&self, id: Uuid) -> Result<Option<Task>, sqlx::Error> {
        Task::find_by_id(&self.reader, id).await
    }

    pub async fn create_task(&self, data: &CreateTask, id: Uuid) -> Result<Task, sqlx::Error> {
        Task::create(&self.writer, data, id).await
    }

    pub async fn update_task(
        &self,
        id: Uuid,
        project_id: Uuid,
        title: String,
        description: Option<String>,
        status: TaskStatus,
        parent_workspace_id: Option<Uuid>,
    ) -> Result<Task, sqlx::Error> {
        Task::update(
            &self.writer,
            id,
            project_id,
            title,
            description,
            status,
            parent_workspace_id,
        )
        .await
    }

    pub async fn delete_task(&self, id: Uuid) -> Result<u64, sqlx::Error> {
        Task::delete(&self.writer, id).await
    }

    pub async fn find_task_relationships_for_workspace(
        &self,
        workspace: &Workspace,
    ) -> Result<TaskRelationships, sqlx::Error> {
        Task::find_relationships_for_workspace(&self.reader, workspace).await
    }

    pub async fn associate_task_images_dedup(
        &self,
        task_id: Uuid,
        image_ids: &[Uuid],
    ) -> Result<(), sqlx::Error> {
        TaskImage::associate_many_dedup(&self.writer, task_id, image_ids).await
    }

    pub async fn replace_task_images(
        &self,
        task_id: Uuid,
        image_ids: &[Uuid],
    ) -> Result<(), sqlx::Error> {
        TaskImage::delete_by_task_id(&self.writer, task_id).await?;
        TaskImage::associate_many_dedup(&self.writer, task_id, image_ids).await
    }

    // ── Scratch & Tag ───────────────────────────────────────────────────────

    pub async fn find_scratch(
        &self,
        id: Uuid,
        scratch_type: &ScratchType,
    ) -> Result<Option<Scratch>, ScratchError> {
        Scratch::find_by_id(&self.reader, id, scratch_type).await
    }

    pub async fn create_scratch(
        &self,
        id: Uuid,
        data: &CreateScratch,
    ) -> Result<Scratch, ScratchError> {
        Scratch::create(&self.writer, id, data).await
    }

    pub async fn update_scratch(
        &self,
        id: Uuid,
        scratch_type: &ScratchType,
        data: &UpdateScratch,
    ) -> Result<ScratchUpdateOutcome, ScratchError> {
        Scratch::update(&self.writer, id, scratch_type, data).await
    }

    pub async fn delete_scratch(
        &self,
        id: Uuid,
        scratch_type: &ScratchType,
    ) -> Result<u64, sqlx::Error> {
        Scratch::delete(&self.writer, id, scratch_type).await
    }

    pub async fn list_tags(&self) -> Result<Vec<Tag>, sqlx::Error> {
        Tag::find_all(&self.reader).await
    }

    pub async fn create_tag(&self, data: &CreateTag) -> Result<Tag, sqlx::Error> {
        Tag::create(&self.writer, data).await
    }

    pub async fn update_tag(&self, id: Uuid, data: &UpdateTag) -> Result<Tag, sqlx::Error> {
        Tag::update(&self.writer, id, data).await
    }

    pub async fn delete_tag(&self, id: Uuid) -> Result<u64, sqlx::Error> {
        Tag::delete(&self.writer, id).await
    }

    // ── Merge & ExecutionProcess ────────────────────────────────────────────

    pub async fn find_merges_for_workspace(
        &self,
        workspace_id: Uuid,
    ) -> Result<Vec<Merge>, sqlx::Error> {
        Merge::find_by_workspace_id(&self.reader, workspace_id).await
    }

    pub async fn create_pr_merge(
        &self,
        workspace_id: Uuid,
        repo_id: Uuid,
        target_branch_name: &str,
        pr_number: i64,
        pr_url: &str,
    ) -> Result<PrMerge, sqlx::Error> {
        Merge::create_pr(
            &self.writer,
            workspace_id,
            repo_id,
            target_branch_name,
            pr_number,
            pr_url,
        )
        .await
    }

    pub async fn has_running_non_dev_server_processes_for_workspace(
        &self,
        workspace_id: Uuid,
    ) -> Result<bool, sqlx::Error> {
        ExecutionProcess::has_running_non_dev_server_processes_for_workspace(
            &self.reader,
            workspace_id,
        )
        .await
    }

    // ── Session & Attention ─────────────────────────────────────────────────

    pub async fn find_session_by_id(&self, id: Uuid) -> Result<Option<Session>, sqlx::Error> {
        Session::find_by_id(&self.reader, id).await
    }

    pub async fn create_session(
        &self,
        data: &CreateSession,
        id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Session, SessionError> {
        Session::create(&self.writer, data, id, workspace_id).await
    }

    pub async fn ensure_workspace_session(
        &self,
        workspace_id: Uuid,
    ) -> Result<Session, SessionError> {
        if let Some(session) =
            Session::find_latest_by_workspace_id(&self.reader, workspace_id).await?
        {
            return Ok(session);
        }
        Session::create(
            &self.writer,
            &CreateSession {
                executor: None,
                agent_id: None,
                provider_instance_id: None,
                task_id: None,
                name: None,
                initial_prompt: None,
                status: Some(SessionStatus::Todo),
            },
            Uuid::new_v4(),
            workspace_id,
        )
        .await
    }

    pub async fn load_attention_inbox_sources(
        &self,
        pending_session_ids: &[Uuid],
        scope: AttentionScope,
    ) -> Result<AttentionInboxSources, sqlx::Error> {
        let (pending_contexts, failed_last_turns, sessions_in_review) = tokio::try_join!(
            attention::session_contexts(&self.reader, pending_session_ids),
            attention::failed_last_turns(&self.reader, scope),
            attention::sessions_in_review(&self.reader, scope),
        )?;
        Ok(AttentionInboxSources {
            pending_contexts,
            failed_last_turns,
            sessions_in_review,
        })
    }

    /// A stale window may submit an older occurrence or a deleted session.
    /// Only advance a watermark, and only while its session still exists.
    pub async fn dismiss_attention_items(
        &self,
        items: &[AttentionDismissal],
    ) -> Result<bool, sqlx::Error> {
        if items.is_empty() {
            return Ok(false);
        }
        let mut tx = self.writer.begin().await?;
        let mut changed = false;
        for item in items {
            let result = sqlx::query(
                r#"INSERT INTO attention_dismissals (session_id, kind, happened_at_ms)
                   SELECT id, ?, ? FROM sessions WHERE id = ? AND deleted_at IS NULL
                   ON CONFLICT (session_id, kind) DO UPDATE SET happened_at_ms = excluded.happened_at_ms
                   WHERE excluded.happened_at_ms IS NOT NULL
                     AND (attention_dismissals.happened_at_ms IS NULL
                          OR excluded.happened_at_ms > attention_dismissals.happened_at_ms)"#,
            )
            .bind(item.kind)
            .bind(item.happened_at_ms)
            .bind(item.session_id)
            .execute(&mut *tx)
            .await?;
            changed |= result.rows_affected() > 0;
        }
        tx.commit().await?;
        Ok(changed)
    }

    // ── Conversation, Turns, Bindings, Events, Usage & Defaults ────────────

    pub async fn find_conversation_summary(
        &self,
        id: Uuid,
    ) -> Result<Option<DbConversationSummary>, sqlx::Error> {
        DbConversationSummary::find_by_id(&self.reader, id).await
    }

    pub async fn set_conversation_title(&self, id: Uuid, title: &str) -> Result<(), sqlx::Error> {
        DbConversationSummary::set_title(&self.writer, id, title).await
    }

    pub async fn active_conversation_binding(
        &self,
        conversation_id: Uuid,
    ) -> Result<Option<ConversationAgentBindingRecord>, sqlx::Error> {
        ConversationAgentBindingRecord::active_for_conversation(&self.reader, conversation_id).await
    }

    pub async fn latest_conversation_binding(
        &self,
        conversation_id: Uuid,
    ) -> Result<Option<ConversationAgentBindingRecord>, sqlx::Error> {
        ConversationAgentBindingRecord::latest_for_conversation(&self.reader, conversation_id).await
    }

    pub async fn list_conversation_turns(
        &self,
        conversation_id: Uuid,
    ) -> Result<Vec<ConversationTurnRecord>, sqlx::Error> {
        ConversationTurnRecord::list_for_conversation(&self.reader, conversation_id).await
    }

    pub async fn latest_conversation_turn(
        &self,
        conversation_id: Uuid,
    ) -> Result<Option<ConversationTurnRecord>, sqlx::Error> {
        ConversationTurnRecord::latest_for_conversation(&self.reader, conversation_id).await
    }

    pub async fn find_conversation_turn_by_ordinal(
        &self,
        conversation_id: Uuid,
        ordinal: i64,
    ) -> Result<Option<ConversationTurnRecord>, sqlx::Error> {
        ConversationTurnRecord::find_by_ordinal(&self.reader, conversation_id, ordinal).await
    }

    pub async fn find_active_turn_for_session(
        &self,
        conversation_id: Uuid,
    ) -> Result<Option<ConversationTurnRecord>, sqlx::Error> {
        ConversationTurnRecord::find_active_for_session(&self.reader, conversation_id).await
    }

    pub async fn in_flight_conversation_ids_for_workspace(
        &self,
        workspace_id: Uuid,
    ) -> Result<HashSet<Uuid>, sqlx::Error> {
        ConversationTurnRecord::in_flight_conversation_ids_for_workspace(&self.reader, workspace_id)
            .await
    }

    pub async fn find_conversation_usage_snapshot(
        &self,
        conversation_id: Uuid,
    ) -> Result<Option<ConversationUsageSnapshotRecord>, sqlx::Error> {
        ConversationUsageSnapshotRecord::find(&self.reader, conversation_id).await
    }

    pub async fn latest_conversation_event_of_kind(
        &self,
        conversation_id: Uuid,
        event_kind: &str,
    ) -> Result<Option<ConversationEventRecord>, sqlx::Error> {
        ConversationEventRecord::latest_of_kind(&self.reader, conversation_id, event_kind).await
    }

    pub async fn list_session_defaults_for_agent(
        &self,
        agent_id: &AgentId,
    ) -> Result<Vec<SessionDefaultRecord>, AgentManagementRepositoryError> {
        SessionDefaultRepository::new(self.reader.clone())
            .list_for_agent(agent_id)
            .await
    }
}
