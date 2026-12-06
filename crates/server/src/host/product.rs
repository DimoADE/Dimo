use std::path::{Path, PathBuf};

use agents::{AgentId, terminal::agent_terminal_registry};
use application::{ApplicationError, DomainCommand};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use db::models::{
    attention as attention_model,
    conversation_turn::ConversationTurnRecord,
    image::TaskImage,
    repo::{Repo, UpdateRepo},
    scratch::{CreateScratch, Scratch, ScratchType, UpdateScratch},
    session::{CreateSession, Session, SessionStatus},
    tag::{CreateTag, Tag, UpdateTag},
    task::{CreateTask, Task, TaskStatus},
    workspace::{CreateWorkspace, Workspace},
    workspace_repo::{CreateWorkspaceRepo, WorkspaceRepo},
};
use deployment::Deployment;
use serde::Deserialize;
use serde_json::{Value, json};
use services::services::{
    agent_plan_usage::AgentPlanUsageApplicationService,
    git_host::{GitHostProvider, GitHostService},
    settings_store::{merge_object_section, read_section},
    worktree_settings::{load_project_settings, save_project_settings},
};
use uuid::Uuid;

use crate::{
    domains::{ServerApplicationDomains, internal_error, parse, serialize},
    dto::{AttentionDismissArgs, AttentionItemKind},
    host_ops::{RepoIdArgs, RepoWorktreeArgs, WorkspaceRepoArgs},
};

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
struct PushWorkspaceArgs {
    workspace_id: Uuid,
    #[serde(default)]
    repo_id: Option<Uuid>,
    #[serde(default)]
    force: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RebaseWorkspaceArgs {
    workspace_id: Uuid,
    #[serde(default)]
    repo_id: Option<Uuid>,
    #[serde(default)]
    old_base_branch: Option<String>,
    #[serde(default)]
    new_base_branch: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StashWorkspaceArgs {
    workspace_id: Uuid,
    #[serde(default)]
    repo_id: Option<Uuid>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    include_untracked: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagListArgs {
    #[serde(default)]
    search: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdArgs {
    #[serde(alias = "taskId", alias = "tagId")]
    id: Uuid,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StashIndexArgs {
    workspace_id: Uuid,
    repo_id: Option<Uuid>,
    index: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameBranchArgs {
    workspace_id: Uuid,
    repo_id: Option<Uuid>,
    #[serde(alias = "newBranchName")]
    new_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetBranchArgs {
    workspace_id: Uuid,
    repo_id: Option<Uuid>,
    #[serde(alias = "newTargetBranch")]
    target_branch: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScratchArgs {
    scratch_type: ScratchType,
    id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScratchWriteArgs<T> {
    scratch_type: ScratchType,
    id: Uuid,
    payload: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateTagArgs {
    #[serde(alias = "tag_name")]
    tag_name: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateTagArgs {
    #[serde(alias = "tagId")]
    id: Uuid,
    #[serde(default, alias = "tag_name")]
    tag_name: Option<String>,
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateTaskArgs {
    #[serde(alias = "taskId")]
    id: Uuid,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<TaskStatus>,
    #[serde(default, alias = "parent_workspace_id")]
    parent_workspace_id: Option<Uuid>,
    #[serde(default, alias = "image_ids")]
    image_ids: Option<Vec<Uuid>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateRepoArgs {
    repo_id: Uuid,
    payload: UpdateRepo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteArgs {
    repo_id: Uuid,
    name: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitArgs {
    repo_id: Option<Uuid>,
    workspace_id: Option<Uuid>,
    #[serde(default)]
    worktree_path: Option<String>,
    sha: Option<String>,
    commit_hash: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentIdArgs {
    agent_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadBinaryAssetArgs {
    path: String,
    #[serde(default, alias = "max_bytes")]
    max_bytes: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowSourceArgs {
    path: String,
    #[serde(default, alias = "contents")]
    content: Option<String>,
    expected_revision: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowCanvasFocusArgs {
    path: Option<String>,
    name: Option<String>,
    definition_id: Option<String>,
    #[serde(default)]
    viewing: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreferencesArgs {
    #[serde(default)]
    preferences: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectSettingsArgs {
    project_id: Uuid,
    #[serde(default)]
    settings: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoSearchArgs {
    repo_id: Uuid,
    q: String,
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoIssuesArgs {
    repo_id: Uuid,
    issue_state: Option<String>,
    remote: Option<String>,
}

impl ServerApplicationDomains {
    pub(crate) async fn product_command(
        &self,
        command: DomainCommand,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        match command {
            DomainCommand::WorkspaceCreate => self.create_workspace(args).await,
            DomainCommand::WorkspaceUpdate => self.update_workspace(args).await,
            DomainCommand::WorkspaceDelete => self.delete_workspace(args).await,
            DomainCommand::WorkspaceInitializationStatus => {
                let args: WorkspaceIdArgs = parse(args)?;
                let workspace = self.require_workspace(args.workspace_id).await?;
                let status =
                    services::services::workspace_lifecycle::initialization_status(&workspace)
                        .await
                        .map_err(internal_error)?;
                let mut result = serialize(status)?;
                result["active"] = json!(
                    services::services::workspace_lifecycle::initialization_is_active(workspace.id)
                );
                let repos = WorkspaceRepo::find_repos_for_workspace(&self.pool, workspace.id)
                    .await
                    .map_err(internal_error)?;
                let mut logs = Vec::new();
                if let Some(root) = workspace.container_ref.as_deref() {
                    for repo in repos {
                        let log = Path::new(root).join(format!(".dimo-create-{}.log", repo.id));
                        match services::services::worktree_settings::read_command_log_tail(&log)
                            .await
                        {
                            Ok(output) => logs.push(format!("{}\n{output}", repo.display_name)),
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(error) => return Err(internal_error(error)),
                        }
                    }
                }
                result["logs"] = json!(logs.join("\n"));
                Ok(result)
            }
            DomainCommand::WorkspaceCancelInitialization => {
                let args: WorkspaceIdArgs = parse(args)?;
                self.require_workspace(args.workspace_id).await?;
                serialize(
                    services::services::workspace_lifecycle::cancel_initialization(
                        args.workspace_id,
                    ),
                )
            }
            DomainCommand::WorkspaceRetryInitialization => {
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
                if !ConversationTurnRecord::in_flight_conversation_ids_for_workspace(
                    &self.pool,
                    workspace.id,
                )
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
            DomainCommand::WorkspaceMarkSeen => {
                let args: WorkspaceIdArgs = parse(args)?;
                Workspace::touch(&self.pool, args.workspace_id)
                    .await
                    .map_err(internal_error)?;
                Ok(Value::Null)
            }
            DomainCommand::WorkspaceChildren => {
                let args: WorkspaceIdArgs = parse(args)?;
                let workspace = self.require_workspace(args.workspace_id).await?;
                serialize(
                    Task::find_relationships_for_workspace(&self.pool, &workspace)
                        .await
                        .map_err(internal_error)?,
                )
            }
            DomainCommand::WorkspaceBranchStatus
            | DomainCommand::WorkspaceCommitHistory
            | DomainCommand::WorkspaceCommitGraph
            | DomainCommand::WorkspaceCommitDiffs => self.workspace_git_read(command, args).await,
            DomainCommand::WorkspacePush => self.push_workspace_branch(args).await,
            DomainCommand::WorkspacePull => self.pull_workspace_branch(args).await,
            DomainCommand::WorkspaceFetch => {
                self.workspace_git_write(args, |git, path, _, _, _| git.fetch_all(path))
                    .await
            }
            DomainCommand::WorkspaceMerge => {
                self.workspace_git_write(args, |git, path, workspace, repo, target| {
                    git.merge_changes(
                        &repo.path,
                        path,
                        &workspace.branch,
                        target,
                        &format!("Merge {}", workspace.branch),
                    )
                    .map(|_| ())
                })
                .await
            }
            DomainCommand::WorkspaceRebase => self.rebase_workspace(args).await,
            DomainCommand::WorkspaceRebaseBack => self.rebase_back_workspace(args).await,
            DomainCommand::WorkspaceContinueRebase => {
                self.workspace_git_write(args, |git, path, _, _, _| git.continue_rebase(path))
                    .await
            }
            DomainCommand::WorkspaceAbortConflicts => {
                self.workspace_git_write(args, |git, path, _, _, _| {
                    if git.is_rebase_in_progress(path).unwrap_or(false) {
                        git.abort_rebase(path)
                    } else {
                        git::GitCli::new()
                            .abort_merge(path)
                            .map_err(git::GitServiceError::from)
                    }
                })
                .await
            }
            DomainCommand::WorkspaceStash => {
                let args: StashWorkspaceArgs = parse(args)?;
                let message = args.message.clone();
                let include_untracked = args.include_untracked.unwrap_or(true);
                let stashed = {
                    let path = self
                        .primary_worktree(args.workspace_id, args.repo_id)
                        .await?;
                    let git = self.deployment.git().clone();
                    tokio::task::spawn_blocking(move || {
                        git.stash_push(&path, message.as_deref(), include_untracked)
                    })
                    .await
                    .map_err(|error| ApplicationError::internal(error.to_string()))?
                    .map_err(internal_error)?
                };
                serialize(stashed)
            }
            DomainCommand::WorkspaceStashList => {
                let path = self.primary_worktree_from_value(&args).await?;
                self.git_read(path, git::GitService::stash_list).await
            }
            DomainCommand::WorkspaceStashApply => {
                self.stash_op(args, git::GitService::stash_apply).await
            }
            DomainCommand::WorkspaceStashPop => {
                self.stash_op(args, git::GitService::stash_pop).await
            }
            DomainCommand::WorkspaceStashDrop => {
                self.stash_op(args, git::GitService::stash_drop).await
            }
            DomainCommand::WorkspaceRenameBranch => {
                let args: RenameBranchArgs = parse(args)?;
                let workspace = self.require_workspace(args.workspace_id).await?;
                let path = self
                    .primary_worktree(args.workspace_id, args.repo_id)
                    .await?;
                let old_name = workspace.branch.clone();
                let new_name = args.new_name.clone();
                self.git_write(path, move |git, path| {
                    git.rename_local_branch(path, &old_name, &new_name)
                })
                .await?;
                Workspace::update_branch_name(&self.pool, args.workspace_id, &args.new_name)
                    .await
                    .map_err(internal_error)?;
                serialize(json!({ "branch": args.new_name }))
            }
            DomainCommand::WorkspaceChangeTargetBranch => {
                let args: TargetBranchArgs = parse(args)?;
                let workspace = self.require_workspace(args.workspace_id).await?;
                let repo_id = match args.repo_id {
                    Some(repo_id) => repo_id,
                    None => self.primary_repo(args.workspace_id).await?.id,
                };
                let repo = Repo::find_by_id(&self.pool, repo_id)
                    .await
                    .map_err(internal_error)?
                    .ok_or_else(|| ApplicationError::not_found("repository not found"))?;
                let git = self.deployment.git().clone();
                let repo_path = repo.path.clone();
                let target_branch = args.target_branch.clone();
                let branch_exists = tokio::task::spawn_blocking(move || {
                    git.check_branch_exists(&repo_path, &target_branch)
                })
                .await
                .map_err(internal_error)?
                .map_err(internal_error)?;
                if !branch_exists {
                    return Err(ApplicationError::bad_request(format!(
                        "Branch '{}' does not exist in repository '{}'",
                        args.target_branch, repo.name
                    )));
                }
                WorkspaceRepo::update_target_branch(
                    &self.pool,
                    args.workspace_id,
                    repo_id,
                    &args.target_branch,
                )
                .await
                .map_err(internal_error)?;
                let git = self.deployment.git().clone();
                let repo_path = repo.path.clone();
                let workspace_branch = workspace.branch.clone();
                let target_branch = args.target_branch.clone();
                let status = tokio::task::spawn_blocking(move || {
                    git.get_branch_status(&repo_path, &workspace_branch, &target_branch)
                })
                .await
                .map_err(internal_error)?
                .map_err(internal_error)?;
                serialize(json!({
                    "repo_id": repo_id,
                    "new_target_branch": args.target_branch,
                    "status": status,
                }))
            }
            DomainCommand::AttentionInboxList => self.attention_inbox().await,
            DomainCommand::AttentionInboxDismiss => self.attention_inbox_dismiss(args).await,
            DomainCommand::ScratchGet => {
                let args: ScratchArgs = parse(args)?;
                serialize(
                    Scratch::find_by_id(&self.pool, args.id, &args.scratch_type)
                        .await
                        .map_err(internal_error)?
                        .ok_or_else(|| ApplicationError::not_found("scratch not found"))?,
                )
            }
            DomainCommand::ScratchCreate => {
                let args: ScratchWriteArgs<CreateScratch> = parse(args)?;
                args.payload
                    .payload
                    .validate_type(args.scratch_type)
                    .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
                serialize(
                    Scratch::create(&self.pool, args.id, &args.payload)
                        .await
                        .map_err(internal_error)?,
                )
            }
            DomainCommand::ScratchUpdate => {
                let args: ScratchWriteArgs<UpdateScratch> = parse(args)?;
                args.payload
                    .payload
                    .validate_type(args.scratch_type)
                    .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
                serialize(
                    Scratch::update(&self.pool, args.id, &args.scratch_type, &args.payload)
                        .await
                        .map_err(internal_error)?,
                )
            }
            DomainCommand::ScratchDelete => {
                let args: ScratchArgs = parse(args)?;
                Scratch::delete(&self.pool, args.id, &args.scratch_type)
                    .await
                    .map_err(internal_error)?;
                Ok(Value::Null)
            }
            DomainCommand::TagList => {
                let args: TagListArgs = parse(args).unwrap_or(TagListArgs { search: None });
                let tags = Tag::find_all(&self.pool).await.map_err(internal_error)?;
                let Some(search) = args.search.filter(|value| !value.trim().is_empty()) else {
                    return serialize(tags);
                };
                let needle = search.to_lowercase();
                serialize(
                    tags.into_iter()
                        .filter(|tag| {
                            tag.tag_name.to_lowercase().contains(&needle)
                                || tag.content.to_lowercase().contains(&needle)
                        })
                        .collect::<Vec<_>>(),
                )
            }
            DomainCommand::TagCreate => {
                let args: CreateTagArgs = parse(args)?;
                serialize(
                    Tag::create(
                        &self.pool,
                        &CreateTag {
                            tag_name: args.tag_name,
                            content: args.content,
                        },
                    )
                    .await
                    .map_err(internal_error)?,
                )
            }
            DomainCommand::TagUpdate => {
                let args: UpdateTagArgs = parse(args)?;
                serialize(
                    Tag::update(
                        &self.pool,
                        args.id,
                        &UpdateTag {
                            tag_name: args.tag_name,
                            content: args.content,
                        },
                    )
                    .await
                    .map_err(internal_error)?,
                )
            }
            DomainCommand::TagDelete => {
                let args: IdArgs = parse(args)?;
                Tag::delete(&self.pool, args.id)
                    .await
                    .map_err(internal_error)?;
                Ok(Value::Null)
            }
            DomainCommand::TaskGet => {
                let args: IdArgs = parse(args)?;
                serialize(
                    Task::find_by_id(&self.pool, args.id)
                        .await
                        .map_err(internal_error)?
                        .ok_or_else(|| ApplicationError::not_found("task not found"))?,
                )
            }
            DomainCommand::TaskCreate => {
                let payload: CreateTask = parse_payload_or_value(args)?;
                let task = Task::create(&self.pool, &payload, Uuid::new_v4())
                    .await
                    .map_err(internal_error)?;
                serialize(task)
            }
            DomainCommand::TaskCreateAndStart => self.create_task_and_start_host(args).await,
            DomainCommand::TaskUpdate => {
                let args: UpdateTaskArgs = parse(args)?;
                let existing = Task::find_by_id(&self.pool, args.id)
                    .await
                    .map_err(internal_error)?
                    .ok_or_else(|| ApplicationError::not_found("task not found"))?;
                let updated = Task::update(
                    &self.pool,
                    args.id,
                    existing.project_id,
                    args.title.unwrap_or(existing.title),
                    args.description.or(existing.description),
                    args.status.unwrap_or(existing.status),
                    args.parent_workspace_id.or(existing.parent_workspace_id),
                )
                .await
                .map_err(internal_error)?;
                if let Some(image_ids) = args.image_ids.as_deref() {
                    TaskImage::delete_by_task_id(&self.pool, args.id)
                        .await
                        .map_err(internal_error)?;
                    TaskImage::associate_many_dedup(&self.pool, args.id, image_ids)
                        .await
                        .map_err(internal_error)?;
                }
                serialize(updated)
            }
            DomainCommand::TaskDelete => {
                let args: IdArgs = parse(args)?;
                Task::delete(&self.pool, args.id)
                    .await
                    .map_err(internal_error)?;
                Ok(Value::Null)
            }
            DomainCommand::RepoUpdate => {
                let args: UpdateRepoArgs = parse(args)?;
                serialize(
                    Repo::update(&self.pool, args.repo_id, &args.payload)
                        .await
                        .map_err(internal_error)?,
                )
            }
            DomainCommand::RepoPush => {
                self.repo_git_write(args, |git, path| {
                    let branch = current_branch(path)?;
                    git.push_to_remote(path, &branch, false)
                })
                .await
            }
            DomainCommand::RepoPull => self.pull_repo(args).await,
            DomainCommand::RepoFetch => {
                self.repo_git_write(args, |git, path| git.fetch_all(path))
                    .await
            }
            DomainCommand::RepoRemotes => {
                let args: RepoIdArgs = parse(args)?;
                self.git_read(self.repo_path(args).await?, git::GitService::list_remotes)
                    .await
            }
            DomainCommand::RepoAddRemote => {
                let args: RemoteArgs = parse(args)?;
                let path = self
                    .repo_path(RepoIdArgs {
                        repo_id: args.repo_id,
                    })
                    .await?;
                let name = args.name.unwrap_or_else(|| "origin".to_string());
                let url = args.url.unwrap_or_default();
                tokio::task::spawn_blocking(move || {
                    git::GitCli::new().add_remote(&path, &name, &url)
                })
                .await
                .map_err(internal_error)?
                .map_err(internal_error)?;
                Ok(Value::Null)
            }
            DomainCommand::RepoRemoveRemote => {
                let args: RemoteArgs = parse(args)?;
                let path = self
                    .repo_path(RepoIdArgs {
                        repo_id: args.repo_id,
                    })
                    .await?;
                let name = args.name.unwrap_or_else(|| "origin".to_string());
                tokio::task::spawn_blocking(move || git::GitCli::new().remove_remote(&path, &name))
                    .await
                    .map_err(internal_error)?
                    .map_err(internal_error)?;
                Ok(Value::Null)
            }
            DomainCommand::RepoSetRemoteUrl => {
                let args: RemoteArgs = parse(args)?;
                let path = self
                    .repo_path(RepoIdArgs {
                        repo_id: args.repo_id,
                    })
                    .await?;
                let name = args.name.unwrap_or_else(|| "origin".to_string());
                let url = args.url.unwrap_or_default();
                tokio::task::spawn_blocking(move || {
                    git::GitCli::new().set_remote_url(&path, &name, &url)
                })
                .await
                .map_err(internal_error)?
                .map_err(internal_error)?;
                Ok(Value::Null)
            }
            DomainCommand::RepoCommitDetail => self.commit_read(args).await,
            DomainCommand::RepoCommitDiffs => self.repo_commit_diffs(args).await,
            DomainCommand::RepoSearch => {
                let args: RepoSearchArgs = parse(args)?;
                let path = self
                    .repo_path(RepoIdArgs {
                        repo_id: args.repo_id,
                    })
                    .await?;
                serialize(
                    self.deployment
                        .file_search()
                        .search_repo(
                            &path,
                            &args.q,
                            match args.mode.as_deref() {
                                Some("settings") => {
                                    services::services::file_search::SearchMode::Settings
                                }
                                _ => services::services::file_search::SearchMode::TaskForm,
                            },
                        )
                        .await
                        .map_err(ApplicationError::internal)?,
                )
            }
            DomainCommand::RepoIssues => {
                let args: RepoIssuesArgs = parse(args)?;
                let path = self
                    .repo_path(RepoIdArgs {
                        repo_id: args.repo_id,
                    })
                    .await?;
                let git = self.deployment.git().clone();
                let remote_name = args.remote.clone();
                let path_for_remote = path.clone();
                let remote = tokio::task::spawn_blocking(move || {
                    repo_remote(&git, &path_for_remote, remote_name.as_deref())
                })
                .await
                .map_err(internal_error)??;
                let state_filter = args.issue_state.unwrap_or_else(|| "open".to_string());
                let remote_url = remote.url.clone();
                let issues = tokio::task::spawn_blocking(move || {
                    let cli = services::services::git_host::github::GhCli::new();
                    let info = cli
                        .get_repo_info(&remote_url, &path)
                        .map_err(|error| error.to_string())?;
                    cli.list_issues(&info.owner, &info.repo_name, &state_filter)
                        .map_err(|error| error.to_string())
                })
                .await
                .map_err(internal_error)?
                .map_err(internal_error)?;
                serialize(issues)
            }
            DomainCommand::RepoOpenPrs => {
                let args: RepoIssuesArgs = parse(args)?;
                let path = self
                    .repo_path(RepoIdArgs {
                        repo_id: args.repo_id,
                    })
                    .await?;
                let git = self.deployment.git().clone();
                let remote_name = args.remote.clone();
                let path_for_remote = path.clone();
                let remote = tokio::task::spawn_blocking(move || {
                    repo_remote(&git, &path_for_remote, remote_name.as_deref())
                })
                .await
                .map_err(internal_error)??;
                let host = GitHostService::from_url(&remote.url).map_err(internal_error)?;
                serialize(
                    host.list_open_prs(&path, &remote.url)
                        .await
                        .map_err(internal_error)?,
                )
            }
            DomainCommand::WorkflowSourceRead => {
                let args: WorkflowSourceArgs = parse(args)?;
                serialize(self.read_workflow_source(&args.path).await?)
            }
            DomainCommand::WorkflowSourceWrite => {
                let args: WorkflowSourceArgs = parse(args)?;
                serialize(
                    self.write_workflow_source(
                        &args.path,
                        args.content.unwrap_or_default(),
                        args.expected_revision.as_deref(),
                    )
                    .await?,
                )
            }
            DomainCommand::WorkflowCanvasFocus => {
                let args: WorkflowCanvasFocusArgs = parse(args)?;
                let body = tokio::task::spawn_blocking(move || write_workflow_canvas_focus(&args))
                    .await
                    .map_err(internal_error)??;
                serialize(body)
            }
            DomainCommand::AgentListLiveTerminals => {
                let terminals = agent_terminal_registry().list_live().await;
                serialize(
                    terminals
                        .into_iter()
                        .map(|item| {
                            json!({
                                "terminalId": item.terminal_id.to_string(),
                                "agentSessionId": item.agent_session_id.to_string(),
                                "command": item.command,
                                "args": item.args,
                                "cwd": item.cwd.and_then(|path| path.to_str().map(str::to_string)),
                            })
                        })
                        .collect::<Vec<_>>(),
                )
            }
            DomainCommand::AgentPlanUsage => read_agent_plan_usage(Some(&self.pool), args).await,
            DomainCommand::FrontendPreferencesGet => {
                let prefs: serde_json::Map<String, Value> =
                    read_section(&utils::assets::settings_path(), "frontend")
                        .await
                        .map_err(internal_error)?
                        .unwrap_or_default();
                serialize(prefs)
            }
            DomainCommand::FrontendPreferencesUpdate => {
                let args: PreferencesArgs = parse(args)?;
                let touches_account_connectivity = args.preferences.keys().any(|key| {
                    matches!(
                        key.as_str(),
                        "__account_token_v1"
                            | "__account_owner_v1"
                            | "__same_account_auto_connect_v1"
                    )
                });
                let stored = merge_object_section(
                    &utils::assets::settings_path(),
                    "frontend",
                    args.preferences.into_iter().collect(),
                )
                .await
                .map_err(internal_error)?;
                if touches_account_connectivity {
                    crate::host::connectivity::account_daemon::notify_connectivity_changed();
                }
                serialize(stored)
            }
            DomainCommand::ProjectWorktreeSettingsGet => {
                let args: ProjectSettingsArgs = parse(args)?;
                serialize(
                    load_project_settings(self.deployment.settings_path(), args.project_id)
                        .await
                        .map_err(internal_error)?,
                )
            }
            DomainCommand::ProjectWorktreeSettingsUpdate => {
                let args: ProjectSettingsArgs = parse(args)?;
                let settings = args
                    .settings
                    .ok_or_else(|| ApplicationError::bad_request("settings required"))?;
                let settings = serde_json::from_value(settings)
                    .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
                serialize(
                    save_project_settings(
                        self.deployment.settings_path(),
                        args.project_id,
                        settings,
                    )
                    .await
                    .map_err(internal_error)?,
                )
            }
            DomainCommand::ReadBinaryAsset => {
                let args: ReadBinaryAssetArgs = parse(args)?;
                let path = self.existing_local_file(&args.path).await?;
                read_binary_asset_bounded(&path, args.max_bytes).await
            }
            DomainCommand::AutomationUpdateWorkflow => self.automation_update(args).await,
            DomainCommand::WorkspaceContinueConflicts => {
                self.workspace_git_write(args, |git, path, _, _, _| git.continue_conflicts(path))
                    .await
            }
            DomainCommand::WorkspaceConflictFile => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct ConflictFileArgs {
                    workspace_id: Uuid,
                    repo_id: Uuid,
                    file_path: String,
                }
                let args: ConflictFileArgs = parse(args)?;
                let path = self
                    .primary_worktree(args.workspace_id, Some(args.repo_id))
                    .await?;
                let git = self.deployment.git().clone();
                let file_path = args.file_path;
                let detail = tokio::task::spawn_blocking(move || {
                    git.get_conflict_file_detail(&path, &file_path)
                })
                .await
                .map_err(internal_error)?
                .map_err(internal_error)?;
                serialize(detail)
            }
            DomainCommand::WorkspaceWriteConflictResolution => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct WriteConflictArgs {
                    workspace_id: Uuid,
                    repo_id: Uuid,
                    file_path: String,
                    content: String,
                }
                let args: WriteConflictArgs = parse(args)?;
                let path = self
                    .primary_worktree(args.workspace_id, Some(args.repo_id))
                    .await?;
                let git = self.deployment.git().clone();
                let file_path = args.file_path;
                let content = args.content;
                let result = tokio::task::spawn_blocking(move || {
                    git.write_conflict_resolution(&path, &file_path, &content)
                })
                .await
                .map_err(internal_error)?
                .map_err(internal_error)?;
                serialize(result)
            }
            DomainCommand::WorkspaceRunSetupScript
            | DomainCommand::WorkspaceRunCleanupScript
            | DomainCommand::WorkspaceRunArchiveScript => {
                self.run_workspace_script(command, args).await
            }
            DomainCommand::WorkspaceCreatePr => self.create_workspace_pr_host(args).await,
            DomainCommand::WorkspaceCreateFromPr => self.create_workspace_from_pr_host(args).await,
            other => Err(ApplicationError::internal(format!(
                "product command {} has no host implementation",
                other.as_str()
            ))),
        }
    }

    pub(crate) async fn create_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: CreateWorkspaceArgs = parse(args)?;
        if args.repos.is_empty() {
            return Err(ApplicationError::bad_request(
                "At least one repository is required",
            ));
        }
        let task = Task::find_by_id(&self.pool, args.task_id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found("task not found"))?;
        let agent_working_dir = if args.repos.len() == 1 {
            let repo = Repo::find_by_id(&self.pool, args.repos[0].repo_id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found("repository not found"))?;
            Some(match repo.default_working_dir {
                Some(subdir) => PathBuf::from(&repo.name)
                    .join(subdir)
                    .to_string_lossy()
                    .into_owned(),
                None => repo.name,
            })
        } else {
            None
        };
        let attempt_id = Uuid::new_v4();
        let branch = self
            .deployment
            .container()
            .git_branch_from_workspace(&attempt_id, &task.title)
            .await;
        let workspace = Workspace::create(
            &self.pool,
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
        Workspace::update(
            &self.pool,
            workspace.id,
            None,
            None,
            Some(task.title.as_str()),
        )
        .await
        .map_err(internal_error)?;
        let workspace_repos = args
            .repos
            .iter()
            .map(|repo| CreateWorkspaceRepo {
                repo_id: repo.repo_id,
                target_branch: repo.target_branch.clone(),
            })
            .collect::<Vec<_>>();
        WorkspaceRepo::create_many(&self.pool, workspace.id, &workspace_repos)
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
        let session = Session::create(
            &self.pool,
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

    async fn update_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: UpdateWorkspaceArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let archiving = args.archived == Some(true) && !workspace.archived;
        Workspace::update(
            &self.pool,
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

    async fn delete_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: DeleteWorkspaceArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        self.deployment
            .container()
            .remove(&workspace, args.delete_branches.unwrap_or(false))
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    async fn attention_inbox(&self) -> Result<Value, ApplicationError> {
        let pending: Vec<(Uuid, &'static str)> = {
            let runtime_states = self.conversations.runtime_states.lock().await;
            runtime_states
                .iter()
                .filter_map(|(session_id, runtime)| {
                    if runtime.pending_permission_id.is_some() {
                        Some((*session_id, "PENDING_PERMISSION"))
                    } else if runtime.pending_question_id.is_some() {
                        Some((*session_id, "PENDING_QUESTION"))
                    } else {
                        None
                    }
                })
                .collect()
        };
        let pending_ids: Vec<Uuid> = pending.iter().map(|(id, _)| *id).collect();
        let (pending_contexts, failed, in_review, dismissed) = tokio::try_join!(
            attention_model::session_contexts(&self.pool, &pending_ids),
            attention_model::failed_last_turns(&self.pool),
            attention_model::sessions_in_review(&self.pool),
            attention_model::dismissals(&self.pool),
        )
        .map_err(internal_error)?;
        let dismissed: std::collections::HashMap<_, _> = dismissed
            .into_iter()
            .map(|row| ((row.kind, row.session_id), row.happened_at_ms))
            .collect();
        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let contexts: std::collections::HashMap<_, _> = pending_contexts
            .into_iter()
            .map(|row| (row.session_id, row))
            .collect();
        for (session_id, kind) in pending {
            if let Some(row) = contexts.get(&session_id)
                && seen.insert(session_id)
            {
                items.push(attention_item(kind, row));
            }
        }
        for row in failed {
            if !seen.insert(row.session_id) {
                continue;
            }
            let kind = if row.turn_status.as_deref() == Some("interrupted") {
                "TURN_INTERRUPTED"
            } else {
                "TURN_FAILED"
            };
            items.push(attention_item(kind, &row));
        }
        for row in in_review {
            if seen.insert(row.session_id) {
                items.push(attention_item("IN_REVIEW", &row));
            }
        }
        // A dismissal covers one occurrence: a newer `happenedAtMs` for the
        // same (kind, session) is a fresh event the user has not seen.
        items.retain(|item| {
            let Some(kind) = item.get("kind").and_then(Value::as_str) else {
                return true;
            };
            let Some(session_id) = item.get("sessionId").and_then(Value::as_str) else {
                return true;
            };
            let Ok(session_id) = Uuid::parse_str(session_id) else {
                return true;
            };
            let Some(dismissed_at_ms) = dismissed.get(&(kind.to_string(), session_id)) else {
                return true;
            };
            let happened_at_ms = item.get("happenedAtMs").and_then(Value::as_i64);
            match (happened_at_ms, dismissed_at_ms) {
                (Some(current), Some(seen)) => current > *seen,
                _ => false,
            }
        });
        let blocking_count = items
            .iter()
            .filter(|item| {
                matches!(
                    item.get("kind").and_then(Value::as_str),
                    Some("PENDING_PERMISSION" | "PENDING_QUESTION")
                )
            })
            .count();
        Ok(json!({
            "items": items,
            "blockingCount": blocking_count,
        }))
    }

    async fn attention_inbox_dismiss(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: AttentionDismissArgs = parse(args)?;
        // A pending permission/question means an agent is blocked right now.
        // Hiding it would hide work that must be acted on, so it is not
        // dismissible; the user has to answer or approve it.
        if matches!(
            args.kind,
            AttentionItemKind::PendingPermission | AttentionItemKind::PendingQuestion
        ) {
            return Err(ApplicationError::bad_request(
                "blocking attention items cannot be dismissed",
            ));
        }
        attention_model::dismiss(
            &self.pool,
            args.kind.as_str(),
            args.session_id,
            args.happened_at_ms,
        )
        .await
        .map_err(internal_error)?;
        Ok(Value::Null)
    }

    async fn workspace_git_read(
        &self,
        command: DomainCommand,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let path = self.primary_worktree_from_value(&args).await?;
        let workspace_id = workspace_id_from_value(&args)?;
        let workspace = self.require_workspace(workspace_id).await?;
        let repo = self.primary_repo(workspace_id).await?;
        match command {
            DomainCommand::WorkspaceBranchStatus => self.workspace_branch_status_all(args).await,
            DomainCommand::WorkspaceCommitHistory => {
                let target = self.workspace_repo_target(&workspace, &repo).await?;
                self.git_read(repo.path.clone(), move |git, path| {
                    git.get_branch_commit_messages(path, &workspace.branch, &target)
                })
                .await
            }
            DomainCommand::WorkspaceCommitGraph => {
                let target = self.workspace_repo_target(&workspace, &repo).await?;
                let max_commits = args
                    .get("maxCommits")
                    .or_else(|| args.get("max_commits"))
                    .and_then(Value::as_u64)
                    .unwrap_or(100) as usize;
                self.git_read(path, move |git, path| {
                    git.get_commit_graph(path, &workspace.branch, &target, max_commits)
                })
                .await
            }
            DomainCommand::WorkspaceCommitDiffs => {
                let sha = args
                    .get("sha")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ApplicationError::bad_request("sha is required"))?
                    .to_string();
                self.git_read(path, move |git, path| {
                    git.get_diffs(
                        git::DiffTarget::Commit {
                            repo_path: path,
                            commit_sha: &sha,
                        },
                        None,
                    )
                })
                .await
            }
            _ => Ok(Value::Null),
        }
    }

    async fn workspace_git_write(
        &self,
        args: Value,
        op: impl FnOnce(
            &git::GitService,
            &std::path::Path,
            &Workspace,
            &Repo,
            &str,
        ) -> Result<(), git::GitServiceError>
        + Send
        + 'static,
    ) -> Result<Value, ApplicationError> {
        let workspace_id = workspace_id_from_value(&args)?;
        let repo_id = args
            .get("repoId")
            .or_else(|| args.get("repo_id"))
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok());
        let workspace = self.require_workspace(workspace_id).await?;
        let repo = match repo_id {
            Some(repo_id) => Repo::find_by_id(&self.pool, repo_id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found("repository not found"))?,
            None => self.primary_repo(workspace_id).await?,
        };
        let target = self.workspace_repo_target(&workspace, &repo).await?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id,
                repo_id: repo.id,
            })
            .await?;
        let git = self.deployment.git().clone();
        tokio::task::spawn_blocking(move || op(&git, &path, &workspace, &repo, &target))
            .await
            .map_err(internal_error)?
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    async fn resolve_workspace_git_context(
        &self,
        args: &Value,
    ) -> Result<(Workspace, Repo, String, std::path::PathBuf), ApplicationError> {
        let workspace_id = workspace_id_from_value(args)?;
        let repo_id = args
            .get("repoId")
            .or_else(|| args.get("repo_id"))
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok());
        let workspace = self.require_workspace(workspace_id).await?;
        let repo = match repo_id {
            Some(repo_id) => Repo::find_by_id(&self.pool, repo_id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found("repository not found"))?,
            None => self.primary_repo(workspace_id).await?,
        };
        let target = self.workspace_repo_target(&workspace, &repo).await?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id,
                repo_id: repo.id,
            })
            .await?;
        Ok((workspace, repo, target, path))
    }

    async fn push_workspace_branch(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PushWorkspaceArgs = parse(args)?;
        let force = args.force.unwrap_or(false);
        let (workspace, _repo, _target, path) = self
            .resolve_workspace_git_context(&json!({
                "workspaceId": args.workspace_id,
                "repoId": args.repo_id,
            }))
            .await?;
        let git = self.deployment.git().clone();
        let branch = workspace.branch.clone();
        tokio::task::spawn_blocking(move || git.push_to_remote(&path, &branch, force))
            .await
            .map_err(|error| ApplicationError::internal(error.to_string()))?
            .map_err(|error| map_push_workspace_error(error, force))?;
        Ok(Value::Null)
    }

    async fn pull_workspace_branch(&self, args: Value) -> Result<Value, ApplicationError> {
        let (_workspace, _repo, _target, path) = self.resolve_workspace_git_context(&args).await?;
        let git = self.deployment.git().clone();
        let result = tokio::task::spawn_blocking(move || git.pull(&path))
            .await
            .map_err(|error| ApplicationError::internal(error.to_string()))?
            .map_err(internal_error)?;
        serialize(result)
    }

    async fn pull_repo(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoWorktreeArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        let git = self.deployment.git().clone();
        let result = tokio::task::spawn_blocking(move || git.pull(&path))
            .await
            .map_err(|error| ApplicationError::internal(error.to_string()))?
            .map_err(internal_error)?;
        serialize(result)
    }

    async fn rebase_back_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let (workspace, repo, target, path) = self.resolve_workspace_git_context(&args).await?;
        let git = self.deployment.git().clone();
        let branch = workspace.branch.clone();
        let repo_path = repo.path.clone();
        let target_for_error = target.clone();
        match tokio::task::spawn_blocking(move || {
            git.rebase_back(&repo_path, &path, &branch, &target, "")
        })
        .await
        .map_err(|error| ApplicationError::internal(error.to_string()))?
        {
            Ok(_) => serialize(json!({ "error": null })),
            Err(git::GitServiceError::MergeConflicts {
                message,
                conflicted_files,
            }) => serialize(json!({
                "error": {
                    "type": "merge_conflicts",
                    "message": message,
                    "op": "rebase",
                    "conflicted_files": conflicted_files,
                    "target_branch": target_for_error,
                }
            })),
            Err(git::GitServiceError::RebaseInProgress) => serialize(json!({
                "error": { "type": "rebase_in_progress" }
            })),
            Err(error) => Err(internal_error(error)),
        }
    }

    async fn rebase_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RebaseWorkspaceArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let repo = match args.repo_id {
            Some(repo_id) => Repo::find_by_id(&self.pool, repo_id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found("repository not found"))?,
            None => self.primary_repo(args.workspace_id).await?,
        };
        let fallback = self.workspace_repo_target(&workspace, &repo).await?;
        let old_base = args
            .old_base_branch
            .clone()
            .unwrap_or_else(|| fallback.clone());
        let new_base = args
            .new_base_branch
            .clone()
            .unwrap_or_else(|| fallback.clone());
        let git = self.deployment.git().clone();
        let repo_path_for_check = repo.path.clone();
        let new_base_for_check = new_base.clone();
        let branch_exists = tokio::task::spawn_blocking(move || {
            git.check_branch_exists(&repo_path_for_check, &new_base_for_check)
        })
        .await
        .map_err(internal_error)?
        .map_err(internal_error)?;
        if !branch_exists {
            return Err(ApplicationError::bad_request(format!(
                "Branch '{new_base}' does not exist in the repository"
            )));
        }
        WorkspaceRepo::update_target_branch(&self.pool, workspace.id, repo.id, &new_base)
            .await
            .map_err(internal_error)?;
        let path = self
            .worktree_path(WorkspaceRepoArgs {
                workspace_id: args.workspace_id,
                repo_id: repo.id,
            })
            .await?;
        let git = self.deployment.git().clone();
        let branch = workspace.branch.clone();
        let repo_path = repo.path.clone();
        let new_base_for_error = new_base.clone();
        match tokio::task::spawn_blocking(move || {
            git.rebase_branch(&repo_path, &path, &new_base, &old_base, &branch)
        })
        .await
        .map_err(|error| ApplicationError::internal(error.to_string()))?
        {
            Ok(_) => serialize(json!({ "error": null })),
            Err(git::GitServiceError::MergeConflicts {
                message,
                conflicted_files,
            }) => serialize(json!({
                "error": {
                    "type": "merge_conflicts",
                    "message": message,
                    "op": "rebase",
                    "conflicted_files": conflicted_files,
                    "target_branch": new_base_for_error,
                }
            })),
            Err(git::GitServiceError::RebaseInProgress) => serialize(json!({
                "error": { "type": "rebase_in_progress" }
            })),
            Err(error) => Err(internal_error(error)),
        }
    }

    async fn workspace_repo_target(
        &self,
        workspace: &Workspace,
        repo: &Repo,
    ) -> Result<String, ApplicationError> {
        Ok(
            WorkspaceRepo::find_by_workspace_and_repo_id(&self.pool, workspace.id, repo.id)
                .await
                .map_err(internal_error)?
                .map(|row| row.target_branch)
                .filter(|branch| !branch.is_empty())
                .unwrap_or_else(|| workspace.branch.clone()),
        )
    }

    async fn repo_git_write(
        &self,
        args: Value,
        op: impl FnOnce(&git::GitService, &std::path::Path) -> Result<(), git::GitServiceError>
        + Send
        + 'static,
    ) -> Result<Value, ApplicationError> {
        let args: RepoWorktreeArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_write(path, op).await
    }

    async fn resolve_commit_target(
        &self,
        args: Value,
    ) -> Result<(PathBuf, String), ApplicationError> {
        let args: CommitArgs = parse(args)?;
        let path = if let Some(workspace_id) = args.workspace_id {
            self.primary_worktree(workspace_id, args.repo_id).await?
        } else if let Some(repo_id) = args.repo_id {
            self.resolve_repo_worktree_path(repo_id, args.worktree_path.as_deref())
                .await?
        } else {
            return Err(ApplicationError::bad_request("workspace or repo required"));
        };
        let sha = args
            .sha
            .or(args.commit_hash)
            .ok_or_else(|| ApplicationError::bad_request("sha required"))?;
        Ok((path, sha))
    }

    async fn commit_read(&self, args: Value) -> Result<Value, ApplicationError> {
        let (path, sha) = self.resolve_commit_target(args).await?;
        self.git_read(path, move |git, path| git.get_commit_detail(path, &sha))
            .await
    }

    async fn repo_commit_diffs(&self, args: Value) -> Result<Value, ApplicationError> {
        let (path, sha) = self.resolve_commit_target(args).await?;
        self.git_read(path, move |git, path| {
            git.get_diffs(
                git::DiffTarget::Commit {
                    repo_path: path,
                    commit_sha: &sha,
                },
                None,
            )
        })
        .await
    }

    async fn stash_op(
        &self,
        args: Value,
        op: fn(&git::GitService, &std::path::Path, usize) -> Result<(), git::GitServiceError>,
    ) -> Result<Value, ApplicationError> {
        let args: StashIndexArgs = parse(args)?;
        let path = self
            .primary_worktree(args.workspace_id, args.repo_id)
            .await?;
        let index = args.index.unwrap_or(0);
        self.git_write(path, move |git, path| op(git, path, index))
            .await
    }

    async fn primary_worktree_from_value(&self, args: &Value) -> Result<PathBuf, ApplicationError> {
        let workspace_id = workspace_id_from_value(args)?;
        let repo_id = args
            .get("repoId")
            .or_else(|| args.get("repo_id"))
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok());
        self.primary_worktree(workspace_id, repo_id).await
    }

    pub(crate) async fn primary_worktree(
        &self,
        workspace_id: Uuid,
        repo_id: Option<Uuid>,
    ) -> Result<PathBuf, ApplicationError> {
        let repo_id = match repo_id {
            Some(repo_id) => repo_id,
            None => self.primary_repo(workspace_id).await?.id,
        };
        self.worktree_path(WorkspaceRepoArgs {
            workspace_id,
            repo_id,
        })
        .await
    }

    async fn primary_repo(&self, workspace_id: Uuid) -> Result<Repo, ApplicationError> {
        WorkspaceRepo::find_repos_for_workspace(&self.pool, workspace_id)
            .await
            .map_err(internal_error)?
            .into_iter()
            .next()
            .ok_or_else(|| ApplicationError::not_found("workspace has no repository"))
    }
}

fn map_push_workspace_error(error: git::GitServiceError, force: bool) -> ApplicationError {
    match error {
        git::GitServiceError::GitCLI(git::GitCliError::PushRejected(message)) if !force => {
            ApplicationError::conflict(message).with_detail(json!({
                "type": "force_push_required"
            }))
        }
        other => internal_error(other),
    }
}

fn workspace_id_from_value(args: &Value) -> Result<Uuid, ApplicationError> {
    args.get("workspaceId")
        .or_else(|| args.get("workspace_id"))
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| ApplicationError::bad_request("workspaceId required"))
}

fn current_branch(path: &std::path::Path) -> Result<String, git::GitServiceError> {
    git::GitCli::new()
        .git(path, ["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|value| value.trim().to_owned())
        .map_err(git::GitServiceError::from)
}

fn repo_remote(
    git: &git::GitService,
    path: &std::path::Path,
    name: Option<&str>,
) -> Result<git::GitRemote, ApplicationError> {
    match name {
        Some(name) => Ok(git::GitRemote {
            name: name.to_owned(),
            url: git.get_remote_url(path, name).map_err(internal_error)?,
        }),
        None => git.get_default_remote(path).map_err(internal_error),
    }
}

async fn read_agent_plan_usage(
    pool: Option<&sqlx::SqlitePool>,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: AgentIdArgs = parse_payload_or_value(args)?;
    let agent_id = AgentId::parse(&args.agent_id)
        .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
    let result = match pool {
        Some(pool) => AgentPlanUsageApplicationService::read_with_pool(pool, &agent_id).await,
        None => AgentPlanUsageApplicationService::read(&agent_id).await,
    };
    serialize(result)
}

fn parse_payload_or_value<T: serde::de::DeserializeOwned>(
    args: Value,
) -> Result<T, ApplicationError> {
    if let Some(payload) = args.get("payload") {
        return parse(payload.clone());
    }
    parse(args)
}

const WORKFLOW_SOURCE_MAX_BYTES: usize = 4 * 1024 * 1024;

fn workflow_source_revision(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{:x}", Sha256::digest(content))
}

async fn canonicalize_shared_workflows_dir() -> Result<Option<PathBuf>, ApplicationError> {
    let Some(dir) = shared_workflows_dir() else {
        return Ok(None);
    };
    let resolved = crate::host_ops::resolve_canonical_sandbox_candidate(&dir).await?;
    Ok(Some(resolved))
}

async fn expand_workflow_source_path(
    path: &str,
    create_shared_dir: bool,
) -> Result<PathBuf, ApplicationError> {
    let expanded = if let Some(rel) = path.strip_prefix("~/") {
        if !path.starts_with("~/.dimo/workflows/") {
            return Err(ApplicationError::forbidden(
                "Workflow paths under ~/ must reside inside ~/.dimo/workflows/",
            ));
        }
        let rel_path = Path::new(rel);
        if rel_path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Err(ApplicationError::bad_request(
                "path traversal is not allowed",
            ));
        }
        let home = dirs::home_dir().ok_or_else(|| {
            ApplicationError::internal("Unable to resolve the user home directory")
        })?;
        let expanded = home.join(rel_path);
        if create_shared_dir && let Some(parent) = expanded.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(internal_error)?;
        }
        expanded
    } else {
        crate::host_ops::sanitize_absolute(path)?
    };
    if !expanded
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".dimo-workflow.json"))
    {
        return Err(ApplicationError::bad_request(
            "Workflow source must end with .dimo-workflow.json",
        ));
    }
    Ok(expanded)
}

async fn read_binary_asset_bounded(
    path: &Path,
    max_bytes: Option<u64>,
) -> Result<Value, ApplicationError> {
    use tokio::io::AsyncReadExt;

    let metadata = tokio::fs::metadata(path).await.map_err(internal_error)?;
    let size_bytes = metadata.len();
    let mime_type = mime_type_for_path(path);
    if let Some(max_bytes) = max_bytes {
        if size_bytes > max_bytes {
            return Ok(json!({
                "data_base64": "",
                "base64": "",
                "mime_type": mime_type,
                "size_bytes": size_bytes,
                "too_large": true,
            }));
        }
        let file = tokio::fs::File::open(path).await.map_err(internal_error)?;
        let limit = max_bytes.saturating_add(1);
        let mut bytes = Vec::with_capacity(size_bytes.min(max_bytes) as usize);
        file.take(limit)
            .read_to_end(&mut bytes)
            .await
            .map_err(internal_error)?;
        if bytes.len() as u64 > max_bytes {
            return Ok(json!({
                "data_base64": "",
                "base64": "",
                "mime_type": mime_type,
                "size_bytes": size_bytes.max(bytes.len() as u64),
                "too_large": true,
            }));
        }
        let encoded = BASE64.encode(&bytes);
        return Ok(json!({
            "data_base64": encoded,
            "base64": encoded,
            "mime_type": mime_type,
            "size_bytes": bytes.len() as u64,
            "too_large": false,
        }));
    }
    let bytes = tokio::fs::read(path).await.map_err(internal_error)?;
    let encoded = BASE64.encode(&bytes);
    Ok(json!({
        "data_base64": encoded,
        "base64": encoded,
        "mime_type": mime_type,
        "size_bytes": size_bytes,
        "too_large": false,
    }))
}

impl ServerApplicationDomains {
    async fn resolve_workflow_source_read_path(
        &self,
        path: &str,
    ) -> Result<PathBuf, ApplicationError> {
        let expanded = expand_workflow_source_path(path, false).await?;
        let expanded_str = expanded.to_str().ok_or_else(|| {
            ApplicationError::bad_request("Workflow source path is not valid UTF-8")
        })?;
        self.existing_local_file(expanded_str).await
    }

    async fn resolve_workflow_source_path(
        &self,
        path: &str,
        create_shared_dir: bool,
    ) -> Result<PathBuf, ApplicationError> {
        let expanded = expand_workflow_source_path(path, create_shared_dir).await?;
        let resolved = crate::host_ops::resolve_canonical_sandbox_candidate(&expanded).await?;
        let mut allowed_roots = self.sandbox_roots().await?;
        if let Some(shared_dir) = canonicalize_shared_workflows_dir().await? {
            allowed_roots.push(shared_dir);
        }
        if !allowed_roots.iter().any(|root| resolved.starts_with(root)) {
            return Err(ApplicationError::forbidden(
                "Workflow source path is outside ~/.dimo/workflows and every registered repository or workspace",
            ));
        }

        Ok(utils::path::normalize_windows_extended_path_prefix(
            resolved,
        ))
    }

    async fn read_workflow_source(&self, path: &str) -> Result<Value, ApplicationError> {
        let path = self.resolve_workflow_source_read_path(path).await?;
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|_| ApplicationError::not_found(format!("{}: not found", path.display())))?;
        if bytes.len() > WORKFLOW_SOURCE_MAX_BYTES {
            return Err(ApplicationError::bad_request(
                "Workflow source exceeds 4 MiB",
            ));
        }
        let content = String::from_utf8(bytes.clone())
            .map_err(|_| ApplicationError::bad_request("Workflow source must be UTF-8 JSON"))?;
        Ok(json!({
            "path": path.to_string_lossy(),
            "content": content,
            "revision": workflow_source_revision(&bytes),
        }))
    }

    async fn write_workflow_source(
        &self,
        path: &str,
        content: String,
        expected_revision: Option<&str>,
    ) -> Result<Value, ApplicationError> {
        let resolved_path = self.resolve_workflow_source_path(path, false).await?;
        if content.len() > WORKFLOW_SOURCE_MAX_BYTES {
            return Err(ApplicationError::bad_request(
                "Workflow source exceeds 4 MiB",
            ));
        }
        let parsed: workflows::WorkflowDefinition =
            serde_json::from_str(&content).map_err(|error| {
                ApplicationError::bad_request(format!("Invalid Workflow JSON: {error}"))
            })?;
        workflows::validate_definition(&parsed)
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        let written_name = parsed.name.clone();
        let path = if path.starts_with("~/.dimo/workflows/") {
            self.resolve_workflow_source_path(path, true).await?
        } else {
            resolved_path
        };
        let parent = path.parent().ok_or_else(|| {
            ApplicationError::bad_request("Workflow source has no parent directory")
        })?;
        let parent_is_dir = tokio::fs::metadata(parent)
            .await
            .map(|meta| meta.is_dir())
            .unwrap_or(false);
        if !parent_is_dir {
            return Err(ApplicationError::not_found(format!(
                "Parent directory does not exist: {}",
                parent.display()
            )));
        }
        match (tokio::fs::read(&path).await, expected_revision) {
            (Ok(current), Some(expected)) if workflow_source_revision(&current) != expected => {
                return Err(ApplicationError::conflict(
                    "Workflow source changed outside this editor; reload before saving",
                ));
            }
            (Ok(_), None) => {
                return Err(ApplicationError::conflict(
                    "Existing Workflow source requires expectedRevision",
                ));
            }
            (Err(error), Some(_)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ApplicationError::conflict(
                    "Workflow source was deleted outside this editor",
                ));
            }
            (Err(error), None) if error.kind() == std::io::ErrorKind::NotFound => {}
            (Err(error), _) => return Err(internal_error(error)),
            _ => {}
        }
        let temporary = parent.join(format!(
            ".{}.tmp",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("workflow")
        ));
        tokio::fs::write(&temporary, content.as_bytes())
            .await
            .map_err(internal_error)?;
        tokio::fs::rename(&temporary, &path)
            .await
            .map_err(internal_error)?;
        if let Some(dir) = shared_workflows_dir() {
            let normalized_dir = tokio::fs::canonicalize(&dir)
                .await
                .map(utils::path::normalize_windows_extended_path_prefix)
                .unwrap_or(dir);
            if path.starts_with(&normalized_dir) {
                let path_for_cleanup = path.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    enforce_single_unnamed_draft(&normalized_dir, &path_for_cleanup, &written_name);
                })
                .await;
            }
        }
        Ok(json!({
            "revision": workflow_source_revision(content.as_bytes()),
        }))
    }
}

const CANVAS_VIEWING_MARKER: &str = "dimo.canvas.viewing";

fn shared_workflows_dir() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|home| home.join(".dimo").join("workflows"))
}

fn canvas_focus_path() -> Option<std::path::PathBuf> {
    shared_workflows_dir().map(|dir| dir.join(".canvas-focus.json"))
}

fn is_unnamed_workflow_name(name: &str) -> bool {
    matches!(name.trim(), "" | "新建任务" | "New Task")
}

fn enforce_single_unnamed_draft(dir: &Path, written: &Path, name: &str) {
    if !is_unnamed_workflow_name(name) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let candidate = entry.path();
        if candidate == written {
            continue;
        }
        let Some(file_name) = candidate.file_name().and_then(|item| item.to_str()) else {
            continue;
        };
        if !file_name.ends_with(".dimo-workflow.json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(other_name) = value.get("name").and_then(Value::as_str) else {
            continue;
        };
        if is_unnamed_workflow_name(other_name) {
            let _ = std::fs::remove_file(candidate);
        }
    }
}

fn write_workflow_canvas_focus(args: &WorkflowCanvasFocusArgs) -> Result<Value, ApplicationError> {
    let Some(path) = canvas_focus_path() else {
        return Err(ApplicationError::internal(
            "Unable to resolve the user home directory",
        ));
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(internal_error)?;
    }
    let body = json!({
        "viewing": args.viewing,
        "marker": CANVAS_VIEWING_MARKER,
        "path": args.path,
        "name": args.name,
        "definitionId": args.definition_id,
    });
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&body).map_err(internal_error)?,
    )
    .map_err(internal_error)?;
    Ok(body)
}

fn mime_type_for_path(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

fn attention_item(kind: &str, row: &attention_model::AttentionSessionRow) -> Value {
    json!({
        "kind": kind,
        "sessionId": row.session_id,
        "workspaceId": row.workspace_id,
        "taskId": row.task_id,
        "projectId": row.project_id,
        "projectName": row.project_name,
        "sessionName": row.session_name,
        "agentType": row.agent_type,
        "detail": row.detail,
        "happenedAtMs": row.happened_at.map(|at| at.timestamp_millis()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unsupported_agent_returns_typed_unavailable_not_null() {
        let value = read_agent_plan_usage(None, json!({ "agentId": "gemini" }))
            .await
            .expect("plan usage");
        assert_eq!(
            value,
            json!({
                "type": "UNAVAILABLE",
                "reason": "UNSUPPORTED_AGENT"
            })
        );
    }

    #[tokio::test]
    async fn payload_wrapped_agent_id_is_accepted() {
        let value = read_agent_plan_usage(None, json!({ "payload": { "agentId": "gemini" } }))
            .await
            .expect("plan usage");
        assert_eq!(value["type"], "UNAVAILABLE");
        assert_ne!(value, Value::Null);
    }

    #[test]
    fn unnamed_draft_directory_keeps_a_single_new_task_file() {
        let dir = std::env::temp_dir().join(format!(
            "dimo-unnamed-draft-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let keep = dir.join("新建任务.dimo-workflow.json");
        let extra = dir.join("other.dimo-workflow.json");
        let named = dir.join("ci-fix.dimo-workflow.json");
        std::fs::write(&keep, r#"{"name":"新建任务"}"#).unwrap();
        std::fs::write(&extra, r#"{"name":"New Task"}"#).unwrap();
        std::fs::write(&named, r#"{"name":"CI 修复"}"#).unwrap();
        enforce_single_unnamed_draft(&dir, &keep, "新建任务");
        assert!(keep.exists());
        assert!(!extra.exists());
        assert!(named.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scratch_update_accepts_frontend_nested_payload_wrapper() {
        let args: ScratchWriteArgs<UpdateScratch> = parse(json!({
            "scratchType": "DRAFT_FOLLOW_UP",
            "id": "11111111-1111-1111-1111-111111111111",
            "payload": {
                "payload": {
                    "type": "DRAFT_FOLLOW_UP",
                    "data": {
                        "message": "",
                        "images": [],
                        "executor_config": { "executor": "codex" },
                        "queued": false,
                        "config_overrides": {}
                    }
                }
            }
        }))
        .expect("frontend update_scratch args");
        assert_eq!(args.scratch_type, ScratchType::DraftFollowUp);
        assert!(matches!(
            args.payload.payload,
            db::models::scratch::ScratchPayload::DraftFollowUp(_)
        ));
    }

    #[test]
    fn scratch_create_accepts_frontend_nested_payload_wrapper() {
        let args: ScratchWriteArgs<CreateScratch> = parse(json!({
            "scratchType": "WORKSPACE_NOTES",
            "id": "11111111-1111-1111-1111-111111111111",
            "payload": {
                "payload": {
                    "type": "WORKSPACE_NOTES",
                    "data": { "content": "hello" }
                }
            }
        }))
        .expect("frontend create_scratch args");
        assert_eq!(args.scratch_type, ScratchType::WorkspaceNotes);
        assert!(matches!(
            args.payload.payload,
            db::models::scratch::ScratchPayload::WorkspaceNotes(_)
        ));
    }

    #[test]
    fn push_workspace_error_maps_rejected_non_force_to_structured_force_push_required() {
        let err = map_push_workspace_error(
            git::GitServiceError::GitCLI(git::GitCliError::PushRejected("non-fast-forward".into())),
            false,
        );
        assert_eq!(
            err.envelope().details,
            Some(json!({ "type": "force_push_required" }))
        );

        let forced_err = map_push_workspace_error(
            git::GitServiceError::GitCLI(git::GitCliError::PushRejected(
                "rejected even with force".into(),
            )),
            true,
        );
        assert!(forced_err.envelope().details.is_none());
    }

    #[test]
    fn repo_commit_diffs_returns_diff_array_distinct_from_commit_detail() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = git2::Repository::init(dir.path()).expect("init repo");
        let sig = git2::Signature::now("Test", "test@example.com").expect("sig");
        std::fs::write(dir.path().join("base.txt"), "base\n").expect("write base");
        let mut index = repo.index().expect("index");
        index
            .add_path(std::path::Path::new("base.txt"))
            .expect("add base");
        index.write().expect("write index");
        let base_tree_id = index.write_tree().expect("write base tree");
        let base_tree = repo.find_tree(base_tree_id).expect("find base tree");
        let parent_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "Initial commit", &base_tree, &[])
            .expect("initial commit");
        let parent_commit = repo.find_commit(parent_oid).expect("find parent");

        std::fs::write(dir.path().join("hello.txt"), "hello world\n").expect("write file");
        index
            .add_path(std::path::Path::new("hello.txt"))
            .expect("add");
        index.write().expect("write index");
        let tree_id = index.write_tree().expect("write tree");
        let tree = repo.find_tree(tree_id).expect("find tree");
        let commit_oid = repo
            .commit(
                Some("HEAD"),
                &sig,
                &sig,
                "Add hello.txt",
                &tree,
                &[&parent_commit],
            )
            .expect("commit");
        let sha = commit_oid.to_string();

        let git = git::GitService::new();
        let detail = git
            .get_commit_detail(dir.path(), &sha)
            .expect("commit detail");
        let detail_json = serialize(detail).expect("serialize detail");
        assert!(detail_json.is_object());

        let diffs = git
            .get_diffs(
                git::DiffTarget::Commit {
                    repo_path: dir.path(),
                    commit_sha: &sha,
                },
                None,
            )
            .expect("commit diffs");
        let diffs_json = serialize(diffs).expect("serialize diffs");
        let arr = diffs_json.as_array().expect("diffs must be a JSON array");
        assert_eq!(arr.len(), 1);
    }

    #[test]
    fn pull_result_serializes_non_null_contract() {
        let value = serialize(git::PullResult {
            success: true,
            new_commits: 2,
            error: None,
        })
        .expect("serialize PullResult");
        assert!(value.is_object());
        assert_eq!(value["success"], json!(true));
        assert_eq!(value["new_commits"], json!(2));
        assert_eq!(value["error"], Value::Null);
    }

    #[tokio::test]
    async fn read_binary_asset_bounded_enforces_max_bytes_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("sample.png");
        let payload = vec![0x89u8; 64];
        std::fs::write(&file, &payload).expect("write payload");

        let too_large = read_binary_asset_bounded(&file, Some(32))
            .await
            .expect("too_large response");
        assert_eq!(too_large["too_large"], json!(true));
        assert_eq!(too_large["size_bytes"], json!(64));
        assert_eq!(too_large["data_base64"], json!(""));

        let exact = read_binary_asset_bounded(&file, Some(64))
            .await
            .expect("exact limit response");
        assert_eq!(exact["too_large"], json!(false));
        assert_eq!(exact["size_bytes"], json!(64));
        assert_eq!(exact["data_base64"], json!(BASE64.encode(&payload)));

        let within = read_binary_asset_bounded(&file, Some(128))
            .await
            .expect("within limit response");
        assert_eq!(within["too_large"], json!(false));
        assert_eq!(within["size_bytes"], json!(64));
        assert_eq!(within["mime_type"], json!("image/png"));
        assert_eq!(within["data_base64"], json!(BASE64.encode(&payload)));
    }
}
