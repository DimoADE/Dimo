use std::path::{Path, PathBuf};

use application::ApplicationError;
use db::models::repo::Repo;
use deployment::Deployment;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::PathArgs;
use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

impl ServerApplicationDomains {
    pub(super) async fn list_repos(&self) -> Result<Value, ApplicationError> {
        serialize(Repo::list_all(&self.pool).await.map_err(internal_error)?)
    }

    pub(super) async fn get_repo(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoIdArgs = parse(args)?;
        serialize(
            self.deployment
                .repo()
                .get_by_id(&self.pool, args.repo_id)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn recent_repos(&self) -> Result<Value, ApplicationError> {
        serialize(
            Repo::list_by_recent_workspace_usage(&self.pool)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn check_repo_path(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PathArgs = parse(args)?;
        let repo = self.deployment.repo().clone();
        let is_git = tokio::task::spawn_blocking(move || repo.is_git_repo_path(&args.path))
            .await
            .map_err(internal_error)?
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(is_git)
    }

    pub(super) async fn register_repo(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RegisterRepoArgs = parse(args)?;
        serialize(
            self.deployment
                .repo()
                .register(&self.pool, &args.path, args.display_name.as_deref())
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn init_repo(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: InitRepoArgs = parse(args)?;
        serialize(
            self.deployment
                .repo()
                .init_repo(
                    &self.pool,
                    self.deployment.git(),
                    &args.parent_path,
                    &args.folder_name,
                )
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn clone_repo(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: CloneRepoArgs = parse(args)?;
        let url = args.clone_url.trim().to_string();
        if url.is_empty() {
            return Err(ApplicationError::bad_request("clone URL cannot be empty"));
        }
        let target = PathBuf::from(&args.target_path);
        let clone_url = url.clone();
        let clone_target = target.clone();
        tokio::task::spawn_blocking(move || {
            git::GitService::clone_repository(&clone_url, &clone_target, None).map(|_| ())
        })
        .await
        .map_err(|error| ApplicationError::internal(error.to_string()))?
        .map_err(internal_error)?;
        serialize(
            self.deployment
                .repo()
                .register(&self.pool, &args.target_path, args.display_name.as_deref())
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn repo_worktrees(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoIdArgs = parse(args)?;
        self.git_read(self.repo_path(args).await?, git::GitService::list_worktrees)
            .await
    }

    pub(super) async fn repo_branch_diffs(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoBranchDiffArgs = parse(args)?;
        let path = self
            .repo_path(RepoIdArgs {
                repo_id: args.repo_id,
            })
            .await?;
        self.git_read(path, move |git, path| {
            git.get_branch_diffs(path, &args.branch, args.base_branch.as_deref())
        })
        .await
    }

    pub(super) async fn repo_worktree_diffs(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoWorktreeArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_read(path, git::GitService::get_worktree_head_diffs)
            .await
    }

    pub(super) async fn repo_git_status(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoWorktreeArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_read(path, git::GitService::get_detailed_status)
            .await
    }

    pub(super) async fn repo_file_diffs(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoWorktreeArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_read(path, git::GitService::get_file_diffs).await
    }

    pub(super) async fn repo_stage_file(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoFileArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_write(path, move |git, path| git.stage_file(path, &args.file_path))
            .await
    }

    pub(super) async fn repo_unstage_file(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoFileArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_write(path, move |git, path| {
            git.unstage_file(path, &args.file_path)
        })
        .await
    }

    pub(super) async fn repo_revert_file(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoFileArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_write(path, move |git, path| {
            git.revert_file(path, &args.file_path)
        })
        .await
    }

    pub(super) async fn repo_stage_all(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoWorktreeArgs = parse(args)?;
        self.git_write(
            self.resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
                .await?,
            git::GitService::stage_all,
        )
        .await
    }

    pub(super) async fn repo_revert_all(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoWorktreeArgs = parse(args)?;
        self.git_write(
            self.resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
                .await?,
            git::GitService::revert_all,
        )
        .await
    }

    pub(super) async fn repo_commit(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoCommitArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_write(path, move |git, path| {
            git.commit_changes(path, &args.message)
        })
        .await
    }

    pub(super) async fn repo_git_log(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoLogArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_read(path, move |git, path| {
            git.get_log_status_with_options(path, args.branches.as_deref(), args.max_count)
        })
        .await
    }

    pub(super) async fn repo_checkout_branch(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: RepoBranchArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_write(path, move |git, path| {
            git.checkout_branch(path, &args.branch)
        })
        .await
    }

    pub(super) async fn repo_create_branch(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoBranchArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        self.git_write(path, move |git, path| {
            git.create_branch(path, &args.branch, args.from_ref.as_deref())
        })
        .await
    }

    pub(super) async fn repo_delete_branch(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoBranchArgs = parse(args)?;
        let path = self
            .resolve_repo_worktree_path(args.repo_id, args.worktree_path.as_deref())
            .await?;
        let branch = args.branch;
        tokio::task::spawn_blocking(move || {
            git::GitCli::new().git(&path, ["branch", "-D", &branch])
        })
        .await
        .map_err(internal_error)?
        .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(crate) async fn git_read<T: serde::Serialize + Send + 'static>(
        &self,
        path: PathBuf,
        op: impl FnOnce(&git::GitService, &Path) -> Result<T, git::GitServiceError> + Send + 'static,
    ) -> Result<Value, ApplicationError> {
        let git = self.deployment.git().clone();
        let value = tokio::task::spawn_blocking(move || op(&git, &path))
            .await
            .map_err(internal_error)?
            .map_err(internal_error)?;
        serialize(value)
    }

    pub(crate) async fn git_write(
        &self,
        path: PathBuf,
        op: impl FnOnce(&git::GitService, &Path) -> Result<(), git::GitServiceError> + Send + 'static,
    ) -> Result<Value, ApplicationError> {
        let git = self.deployment.git().clone();
        tokio::task::spawn_blocking(move || op(&git, &path))
            .await
            .map_err(internal_error)?
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(crate) async fn repo_path(&self, args: RepoIdArgs) -> Result<PathBuf, ApplicationError> {
        Ok(self
            .deployment
            .repo()
            .get_by_id(&self.pool, args.repo_id)
            .await
            .map_err(internal_error)?
            .path)
    }

    pub(crate) async fn resolve_repo_worktree_path(
        &self,
        repo_id: Uuid,
        worktree_path: Option<&str>,
    ) -> Result<PathBuf, ApplicationError> {
        let repo_path = self.repo_path(RepoIdArgs { repo_id }).await?;
        let Some(candidate) = worktree_path
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Ok(repo_path);
        };
        let git = self.deployment.git().clone();
        let candidate_path = PathBuf::from(candidate);
        let resolved = tokio::task::spawn_blocking(move || {
            git.resolve_registered_worktree_path(&repo_path, &candidate_path)
        })
        .await
        .map_err(internal_error)?
        .map_err(internal_error)?;
        resolved.ok_or_else(|| {
            ApplicationError::forbidden(
                "worktreePath is not a registered worktree of the requested repository",
            )
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepoIdArgs {
    pub(crate) repo_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterRepoArgs {
    path: String,
    display_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitRepoArgs {
    parent_path: String,
    folder_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloneRepoArgs {
    clone_url: String,
    target_path: String,
    display_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepoWorktreeArgs {
    pub(crate) repo_id: Uuid,
    #[serde(default)]
    pub(crate) worktree_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoBranchDiffArgs {
    repo_id: Uuid,
    #[serde(alias = "branchName")]
    branch: String,
    #[serde(default)]
    base_branch: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoLogArgs {
    repo_id: Uuid,
    #[serde(default)]
    worktree_path: Option<String>,
    #[serde(default)]
    branches: Option<Vec<String>>,
    #[serde(default)]
    max_count: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoFileArgs {
    repo_id: Uuid,
    file_path: String,
    #[serde(default)]
    worktree_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoCommitArgs {
    repo_id: Uuid,
    message: String,
    #[serde(default)]
    worktree_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RepoBranchArgs {
    pub(super) repo_id: Uuid,
    #[serde(alias = "branchName")]
    pub(super) branch: String,
    #[serde(default)]
    pub(super) from_ref: Option<String>,
    #[serde(default)]
    pub(super) worktree_path: Option<String>,
}
