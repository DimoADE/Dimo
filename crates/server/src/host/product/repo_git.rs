use std::path::{Path, PathBuf};

use application::ApplicationError;
use db::models::repo::UpdateRepo;
use deployment::Deployment;
use serde::Deserialize;
use serde_json::Value;
use services::services::git_host::{GitHostProvider, GitHostService};
use uuid::Uuid;

use crate::{
    domains::{ServerApplicationDomains, internal_error, parse, serialize},
    host_ops::{RepoIdArgs, RepoWorktreeArgs},
};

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
    pub(super) async fn repo_update(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: UpdateRepoArgs = parse(args)?;
        serialize(
            self.workspace_host_store()
                .update_repo(args.repo_id, &args.payload)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn repo_push(&self, args: Value) -> Result<Value, ApplicationError> {
        self.repo_git_write(args, |git, path| {
            let branch = current_branch(path)?;
            git.push_to_remote(path, &branch, false)
        })
        .await
    }

    pub(super) async fn pull_repo(&self, args: Value) -> Result<Value, ApplicationError> {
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

    pub(super) async fn repo_fetch(&self, args: Value) -> Result<Value, ApplicationError> {
        self.repo_git_write(args, |git, path| git.fetch_all(path))
            .await
    }

    pub(super) async fn repo_remotes(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RepoIdArgs = parse(args)?;
        self.git_read(self.repo_path(args).await?, git::GitService::list_remotes)
            .await
    }

    pub(super) async fn repo_add_remote(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RemoteArgs = parse(args)?;
        let path = self
            .repo_path(RepoIdArgs {
                repo_id: args.repo_id,
            })
            .await?;
        let name = args.name.unwrap_or_else(|| "origin".to_string());
        let url = args.url.unwrap_or_default();
        tokio::task::spawn_blocking(move || git::GitCli::new().add_remote(&path, &name, &url))
            .await
            .map_err(internal_error)?
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn repo_remove_remote(&self, args: Value) -> Result<Value, ApplicationError> {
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

    pub(super) async fn repo_set_remote_url(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RemoteArgs = parse(args)?;
        let path = self
            .repo_path(RepoIdArgs {
                repo_id: args.repo_id,
            })
            .await?;
        let name = args.name.unwrap_or_else(|| "origin".to_string());
        let url = args.url.unwrap_or_default();
        tokio::task::spawn_blocking(move || git::GitCli::new().set_remote_url(&path, &name, &url))
            .await
            .map_err(internal_error)?
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn commit_read(&self, args: Value) -> Result<Value, ApplicationError> {
        let (path, sha) = self.resolve_commit_target(args).await?;
        self.git_read(path, move |git, path| git.get_commit_detail(path, &sha))
            .await
    }

    pub(super) async fn repo_commit_diffs(&self, args: Value) -> Result<Value, ApplicationError> {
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

    pub(super) async fn repo_search(&self, args: Value) -> Result<Value, ApplicationError> {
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
                        Some("settings") => services::services::file_search::SearchMode::Settings,
                        _ => services::services::file_search::SearchMode::TaskForm,
                    },
                )
                .await
                .map_err(ApplicationError::internal)?,
        )
    }

    pub(super) async fn repo_issues(&self, args: Value) -> Result<Value, ApplicationError> {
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

    pub(super) async fn repo_open_prs(&self, args: Value) -> Result<Value, ApplicationError> {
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

    async fn repo_git_write(
        &self,
        args: Value,
        op: impl FnOnce(&git::GitService, &Path) -> Result<(), git::GitServiceError> + Send + 'static,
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
}

fn current_branch(path: &Path) -> Result<String, git::GitServiceError> {
    git::GitCli::new()
        .git(path, ["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|value| value.trim().to_owned())
        .map_err(git::GitServiceError::from)
}

fn repo_remote(
    git: &git::GitService,
    path: &Path,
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
