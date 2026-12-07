use std::path::{Path, PathBuf};

use application::{ApplicationError, DomainCommand};
use db::models::{repo::Repo, workspace::Workspace};
use deployment::Deployment;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    domains::{ServerApplicationDomains, internal_error, parse, serialize},
    host_ops::WorkspaceRepoArgs,
};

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
struct ConflictFileArgs {
    workspace_id: Uuid,
    repo_id: Uuid,
    file_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteConflictArgs {
    workspace_id: Uuid,
    repo_id: Uuid,
    file_path: String,
    content: String,
}

impl ServerApplicationDomains {
    pub(super) async fn workspace_git_read(
        &self,
        command: DomainCommand,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        if command == DomainCommand::WorkspaceBranchStatus {
            return self.workspace_branch_status_all(args).await;
        }
        let (workspace, repo, target, path) = self.resolve_workspace_git_context(&args).await?;
        match command {
            DomainCommand::WorkspaceCommitHistory => {
                self.git_read(repo.path.clone(), move |git, path| {
                    git.get_branch_commit_messages(path, &workspace.branch, &target)
                })
                .await
            }
            DomainCommand::WorkspaceCommitGraph => {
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

    pub(super) async fn fetch_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        self.workspace_git_write(args, |git, path, _, _, _| git.fetch_all(path))
            .await
    }

    pub(super) async fn merge_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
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

    pub(super) async fn continue_workspace_rebase(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        self.workspace_git_write(args, |git, path, _, _, _| git.continue_rebase(path))
            .await
    }

    pub(super) async fn abort_workspace_conflicts(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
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

    pub(super) async fn continue_workspace_conflicts(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        self.workspace_git_write(args, |git, path, _, _, _| git.continue_conflicts(path))
            .await
    }

    pub(super) async fn workspace_conflict_file(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ConflictFileArgs = parse(args)?;
        let path = self
            .primary_worktree(args.workspace_id, Some(args.repo_id))
            .await?;
        let git = self.deployment.git().clone();
        let file_path = args.file_path;
        let detail =
            tokio::task::spawn_blocking(move || git.get_conflict_file_detail(&path, &file_path))
                .await
                .map_err(internal_error)?
                .map_err(internal_error)?;
        serialize(detail)
    }

    pub(super) async fn workspace_write_conflict_resolution(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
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

    pub(super) async fn stash_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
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

    pub(super) async fn workspace_stash_list(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let path = self.primary_worktree_from_value(&args).await?;
        self.git_read(path, git::GitService::stash_list).await
    }

    pub(super) async fn stash_op(
        &self,
        args: Value,
        op: fn(&git::GitService, &Path, usize) -> Result<(), git::GitServiceError>,
    ) -> Result<Value, ApplicationError> {
        let args: StashIndexArgs = parse(args)?;
        let path = self
            .primary_worktree(args.workspace_id, args.repo_id)
            .await?;
        let index = args.index.unwrap_or(0);
        self.git_write(path, move |git, path| op(git, path, index))
            .await
    }

    pub(super) async fn rename_workspace_branch(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: RenameBranchArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let path = self
            .primary_worktree(args.workspace_id, args.repo_id)
            .await?;
        let members = db::models::workspace_repo::WorkspaceRepo::find_by_workspace_id(
            &self.pool,
            args.workspace_id,
        )
        .await
        .map_err(internal_error)?;
        let is_primary =
            crate::host_ops::is_primary_workspace_repo(&members, args.repo_id);
        let fallback_old_name = workspace.branch.clone();
        let new_name = args.new_name.clone();
        self.git_write(path, move |git, path| {
            let old_name = if is_primary {
                fallback_old_name.clone()
            } else {
                git.get_current_branch(path)?
            };
            git.rename_local_branch(path, &old_name, &new_name)
        })
        .await?;
        if is_primary {
            self.workspace_host_store()
                .update_workspace_branch_name(args.workspace_id, &args.new_name)
                .await
                .map_err(internal_error)?;
        }
        serialize(json!({ "branch": args.new_name }))
    }

    pub(super) async fn change_workspace_target_branch(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: TargetBranchArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let repo_id = match args.repo_id {
            Some(repo_id) => repo_id,
            None => self.primary_repo(args.workspace_id).await?.id,
        };
        let store = self.workspace_host_store();
        let repo = store
            .find_repo_by_id(repo_id)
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
        store
            .update_workspace_repo_target_branch(args.workspace_id, repo_id, &args.target_branch)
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

    async fn workspace_git_write(
        &self,
        args: Value,
        op: impl FnOnce(
            &git::GitService,
            &Path,
            &Workspace,
            &Repo,
            &str,
        ) -> Result<(), git::GitServiceError>
        + Send
        + 'static,
    ) -> Result<Value, ApplicationError> {
        let (workspace, repo, target, path) = self.resolve_workspace_git_context(&args).await?;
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
    ) -> Result<(Workspace, Repo, String, PathBuf), ApplicationError> {
        let workspace_id = workspace_id_from_value(args)?;
        let repo_id = args
            .get("repoId")
            .or_else(|| args.get("repo_id"))
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok());
        let mut workspace = self.require_workspace(workspace_id).await?;
        let store = self.workspace_host_store();
        let members = store
            .find_repos_with_target_branch_for_workspace(workspace_id)
            .await
            .map_err(internal_error)?;
        let matched_member = match repo_id {
            Some(repo_id) => members.into_iter().find(|member| member.repo.id == repo_id),
            None => members.into_iter().next(),
        };
        if let Some(member) = matched_member {
            let container = self
                .deployment
                .container()
                .ensure_container_exists(&workspace)
                .await
                .map_err(internal_error)?;
            workspace.container_ref = Some(container.clone());
            let path = workspace
                .repo_path_for_workspace_repo(&member)
                .unwrap_or_else(|| PathBuf::from(container));
            return Ok((workspace, member.repo, member.target_branch, path));
        }
        let repo = match repo_id {
            Some(repo_id) => store
                .find_repo_by_id(repo_id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found("repository not found"))?,
            None => return Err(ApplicationError::not_found("workspace has no repository")),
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

    pub(super) async fn push_workspace_branch(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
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

    pub(super) async fn pull_workspace_branch(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let (_workspace, _repo, _target, path) = self.resolve_workspace_git_context(&args).await?;
        let git = self.deployment.git().clone();
        let result = tokio::task::spawn_blocking(move || git.pull(&path))
            .await
            .map_err(|error| ApplicationError::internal(error.to_string()))?
            .map_err(internal_error)?;
        serialize(result)
    }

    pub(super) async fn rebase_back_workspace(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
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

    pub(super) async fn rebase_workspace(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RebaseWorkspaceArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let store = self.workspace_host_store();
        let repo = match args.repo_id {
            Some(repo_id) => store
                .find_repo_by_id(repo_id)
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
        store
            .update_workspace_repo_target_branch(workspace.id, repo.id, &new_base)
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
        Ok(self
            .workspace_host_store()
            .find_workspace_repo(workspace.id, repo.id)
            .await
            .map_err(internal_error)?
            .map(|row| row.target_branch)
            .filter(|branch| !branch.is_empty())
            .unwrap_or_else(|| workspace.branch.clone()))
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
        self.workspace_host_store()
            .find_repos_with_target_branch_for_workspace(workspace_id)
            .await
            .map_err(internal_error)?
            .into_iter()
            .next()
            .map(|member| member.repo)
            .ok_or_else(|| ApplicationError::not_found("workspace has no repository"))
    }
}

pub(super) fn map_push_workspace_error(
    error: git::GitServiceError,
    force: bool,
) -> ApplicationError {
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
