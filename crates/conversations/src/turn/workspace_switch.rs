use std::{
    collections::HashMap,
    sync::{Mutex as StdMutex, OnceLock},
};

use agents::{AgentId, AgentSessionId, ConversationInputPayload};
use db::models::{
    conversation::{ConversationAgentBindingRecord, ConversationRecord},
    conversation_turn::ConversationTurnRecord,
    execution_process::ExecutionProcess,
    project::Project,
    project_repo::ProjectRepo,
    session::Session,
    workspace::Workspace,
    workspace_repo::{RepoWithTargetBranch, WorkspaceRepo},
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

use super::{ConversationSessionService, is_in_flight_turn_status};
use crate::{
    ConversationInputControl, ConversationServiceError, SessionWorkspaceSwitched,
    SubmitConversationInput, resolve_absolute_workspace_agent_working_dir,
};

pub const WORKSPACE_SWITCH_CONTINUATION_ORIGIN: &str = "workspace_switch";

/// Pending workspace reassignment scheduled by an in-flight turn (typically via
/// the Agent `worktree_switch` MCP tool). Committed cleanly once the active turn
/// settles so live provider streams are never torn down mid-tool-call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingWorkspaceSwitch {
    pub from_workspace_id: Uuid,
    pub target_workspace_id: Uuid,
    pub continuation_prompt: Option<String>,
    pub working_dir: Option<String>,
    pub branch: Option<String>,
    pub use_worktree: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceSwitchOutcome {
    Unchanged {
        workspace_id: Uuid,
        project_id: Uuid,
        working_dir: Option<String>,
        branch: Option<String>,
        use_worktree: bool,
    },
    Scheduled {
        from_workspace_id: Uuid,
        to_workspace_id: Uuid,
        project_id: Uuid,
        working_dir: Option<String>,
        branch: Option<String>,
        use_worktree: bool,
        continuation_scheduled: bool,
    },
    Switched {
        from_workspace_id: Uuid,
        to_workspace_id: Uuid,
        project_id: Uuid,
        working_dir: Option<String>,
        branch: Option<String>,
        use_worktree: bool,
        continuation_scheduled: bool,
    },
}

fn pending_switches() -> &'static StdMutex<HashMap<Uuid, PendingWorkspaceSwitch>> {
    static PENDING: OnceLock<StdMutex<HashMap<Uuid, PendingWorkspaceSwitch>>> = OnceLock::new();
    PENDING.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub fn pending_workspace_switch(conversation_id: Uuid) -> Option<PendingWorkspaceSwitch> {
    pending_switches()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&conversation_id)
        .cloned()
}

pub fn clear_pending_workspace_switch(conversation_id: Uuid) {
    pending_switches()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&conversation_id);
}

fn store_pending_workspace_switch(conversation_id: Uuid, pending: PendingWorkspaceSwitch) {
    pending_switches()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(conversation_id, pending);
}

fn take_pending_workspace_switch(conversation_id: Uuid) -> Option<PendingWorkspaceSwitch> {
    pending_switches()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&conversation_id)
}

/// Resolve the effective absolute working directory of `workspace` for display
/// and frontend file-tree synchronization.
pub async fn resolve_workspace_display_working_dir(
    pool: &SqlitePool,
    workspace: &Workspace,
) -> Option<String> {
    let mut members =
        WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id)
            .await
            .unwrap_or_default();
    if members.is_empty() {
        members = ProjectRepo::find_repos_for_project(pool, workspace.project_id)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|repo| RepoWithTargetBranch {
                repo,
                target_branch: String::new(),
                member_dir_name: None,
                source_project_id: None,
                is_primary: false,
            })
            .collect();
    }
    let container_ref = match workspace.container_ref.as_deref() {
        Some(path) if !path.trim().is_empty() => path.to_string(),
        _ => Project::find_by_id(pool, workspace.project_id)
            .await
            .ok()
            .flatten()
            .map(|project| project.root_path)
            .unwrap_or_default(),
    };
    if container_ref.trim().is_empty() && members.is_empty() {
        return None;
    }
    let resolved =
        resolve_absolute_workspace_agent_working_dir(workspace, &container_ref, &members);
    (!resolved.trim().is_empty()).then_some(resolved)
}

impl ConversationSessionService {
    /// Reject agent-initiated workspace switching for workflow steps, delegated
    /// child runs, and collaboration space sessions whose workspace isolation is
    /// owned by a parent orchestrator.
    pub async fn validate_self_workspace_switch_allowed(
        &self,
        conversation_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let managed_relation: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1 FROM conversation_relations
                   WHERE child_conversation_id = ?
                     AND kind IN ('workflow_step', 'delegation')
               )"#,
        )
        .bind(conversation_id)
        .fetch_one(pool)
        .await?;
        if managed_relation {
            return Err(ConversationServiceError::SessionUnavailable {
                code: "workspace_switch_not_allowed",
                message:
                    "Cannot switch workspace from inside a workflow step or delegated child task"
                        .into(),
            });
        }
        if crate::collaboration::conversation_is_space_session(pool, conversation_id)
            .await
            .unwrap_or(false)
        {
            return Err(ConversationServiceError::SessionUnavailable {
                code: "workspace_switch_not_allowed",
                message: "Cannot switch workspace from inside a collaboration space session".into(),
            });
        }
        if let Some(session) = Session::find_by_id(pool, conversation_id).await?
            && session.delegation_call_id.is_some()
        {
            return Err(ConversationServiceError::SessionUnavailable {
                code: "workspace_switch_not_allowed",
                message: "Cannot switch workspace from inside a delegated child task".into(),
            });
        }
        Ok(())
    }

    /// Schedule a workspace switch if `conversation_id` currently has an active
    /// turn in flight (to be committed cleanly on turn completion), or commit it
    /// immediately if the conversation is idle.
    pub async fn schedule_or_apply_workspace_switch(
        &self,
        conversation_id: Uuid,
        target_workspace_id: Uuid,
        continuation_prompt: Option<String>,
    ) -> Result<WorkspaceSwitchOutcome, ConversationServiceError> {
        self.validate_self_workspace_switch_allowed(conversation_id)
            .await?;

        let pool = &self.ctx.deployment.db().pool;
        let session = Session::find_by_id(pool, conversation_id)
            .await?
            .ok_or_else(|| {
                ConversationServiceError::NotFound(format!("Session {conversation_id} not found"))
            })?;
        let current_workspace = Workspace::find_by_id(pool, session.workspace_id)
            .await?
            .ok_or_else(|| {
                ConversationServiceError::NotFound(format!(
                    "Workspace {} not found",
                    session.workspace_id
                ))
            })?;
        let target_workspace = Workspace::find_by_id(pool, target_workspace_id)
            .await?
            .ok_or_else(|| {
                ConversationServiceError::NotFound(format!(
                    "Workspace {target_workspace_id} not found"
                ))
            })?;

        if target_workspace.archived {
            return Err(ConversationServiceError::BadRequest(
                "Cannot switch session to an archived workspace".into(),
            ));
        }
        if target_workspace.project_id != current_workspace.project_id {
            return Err(ConversationServiceError::BadRequest(
                "Target workspace does not belong to the same project".into(),
            ));
        }

        let working_dir = resolve_workspace_display_working_dir(pool, &target_workspace).await;
        let branch =
            (!target_workspace.branch.trim().is_empty()).then(|| target_workspace.branch.clone());

        if session.workspace_id == target_workspace.id {
            clear_pending_workspace_switch(conversation_id);
            return Ok(WorkspaceSwitchOutcome::Unchanged {
                workspace_id: target_workspace.id,
                project_id: target_workspace.project_id,
                working_dir,
                branch,
                use_worktree: target_workspace.use_worktree,
            });
        }

        if ExecutionProcess::has_running_non_dev_server_processes_for_session(pool, conversation_id)
            .await?
        {
            return Err(ConversationServiceError::Conflict(
                "Cannot switch workspace while an execution process is running".into(),
            ));
        }

        if self
            .has_active_background_async_tasks(conversation_id)
            .await
        {
            return Err(ConversationServiceError::Conflict(
                "Stop background Agent tasks before switching workspace".into(),
            ));
        }

        self.ctx
            .deployment
            .container()
            .ensure_container_exists(&target_workspace)
            .await
            .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;

        // Re-read materialized workspace so container_ref/working_dir reflect disk state.
        let target_workspace = Workspace::find_by_id(pool, target_workspace.id)
            .await?
            .unwrap_or(target_workspace);
        let working_dir = resolve_workspace_display_working_dir(pool, &target_workspace).await;
        let branch =
            (!target_workspace.branch.trim().is_empty()).then(|| target_workspace.branch.clone());

        let normalized_prompt = continuation_prompt
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        if self.has_in_flight_turn(conversation_id).await? {
            let continuation_scheduled = normalized_prompt.is_some();
            store_pending_workspace_switch(
                conversation_id,
                PendingWorkspaceSwitch {
                    from_workspace_id: current_workspace.id,
                    target_workspace_id: target_workspace.id,
                    continuation_prompt: normalized_prompt,
                    working_dir: working_dir.clone(),
                    branch: branch.clone(),
                    use_worktree: target_workspace.use_worktree,
                },
            );
            return Ok(WorkspaceSwitchOutcome::Scheduled {
                from_workspace_id: current_workspace.id,
                to_workspace_id: target_workspace.id,
                project_id: target_workspace.project_id,
                working_dir,
                branch,
                use_worktree: target_workspace.use_worktree,
                continuation_scheduled,
            });
        }

        let switched = self
            .commit_workspace_switch_now(
                conversation_id,
                target_workspace.id,
                normalized_prompt,
                true,
            )
            .await?;
        Ok(switched)
    }

    /// Apply any pending workspace switch once the in-flight turn has settled.
    ///
    /// Called from the terminal turn handler **before** draining queued inputs so
    /// the switch commits with no active provider stream and any continuation
    /// prompt (or queued user message) immediately runs in the new workspace.
    pub async fn apply_pending_workspace_switch_after_turn(
        &self,
        conversation_id: Uuid,
        turn_succeeded: bool,
    ) -> Result<Option<WorkspaceSwitchOutcome>, ConversationServiceError> {
        let Some(pending) = take_pending_workspace_switch(conversation_id) else {
            return Ok(None);
        };
        if !turn_succeeded {
            tracing::info!(
                %conversation_id,
                target_workspace_id = %pending.target_workspace_id,
                "discarding pending workspace switch because the requesting turn did not complete"
            );
            return Ok(None);
        }
        let outcome = self
            .commit_workspace_switch_now(
                conversation_id,
                pending.target_workspace_id,
                pending.continuation_prompt,
                false,
            )
            .await?;
        Ok(Some(outcome))
    }

    async fn has_in_flight_turn(
        &self,
        conversation_id: Uuid,
    ) -> Result<bool, ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        if let Some(conversation) = ConversationRecord::find_by_id(pool, conversation_id).await?
            && let Some(active_turn_id) = conversation.active_turn_id
            && let Some(active_turn) =
                ConversationTurnRecord::find_by_id(pool, active_turn_id).await?
            && is_in_flight_turn_status(&active_turn.status)
        {
            return Ok(true);
        }
        Ok(self
            .runtime_snapshot(conversation_id)
            .await
            .active_turn_id
            .is_some())
    }

    async fn has_active_background_async_tasks(&self, conversation_id: Uuid) -> bool {
        self.ctx
            .agent_runtime
            .session_controls_snapshot(AgentSessionId(conversation_id))
            .await
            .is_ok_and(|controls| {
                controls
                    .async_tasks
                    .iter()
                    .any(|task| !agents::async_tasks::async_task_state_is_terminal(&task.state))
            })
    }

    async fn commit_workspace_switch_now(
        &self,
        conversation_id: Uuid,
        target_workspace_id: Uuid,
        continuation_prompt: Option<String>,
        auto_dispatch: bool,
    ) -> Result<WorkspaceSwitchOutcome, ConversationServiceError> {
        let preparation = crate::continuation::preparation_lock(conversation_id);
        let _preparation_guard = preparation.lock().await;
        let pool = &self.ctx.deployment.db().pool;

        let session = Session::find_by_id(pool, conversation_id)
            .await?
            .ok_or_else(|| {
                ConversationServiceError::NotFound(format!("Session {conversation_id} not found"))
            })?;
        let current_workspace = Workspace::find_by_id(pool, session.workspace_id)
            .await?
            .ok_or_else(|| {
                ConversationServiceError::NotFound(format!(
                    "Workspace {} not found",
                    session.workspace_id
                ))
            })?;
        let target_workspace = Workspace::find_by_id(pool, target_workspace_id)
            .await?
            .ok_or_else(|| {
                ConversationServiceError::NotFound(format!(
                    "Workspace {target_workspace_id} not found"
                ))
            })?;

        if target_workspace.archived {
            return Err(ConversationServiceError::BadRequest(
                "Cannot switch session to an archived workspace".into(),
            ));
        }
        if target_workspace.project_id != current_workspace.project_id {
            return Err(ConversationServiceError::BadRequest(
                "Target workspace does not belong to the same project".into(),
            ));
        }

        let working_dir = resolve_workspace_display_working_dir(pool, &target_workspace).await;
        let branch =
            (!target_workspace.branch.trim().is_empty()).then(|| target_workspace.branch.clone());

        if session.workspace_id == target_workspace.id {
            return Ok(WorkspaceSwitchOutcome::Unchanged {
                workspace_id: target_workspace.id,
                project_id: target_workspace.project_id,
                working_dir,
                branch,
                use_worktree: target_workspace.use_worktree,
            });
        }

        if self
            .has_active_background_async_tasks(conversation_id)
            .await
        {
            return Err(ConversationServiceError::Conflict(
                "Stop background Agent tasks before switching workspace".into(),
            ));
        }

        self.release_agent_session_for_switch(conversation_id)
            .await?;

        let has_turns = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE conversation_id = ?)",
        )
        .bind(conversation_id)
        .fetch_one(pool)
        .await?;

        if !has_turns {
            ConversationAgentBindingRecord::invalidate_active(
                pool,
                conversation_id,
                "workspace_switch",
            )
            .await?;
            sqlx::query(
                r#"UPDATE sessions
                   SET external_session_id = NULL,
                       active_agent_binding_id = NULL,
                       binding_revision = binding_revision + 1,
                       updated_at = datetime('now', 'subsec')
                   WHERE id = ?"#,
            )
            .bind(conversation_id)
            .execute(pool)
            .await?;
        }

        Session::update_workspace(
            pool,
            conversation_id,
            target_workspace.id,
            Some(target_workspace.task_id),
        )
        .await?;

        self.ctx
            .event_publisher
            .publish_session_workspace_switched(SessionWorkspaceSwitched {
                session_id: conversation_id,
                project_id: target_workspace.project_id,
                from_workspace_id: current_workspace.id,
                to_workspace_id: target_workspace.id,
                task_id: Some(target_workspace.task_id),
                branch: branch.clone(),
                use_worktree: target_workspace.use_worktree,
                working_dir: working_dir.clone(),
            })
            .await;

        let mut continuation_scheduled = false;
        if let Some(prompt) = continuation_prompt
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            && let Some(agent_id) = resolve_session_agent_id(pool, conversation_id, &session).await
        {
            let inputs = ConversationInputControl::with_publisher(
                pool.clone(),
                self.ctx.event_publisher.clone(),
            );
            let payload = ConversationInputPayload {
                continuation_policy: None,
                expected_binding_revision: None,
                agent_id,
                workspace_id: target_workspace.id,
                executor_profile_id: None,
                text: prompt,
                display_text: None,
                images: Vec::new(),
                mode_override: None,
                config_overrides: Vec::new(),
                workflow_refs: Vec::new(),
                file_refs: Vec::new(),
                internal_prompt_contributions: Vec::new(),
                collaboration_origin: None,
                provider_instance_id: session.provider_instance_id.clone(),
                visibility: agents::ConversationInputVisibility::User,
                internal_event_kind: None,
            };
            inputs
                .submit_at_front(SubmitConversationInput {
                    conversation_id,
                    operation_id: Uuid::new_v4(),
                    payload,
                    principal: serde_json::json!({
                        "kind": "origin",
                        "origin": WORKSPACE_SWITCH_CONTINUATION_ORIGIN,
                    }),
                })
                .await?;
            continuation_scheduled = true;
            if auto_dispatch {
                let _ = self.dispatch_next_queued_input(conversation_id).await?;
            }
        }

        Ok(WorkspaceSwitchOutcome::Switched {
            from_workspace_id: current_workspace.id,
            to_workspace_id: target_workspace.id,
            project_id: target_workspace.project_id,
            working_dir,
            branch,
            use_worktree: target_workspace.use_worktree,
            continuation_scheduled,
        })
    }
}

async fn resolve_session_agent_id(
    pool: &SqlitePool,
    conversation_id: Uuid,
    session: &Session,
) -> Option<AgentId> {
    if let Some(agent_id) = session.agent_id.clone() {
        return Some(agent_id);
    }
    if let Ok(Some(binding)) =
        ConversationAgentBindingRecord::latest_for_conversation(pool, conversation_id).await
    {
        return Some(binding.agent_id);
    }
    session
        .executor
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| AgentId::parse(value).ok())
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, HashMap},
        path::PathBuf,
        sync::{Arc, Mutex as StdMutex},
    };

    use agents::{
        AgentAutoApproveMode, AgentContentBlock, AgentId, AgentRuntime, NoopEventSink,
        SessionLaunchLock,
    };
    use db::models::{
        conversation::{ConversationRecord, CreateConversationRecord},
        conversation_input::ConversationInputRecord,
        conversation_turn::{ConversationTurnRecord, CreateConversationTurn},
        project::{CreateProject, Project},
        session::Session,
        task::{CreateTask, Task},
        workspace::{CreateWorkspace, Workspace},
    };
    use deployment::Deployment;
    use local_deployment::LocalDeployment;
    use uuid::Uuid;

    use super::*;
    use crate::{
        AgentRuntimeLaunchSettings, ConversationContext, ConversationEventPublisher,
        ConversationHost, SessionWorkspaceSwitched,
    };

    struct TestHost;

    #[async_trait::async_trait]
    impl ConversationHost for TestHost {
        fn resolve_working_dir(
            &self,
            _: &Workspace,
            container: &str,
            _: &[RepoWithTargetBranch],
        ) -> Option<String> {
            Some(container.into())
        }

        fn resolve_additional_directories(
            &self,
            _: &Workspace,
            _: &str,
            _: &[RepoWithTargetBranch],
            _: &str,
        ) -> Vec<PathBuf> {
            Vec::new()
        }

        async fn build_prompt_blocks(
            &self,
            _: &str,
            text: String,
            _: &[String],
            _: &[agents::ConversationFileRef],
        ) -> Result<Vec<AgentContentBlock>, ConversationServiceError> {
            Ok(vec![AgentContentBlock::Text { text }])
        }

        async fn launch_settings(
            &self,
            _: &sqlx::SqlitePool,
            agent: &AgentId,
        ) -> Result<AgentRuntimeLaunchSettings, ConversationServiceError> {
            Ok(AgentRuntimeLaunchSettings {
                auto_approve_mode: AgentAutoApproveMode::Off,
                env: HashMap::new(),
                launch_lock: SessionLaunchLock {
                    agent_id: agent.clone(),
                    absolute_acp_program: std::env::temp_dir().join("ws-switch-test-acp"),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    runtime_version: "test".into(),
                    acp_version: "test".into(),
                },
            })
        }
    }

    #[derive(Default)]
    struct RecordingPublisher {
        switches: StdMutex<Vec<SessionWorkspaceSwitched>>,
    }

    #[async_trait::async_trait]
    impl ConversationEventPublisher for RecordingPublisher {
        async fn publish(&self, _record: &db::models::conversation_event::ConversationEventRecord) {
        }

        async fn publish_session_workspace_switched(&self, event: SessionWorkspaceSwitched) {
            self.switches
                .lock()
                .expect("recording publisher lock")
                .push(event);
        }
    }

    struct TestFixture {
        _data: tempfile::TempDir,
        _root_dir: tempfile::TempDir,
        _wt_dir: tempfile::TempDir,
        service: ConversationSessionService,
        publisher: Arc<RecordingPublisher>,
        pool: sqlx::SqlitePool,
        project_id: Uuid,
        root_workspace: Workspace,
        wt_workspace: Workspace,
        conversation_id: Uuid,
    }

    async fn seed_fixture() -> TestFixture {
        let data = tempfile::tempdir().unwrap();
        let root_dir = tempfile::tempdir().unwrap();
        let wt_dir = tempfile::tempdir().unwrap();
        let root_path = root_dir.path().to_string_lossy().to_string();
        let wt_path = wt_dir.path().to_string_lossy().to_string();

        let deployment = Arc::new(LocalDeployment::new_at(data.path()).await.unwrap());
        let pool = deployment.db().pool.clone();

        let project = Project::create(
            &pool,
            &CreateProject {
                name: "ws-switch".into(),
                root_path: root_path.clone(),
                ..Default::default()
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap();
        std::fs::write(wt_dir.path().join(".git"), "gitdir: ../.git/worktrees/wt\n").unwrap();
        let repo = db::models::project_repo::ProjectRepo::add_repo_to_project(
            &pool,
            project.id,
            &root_path,
            "ws-switch",
        )
        .await
        .unwrap();
        let root_task = Task::create(
            &pool,
            &CreateTask::from_title_description(project.id, "root".into(), None),
            Uuid::new_v4(),
        )
        .await
        .unwrap();
        let root_workspace = Workspace::create(
            &pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: "main".into(),
                container_ref: Some(root_path.clone()),
                use_worktree: false,
                agent_working_dir: Some(root_path),
            },
            Uuid::new_v4(),
            root_task.id,
        )
        .await
        .unwrap();
        WorkspaceRepo::create_many_members(
            &pool,
            root_workspace.id,
            &[
                db::models::workspace_repo::CreateWorkspaceRepoMember::simple(
                    repo.id, "main", true,
                ),
            ],
        )
        .await
        .unwrap();

        let wt_task = Task::create(
            &pool,
            &CreateTask::from_title_description(project.id, "feat".into(), None),
            Uuid::new_v4(),
        )
        .await
        .unwrap();
        let wt_workspace = Workspace::create(
            &pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: "feat/agent-switch".into(),
                container_ref: Some(wt_path.clone()),
                use_worktree: true,
                agent_working_dir: Some(wt_path),
            },
            Uuid::new_v4(),
            wt_task.id,
        )
        .await
        .unwrap();
        WorkspaceRepo::create_many_members(
            &pool,
            wt_workspace.id,
            &[
                db::models::workspace_repo::CreateWorkspaceRepoMember::simple(
                    repo.id, "main", true,
                ),
            ],
        )
        .await
        .unwrap();

        let conversation_id = Uuid::new_v4();
        ConversationRecord::create(
            &pool,
            conversation_id,
            CreateConversationRecord {
                workspace_id: root_workspace.id,
                task_id: Some(root_task.id),
                title: Some("Top-level session"),
                initial_prompt: None,
                status: None,
                executor: Some("codex"),
            },
        )
        .await
        .unwrap();

        let publisher = Arc::new(RecordingPublisher::default());
        let runtime = Arc::new(AgentRuntime::new_with_driver(
            Arc::new(NoopEventSink),
            false,
        ));
        let ctx = ConversationContext {
            deployment,
            agent_runtime: runtime,
            turn_locks: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            runtime_states: Default::default(),
            row_projectors: Default::default(),
            input_edit_locks: Default::default(),
            host: Arc::new(TestHost),
            event_publisher: publisher.clone(),
        };
        let service = ConversationSessionService::new(ctx);

        TestFixture {
            _data: data,
            _root_dir: root_dir,
            _wt_dir: wt_dir,
            service,
            publisher,
            pool,
            project_id: project.id,
            root_workspace,
            wt_workspace,
            conversation_id,
        }
    }

    #[tokio::test]
    async fn deferred_workspace_switch_commits_on_turn_completion_and_enqueues_continuation() {
        let fx = seed_fixture().await;

        let active_turn = ConversationTurnRecord::create_pending(
            &fx.pool,
            Uuid::new_v4(),
            CreateConversationTurn {
                conversation_id: fx.conversation_id,
                prompt_id: Some("p-active"),
                text_preview: Some("work on feature"),
                input_blocks_json: "[]",
            },
        )
        .await
        .unwrap();
        ConversationRecord::update_active_turn(&fx.pool, fx.conversation_id, Some(active_turn.id))
            .await
            .unwrap();

        let outcome = fx
            .service
            .schedule_or_apply_workspace_switch(
                fx.conversation_id,
                fx.wt_workspace.id,
                Some("Continue implementation in the new worktree.".into()),
            )
            .await
            .expect("schedule deferred switch");

        match outcome {
            WorkspaceSwitchOutcome::Scheduled {
                from_workspace_id,
                to_workspace_id,
                branch,
                use_worktree,
                continuation_scheduled,
                ..
            } => {
                assert_eq!(from_workspace_id, fx.root_workspace.id);
                assert_eq!(to_workspace_id, fx.wt_workspace.id);
                assert_eq!(branch.as_deref(), Some("feat/agent-switch"));
                assert!(use_worktree);
                assert!(continuation_scheduled);
            }
            other => panic!("expected Scheduled, got {other:?}"),
        }

        // Session must still point at root_workspace while the turn is in flight.
        let session_mid_turn = Session::find_by_id(&fx.pool, fx.conversation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(session_mid_turn.workspace_id, fx.root_workspace.id);
        assert!(pending_workspace_switch(fx.conversation_id).is_some());
        assert!(fx.publisher.switches.lock().unwrap().is_empty());

        // Turn completes -> pending switch commits, emits event, and queues continuation at front.
        ConversationRecord::update_active_turn(&fx.pool, fx.conversation_id, None)
            .await
            .unwrap();
        let applied = fx
            .service
            .apply_pending_workspace_switch_after_turn(fx.conversation_id, true)
            .await
            .expect("apply pending switch");
        assert!(applied.is_some());
        assert!(pending_workspace_switch(fx.conversation_id).is_none());

        let session_after = Session::find_by_id(&fx.pool, fx.conversation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(session_after.workspace_id, fx.wt_workspace.id);

        let events = fx.publisher.switches.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].session_id, fx.conversation_id);
        assert_eq!(events[0].project_id, fx.project_id);
        assert_eq!(events[0].from_workspace_id, fx.root_workspace.id);
        assert_eq!(events[0].to_workspace_id, fx.wt_workspace.id);
        assert_eq!(events[0].branch.as_deref(), Some("feat/agent-switch"));
        assert!(events[0].use_worktree);

        let queued = ConversationInputRecord::list_for_conversation(&fx.pool, fx.conversation_id)
            .await
            .unwrap();
        assert_eq!(queued.len(), 1);
        let payload: ConversationInputPayload =
            serde_json::from_str(&queued[0].payload_json).expect("parse queued input payload");
        let principal: serde_json::Value =
            serde_json::from_str(&queued[0].principal_json).expect("parse queued input principal");
        assert_eq!(
            principal["origin"].as_str(),
            Some(WORKSPACE_SWITCH_CONTINUATION_ORIGIN)
        );
        assert!(
            payload
                .text
                .contains("Continue implementation in the new worktree.")
        );
    }

    #[tokio::test]
    async fn deferred_workspace_switch_is_discarded_when_turn_fails_or_cancels() {
        let fx = seed_fixture().await;

        let active_turn = ConversationTurnRecord::create_pending(
            &fx.pool,
            Uuid::new_v4(),
            CreateConversationTurn {
                conversation_id: fx.conversation_id,
                prompt_id: Some("p-cancel"),
                text_preview: Some("work on feature"),
                input_blocks_json: "[]",
            },
        )
        .await
        .unwrap();
        ConversationRecord::update_active_turn(&fx.pool, fx.conversation_id, Some(active_turn.id))
            .await
            .unwrap();

        let outcome = fx
            .service
            .schedule_or_apply_workspace_switch(fx.conversation_id, fx.wt_workspace.id, None)
            .await
            .expect("schedule switch");
        assert!(matches!(outcome, WorkspaceSwitchOutcome::Scheduled { .. }));

        let applied = fx
            .service
            .apply_pending_workspace_switch_after_turn(fx.conversation_id, false)
            .await
            .expect("discard pending switch");
        assert!(applied.is_none());
        assert!(pending_workspace_switch(fx.conversation_id).is_none());

        let session_after = Session::find_by_id(&fx.pool, fx.conversation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(session_after.workspace_id, fx.root_workspace.id);
        assert!(fx.publisher.switches.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn idle_workspace_switch_commits_immediately_and_emits_event() {
        let fx = seed_fixture().await;

        let outcome = fx
            .service
            .schedule_or_apply_workspace_switch(fx.conversation_id, fx.wt_workspace.id, None)
            .await
            .expect("immediate idle switch");

        match outcome {
            WorkspaceSwitchOutcome::Switched {
                from_workspace_id,
                to_workspace_id,
                ..
            } => {
                assert_eq!(from_workspace_id, fx.root_workspace.id);
                assert_eq!(to_workspace_id, fx.wt_workspace.id);
            }
            other => panic!("expected Switched, got {other:?}"),
        }

        let session_after = Session::find_by_id(&fx.pool, fx.conversation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(session_after.workspace_id, fx.wt_workspace.id);
        assert_eq!(fx.publisher.switches.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn ownership_guard_rejects_workflow_delegation_and_collaboration_sessions() {
        let fx = seed_fixture().await;

        // Top-level user session is allowed.
        fx.service
            .validate_self_workspace_switch_allowed(fx.conversation_id)
            .await
            .expect("top-level session allowed");

        // Workflow-owned session is blocked.
        let parent_conv_id = Uuid::new_v4();
        ConversationRecord::create(
            &fx.pool,
            parent_conv_id,
            CreateConversationRecord {
                workspace_id: fx.root_workspace.id,
                task_id: None,
                title: Some("Workflow parent"),
                initial_prompt: None,
                status: None,
                executor: Some("codex"),
            },
        )
        .await
        .unwrap();
        let relation_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO conversation_relations (
                   id, parent_conversation_id, child_conversation_id, kind, visibility, metadata_json
               ) VALUES (?, ?, ?, 'workflow_step', 'visible', '{}')"#,
        )
        .bind(relation_id)
        .bind(parent_conv_id)
        .bind(fx.conversation_id)
        .execute(&fx.pool)
        .await
        .unwrap();
        let err = fx
            .service
            .validate_self_workspace_switch_allowed(fx.conversation_id)
            .await
            .expect_err("workflow session must be blocked");
        assert!(err.to_string().contains("workflow"));

        // Remove workflow relation, then test delegation child.
        sqlx::query("DELETE FROM conversation_relations WHERE id = ?")
            .bind(relation_id)
            .execute(&fx.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE sessions SET delegation_call_id = 'call-1' WHERE id = ?")
            .bind(fx.conversation_id)
            .execute(&fx.pool)
            .await
            .unwrap();
        let err = fx
            .service
            .validate_self_workspace_switch_allowed(fx.conversation_id)
            .await
            .expect_err("delegated child session must be blocked");
        assert!(err.to_string().contains("delegated child"));

        // Reset delegation_call_id, then test collaboration space member.
        sqlx::query("UPDATE sessions SET delegation_call_id = NULL WHERE id = ?")
            .bind(fx.conversation_id)
            .execute(&fx.pool)
            .await
            .unwrap();
        let space_id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO collaboration_spaces (id, workspace_id, name, created_at) VALUES (?, ?, 'Space', datetime('now'))",
        )
        .bind(&space_id)
        .bind(fx.root_workspace.id.to_string())
        .execute(&fx.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents) VALUES (?, ?, ?, 'Bot', 'agent', 1)",
        )
        .bind(&space_id)
        .bind(Uuid::new_v4().to_string())
        .bind(fx.conversation_id.to_string())
        .execute(&fx.pool)
        .await
        .unwrap();
        let err = fx
            .service
            .validate_self_workspace_switch_allowed(fx.conversation_id)
            .await
            .expect_err("collaboration space session must be blocked");
        assert!(err.to_string().contains("collaboration space"));
    }
}
