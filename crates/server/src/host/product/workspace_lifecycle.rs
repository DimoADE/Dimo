use std::path::{Path, PathBuf};

use agents::AgentId;
use application::ApplicationError;
use db::models::{
    session::{CreateSession, SessionStatus},
    workspace::CreateWorkspace,
};
use deployment::Deployment;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceIdArgs {
    workspace_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteWorkspaceArgs {
    workspace_id: Uuid,
    #[serde(default)]
    delete_branches: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceRepoSpec {
    #[serde(alias = "repo_id")]
    repo_id: Uuid,
    #[serde(alias = "target_branch")]
    target_branch: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExecutorProfileArg {
    executor: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateWorkspaceArgs {
    #[serde(alias = "task_id")]
    task_id: Uuid,
    repos: Vec<WorkspaceRepoSpec>,
    #[serde(default, alias = "executor_profile_id")]
    executor_profile_id: Option<ExecutorProfileArg>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateWorkspaceArgs {
    workspace_id: Uuid,
    archived: Option<bool>,
    pinned: Option<bool>,
    name: Option<String>,
}

impl ServerApplicationDomains {
    pub(crate) async fn create_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: CreateWorkspaceArgs = parse(args)?;
        if args.repos.is_empty() {
            return Err(ApplicationError::bad_request(
                "At least one repository is required",
            ));
        }
        let store = self.workspace_host_store();
        let task = store
            .find_task_by_id(args.task_id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found("task not found"))?;
        let mut resolved_repos = Vec::with_capacity(args.repos.len());
        for repo_input in &args.repos {
            let repo = store
                .find_repo_by_id(repo_input.repo_id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found("repository not found"))?;
            resolved_repos.push((repo, repo_input.target_branch.clone()));
        }
        let dir_names = if resolved_repos.len() > 1 {
            let inputs: Vec<(Uuid, PathBuf, String)> = resolved_repos
                .iter()
                .map(|(repo, _)| (repo.id, repo.path.clone(), repo.name.clone()))
                .collect();
            Some(services::services::workspace_bundle::disambiguate_member_dir_names(&inputs))
        } else {
            None
        };
        let primary_repo = &resolved_repos[0].0;
        let primary_dir_name = dir_names
            .as_ref()
            .and_then(|map| map.get(&primary_repo.id))
            .cloned()
            .unwrap_or_else(|| primary_repo.name.clone());
        let agent_working_dir = Some(match primary_repo.default_working_dir.as_deref() {
            Some(subdir) if !subdir.trim().is_empty() => PathBuf::from(&primary_dir_name)
                .join(subdir)
                .to_string_lossy()
                .into_owned(),
            _ => primary_dir_name,
        });
        let attempt_id = Uuid::new_v4();
        let branch = self
            .deployment
            .container()
            .git_branch_from_workspace(&attempt_id, &task.title)
            .await;
        let workspace = store
            .create_workspace(
                &CreateWorkspace {
                    project_id: task.project_id,
                    parent_workspace_id: task.parent_workspace_id,
                    branch,
                    container_ref: None,
                    use_worktree: true,
                    agent_working_dir,
                },
                attempt_id,
                args.task_id,
            )
            .await
            .map_err(internal_error)?;
        store
            .update_workspace(workspace.id, None, None, Some(task.title.as_str()))
            .await
            .map_err(internal_error)?;
        let workspace_repos = resolved_repos
            .iter()
            .enumerate()
            .map(|(idx, (repo, target_branch))| {
                db::models::workspace_repo::CreateWorkspaceRepoMember {
                    repo_id: repo.id,
                    target_branch: target_branch.clone(),
                    member_dir_name: dir_names
                        .as_ref()
                        .and_then(|map| map.get(&repo.id))
                        .cloned(),
                    source_project_id: Some(task.project_id),
                    is_primary: idx == 0,
                }
            })
            .collect::<Vec<_>>();
        store
            .create_workspace_repo_members(workspace.id, &workspace_repos)
            .await
            .map_err(internal_error)?;
        let _ = self
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await
            .map_err(internal_error)?;
        let parsed_agent_id = args
            .executor_profile_id
            .as_ref()
            .and_then(|profile| AgentId::parse(&profile.executor).ok());
        let session = store
            .create_session(
                &CreateSession {
                    executor: args
                        .executor_profile_id
                        .as_ref()
                        .map(|profile| profile.executor.clone()),
                    agent_id: parsed_agent_id.clone(),
                    provider_instance_id: None,
                    task_id: Some(task.id),
                    name: Some(task.title.clone()),
                    initial_prompt: task.description.clone(),
                    status: Some(SessionStatus::Todo),
                },
                Uuid::new_v4(),
                workspace.id,
            )
            .await
            .map_err(internal_error)?;
        if let (Some(_profile), Some(agent_id)) = (args.executor_profile_id, parsed_agent_id) {
            let text = session
                .initial_prompt
                .clone()
                .filter(|prompt| !prompt.trim().is_empty())
                .unwrap_or_else(|| task.title.clone());
            let executor_profile_id = executors::profile::ExecutorProfileId {
                executor: agent_id.clone(),
                variant: None,
                model: None,
                fast_mode: None,
                reasoning_effort: None,
            };
            let service =
                conversations::ConversationSessionService::new(self.conversations.clone());
            if let Err(error) = service
                .start_turn(conversations::ConversationStartTurnInput {
                    continuation_policy: Some(agents::conversation::ContinuationPolicy::Portable),
                    expected_binding_revision: None,
                    agent_id,
                    provider_instance_id: None,
                    workspace_id: workspace.id,
                    conversation_id: session.id,
                    executor_profile_id: Some(executor_profile_id),
                    text,
                    display_text: None,
                    images: Vec::new(),
                    mode_override: None,
                    config_overrides: Vec::new(),
                    workflow_refs: Vec::new(),
                    file_refs: Vec::new(),
                    internal_prompt_contributions: Vec::new(),
                    queued_input_claim: None,
                    operation_id: Some(Uuid::new_v4()),
                    collaboration_origin: None,
                    visibility: agents::ConversationInputVisibility::User,
                    internal_event_kind: None,
                })
                .await
            {
                tracing::warn!(
                    conversation_id = %session.id,
                    workspace_id = %workspace.id,
                    %error,
                    "failed to launch initial workspace conversation turn"
                );
            }
        }
        serialize(self.require_workspace(workspace.id).await?)
    }

    pub(super) async fn update_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: UpdateWorkspaceArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let archiving = args.archived == Some(true) && !workspace.archived;
        self.workspace_host_store()
            .update_workspace(
                args.workspace_id,
                args.archived,
                args.pinned,
                args.name.as_deref(),
            )
            .await
            .map_err(internal_error)?;
        if archiving {
            let _ = self
                .deployment
                .container()
                .archive_workspace(args.workspace_id)
                .await;
        }
        serialize(self.require_workspace(args.workspace_id).await?)
    }

    pub(super) async fn delete_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: DeleteWorkspaceArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        self.deployment
            .container()
            .remove(&workspace, args.delete_branches.unwrap_or(false))
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn workspace_initialization_status(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceIdArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let status = services::services::workspace_lifecycle::initialization_status(&workspace)
            .await
            .map_err(internal_error)?;
        let mut result = serialize(status)?;
        result["active"] =
            json!(services::services::workspace_lifecycle::initialization_is_active(workspace.id));
        let repos = self
            .workspace_host_store()
            .find_repos_for_workspace(workspace.id)
            .await
            .map_err(internal_error)?;
        let mut logs = Vec::new();
        if let Some(root) = workspace.container_ref.as_deref() {
            for repo in repos {
                let log = Path::new(root).join(format!(".dimo-create-{}.log", repo.id));
                match services::services::worktree_settings::read_command_log_tail(&log).await {
                    Ok(output) => logs.push(format!("{}\n{output}", repo.display_name)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(internal_error(error)),
                }
            }
        }
        result["logs"] = json!(logs.join("\n"));
        Ok(result)
    }

    pub(super) async fn workspace_cancel_initialization(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceIdArgs = parse(args)?;
        self.require_workspace(args.workspace_id).await?;
        serialize(services::services::workspace_lifecycle::cancel_initialization(args.workspace_id))
    }

    pub(super) async fn workspace_retry_initialization(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkspaceIdArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        if services::services::workspace_lifecycle::initialization_is_active(workspace.id) {
            return Err(ApplicationError::conflict(
                "Initialization is already running",
            ));
        }
        if !workspace.use_worktree {
            return Err(ApplicationError::bad_request(
                "Project root workspaces do not run initialization commands",
            ));
        }
        if !self
            .workspace_host_store()
            .in_flight_conversation_ids_for_workspace(workspace.id)
            .await
            .map_err(internal_error)?
            .is_empty()
        {
            return Err(ApplicationError::conflict(
                "Stop active turns before retrying initialization",
            ));
        }
        self.deployment
            .container()
            .create(&workspace)
            .await
            .map_err(internal_error)?;
        serialize(self.require_workspace(workspace.id).await?)
    }

    pub(super) async fn workspace_mark_seen(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorkspaceIdArgs = parse(args)?;
        self.workspace_host_store()
            .touch_workspace(args.workspace_id)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn workspace_children(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorkspaceIdArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        serialize(
            self.workspace_host_store()
                .find_task_relationships_for_workspace(&workspace)
                .await
                .map_err(internal_error)?,
        )
    }
}
