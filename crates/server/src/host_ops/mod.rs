mod agent_management;
mod file_listing;
mod file_move;
mod file_search;
mod files;
mod project_links;
mod projects;
mod repos;
mod sessions;
mod terminals;
mod workspace_bundle;
mod workspace_creation;
mod workspaces;

#[cfg(test)]
mod tests;

use std::{collections::HashSet, path::PathBuf};

use application::{ApplicationError, DomainCommand};
use db::models::{
    project::Project,
    project_repo::ProjectRepo,
    repo::Repo,
    task::{CreateTask, Task, TaskStatus},
    workspace::{CreateWorkspace, Workspace},
    workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
};
use deployment::Deployment;
pub(crate) use files::{resolve_canonical_sandbox_candidate, sanitize_absolute};
pub(crate) use repos::{RepoIdArgs, RepoWorktreeArgs};
use serde::Deserialize;
use serde_json::Value;
use sessions::ProjectSessionRepoInput;
use uuid::Uuid;
pub(crate) use workspaces::{WorkspaceRepoArgs, is_primary_workspace_repo};
use workspaces::{derive_workspace_seed_title, map_workspace_git_error};

use crate::domains::{ServerApplicationDomains, internal_error};

impl ServerApplicationDomains {
    pub(crate) async fn host_ops(
        &self,
        command: DomainCommand,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        match command {
            DomainCommand::ProjectGet => self.get_project(args).await,
            DomainCommand::ProjectCreate => self.create_project(args).await,
            DomainCommand::ProjectUpdate => self.update_project(args).await,
            DomainCommand::ProjectDelete => self.delete_project(args).await,
            DomainCommand::ProjectSearchFiles => self.search_project_files(args).await,
            DomainCommand::ProjectAddRepository => self.add_project_repository(args).await,
            DomainCommand::ProjectDeleteRepository => self.delete_project_repository(args).await,
            DomainCommand::ProjectPreviewImport => self.preview_project_import(args).await,
            DomainCommand::ProjectHide => self.hide_project(args).await,
            DomainCommand::ProjectSetParent => self.set_project_parent(args).await,
            DomainCommand::ProjectInitGit => self.init_project_git(args).await,
            DomainCommand::ProjectGitChildren => self.get_project_git_children(args).await,
            DomainCommand::ProjectLinksList => self.get_project_links(args).await,
            DomainCommand::ProjectLinkAdd => self.add_project_link(args).await,
            DomainCommand::ProjectLinkRemove => self.remove_project_link(args).await,
            DomainCommand::ProjectLinksBatchSet => self.set_project_links(args).await,
            DomainCommand::RepoList => self.list_repos().await,
            DomainCommand::RepoGet => self.get_repo(args).await,
            DomainCommand::RepoRegister => self.register_repo(args).await,
            DomainCommand::RepoRecent => self.recent_repos().await,
            DomainCommand::RepoInit => self.init_repo(args).await,
            DomainCommand::RepoCheckPath => self.check_repo_path(args).await,
            DomainCommand::RepoClone => self.clone_repo(args).await,
            DomainCommand::RepoWorktrees => self.repo_worktrees(args).await,
            DomainCommand::RepoBranchDiffs => self.repo_branch_diffs(args).await,
            DomainCommand::RepoWorktreeDiffs => self.repo_worktree_diffs(args).await,
            DomainCommand::RepoGitStatus => self.repo_git_status(args).await,
            DomainCommand::RepoFileDiffs => self.repo_file_diffs(args).await,
            DomainCommand::RepoStageFile => self.repo_stage_file(args).await,
            DomainCommand::RepoUnstageFile => self.repo_unstage_file(args).await,
            DomainCommand::RepoRevertFile => self.repo_revert_file(args).await,
            DomainCommand::RepoStageAll => self.repo_stage_all(args).await,
            DomainCommand::RepoRevertAll => self.repo_revert_all(args).await,
            DomainCommand::RepoCommit => self.repo_commit(args).await,
            DomainCommand::RepoGitLog => self.repo_git_log(args).await,
            DomainCommand::RepoCheckoutBranch => self.repo_checkout_branch(args).await,
            DomainCommand::RepoCreateBranch => self.repo_create_branch(args).await,
            DomainCommand::RepoDeleteBranch => self.repo_delete_branch(args).await,
            DomainCommand::WorkspaceList => self.list_workspaces(args).await,
            DomainCommand::WorkspaceListByProject => self.list_workspaces_by_project(args).await,
            DomainCommand::WorkspaceGet => self.get_workspace(args).await,
            DomainCommand::WorkspaceCount => self.count_workspaces().await,
            DomainCommand::WorkspaceRepos => self.workspace_repos(args).await,
            DomainCommand::WorkspacePreflightBundle => self.preflight_workspace_bundle(args).await,
            DomainCommand::WorkspaceAddLinkedRepo => self.add_workspace_linked_repo(args).await,
            DomainCommand::WorkspaceRepoStatuses => self.get_workspace_repo_statuses(args).await,
            DomainCommand::WorkspaceBundleDelete => self.delete_workspace_bundle(args).await,
            DomainCommand::WorkspaceGitStatus => self.workspace_git_status(args).await,
            DomainCommand::WorkspaceStageFile => self.workspace_stage_file(args).await,
            DomainCommand::WorkspaceStageAll => self.workspace_stage_all(args).await,
            DomainCommand::WorkspaceUnstageFile => self.workspace_unstage_file(args).await,
            DomainCommand::WorkspaceRevertFile => self.workspace_revert_file(args).await,
            DomainCommand::WorkspaceRevertAll => self.workspace_revert_all(args).await,
            DomainCommand::WorkspaceFileDiffs => self.workspace_file_diffs(args).await,
            DomainCommand::WorkspaceCommit => self.workspace_commit(args).await,
            DomainCommand::WorkspaceGitLog => self.workspace_git_log(args).await,
            DomainCommand::WorkspaceCommitDetail => self.workspace_commit_detail(args).await,
            DomainCommand::WorkspaceCheckoutBranch => self.workspace_checkout_branch(args).await,
            DomainCommand::WorkspaceCreateBranch => self.workspace_create_branch(args).await,
            DomainCommand::WorkspaceDeleteBranch => self.workspace_delete_branch(args).await,
            DomainCommand::SessionList => self.list_sessions(args).await,
            DomainCommand::SessionSummaries => self.session_summaries(args).await,
            DomainCommand::SessionGet => self.get_session(args).await,
            DomainCommand::SessionCreate => self.create_session(args).await,
            DomainCommand::SessionCreateProjectRoot => self.create_project_root_session(args).await,
            DomainCommand::SessionCreateProject => self.create_project_session(args).await,
            DomainCommand::SessionEnsureWorkspace => self.ensure_project_workspace(args).await,
            DomainCommand::SessionRename => self.rename_session(args).await,
            DomainCommand::SessionUpdateWorkspace => self.update_session_workspace(args).await,
            DomainCommand::SessionUpdateStatus => self.update_session_status(args).await,
            DomainCommand::SessionMarkViewed => self.mark_session_viewed(args).await,
            DomainCommand::SessionSetPinned => self.set_session_pinned(args).await,
            DomainCommand::SessionDelete => self.delete_session(args).await,
            DomainCommand::SessionExtraDirectoriesList => {
                self.get_session_extra_directories(args).await
            }
            DomainCommand::SessionExtraDirectoryAdd => self.add_session_extra_directory(args).await,
            DomainCommand::SessionExtraDirectoryRemove => {
                self.remove_session_extra_directory(args).await
            }
            DomainCommand::FileTree => self.file_tree(args).await,
            DomainCommand::FileRead => self.read_file(args).await,
            DomainCommand::FileSave => self.save_file(args).await,
            DomainCommand::FileWriteSshHostFiles => self.write_ssh_host_files(args).await,
            DomainCommand::FileDelete => self.delete_file(args).await,
            DomainCommand::FileTrash => self.trash_item(args).await,
            DomainCommand::FileListChildren => self.list_directory_children(args).await,
            DomainCommand::FileReadTruncated => self.read_file_truncated(args).await,
            DomainCommand::FileCopy => self.copy_item(args).await,
            DomainCommand::FileMove => self.move_item(args).await,
            DomainCommand::FileCreateDirectory => self.create_directory(args).await,
            DomainCommand::FileSearchText => self.search_workspace_text(args).await,
            DomainCommand::FileListDirectory => self.list_directory(args).await,
            DomainCommand::FileListGitRepos => self.list_git_repos(args).await,
            DomainCommand::FileAtHead => self.file_at_head(args).await,
            DomainCommand::TerminalCreate => self.create_terminal(args).await,
            DomainCommand::TerminalWrite => self.write_terminal(args).await,
            DomainCommand::TerminalResize => self.resize_terminal(args).await,
            DomainCommand::TerminalClose => self.close_terminal(args).await,
            DomainCommand::TerminalAttach => self.attach_terminal(args).await,
            DomainCommand::TerminalSnapshot => self.snapshot_terminal(args).await,
            DomainCommand::AgentManagementDetail => self.agent_management_detail(args).await,
            DomainCommand::AgentManagementSetEnabled => {
                self.agent_management_set_enabled(args).await
            }
            DomainCommand::AgentManagementRefresh => self.agent_management_refresh().await,
            other => Err(ApplicationError::not_found(format!(
                "command `{}` is not registered",
                other.as_str()
            ))),
        }
    }
}

#[derive(Deserialize)]
struct PayloadArgs<T> {
    payload: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PathArgs {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceIdArgs {
    workspace_id: Uuid,
}
