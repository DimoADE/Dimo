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
    pub(crate) fn host_ops<'a>(
        &'a self,
        command: DomainCommand,
        args: Value,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Value, ApplicationError>> + Send + 'a>,
    > {
        match command {
            DomainCommand::ProjectGet => Box::pin(self.get_project(args)),
            DomainCommand::ProjectCreate => Box::pin(self.create_project(args)),
            DomainCommand::ProjectUpdate => Box::pin(self.update_project(args)),
            DomainCommand::ProjectDelete => Box::pin(self.delete_project(args)),
            DomainCommand::ProjectSearchFiles => Box::pin(self.search_project_files(args)),
            DomainCommand::ProjectAddRepository => Box::pin(self.add_project_repository(args)),
            DomainCommand::ProjectDeleteRepository => {
                Box::pin(self.delete_project_repository(args))
            }
            DomainCommand::ProjectPreviewImport => Box::pin(self.preview_project_import(args)),
            DomainCommand::ProjectHide => Box::pin(self.hide_project(args)),
            DomainCommand::ProjectSetParent => Box::pin(self.set_project_parent(args)),
            DomainCommand::ProjectInitGit => Box::pin(self.init_project_git(args)),
            DomainCommand::ProjectGitChildren => Box::pin(self.get_project_git_children(args)),
            DomainCommand::ProjectLinksList => Box::pin(self.get_project_links(args)),
            DomainCommand::ProjectLinkAdd => Box::pin(self.add_project_link(args)),
            DomainCommand::ProjectLinkRemove => Box::pin(self.remove_project_link(args)),
            DomainCommand::ProjectLinksBatchSet => Box::pin(self.set_project_links(args)),
            DomainCommand::RepoList => Box::pin(self.list_repos()),
            DomainCommand::RepoGet => Box::pin(self.get_repo(args)),
            DomainCommand::RepoRegister => Box::pin(self.register_repo(args)),
            DomainCommand::RepoRecent => Box::pin(self.recent_repos()),
            DomainCommand::RepoInit => Box::pin(self.init_repo(args)),
            DomainCommand::RepoCheckPath => Box::pin(self.check_repo_path(args)),
            DomainCommand::RepoClone => Box::pin(self.clone_repo(args)),
            DomainCommand::RepoWorktrees => Box::pin(self.repo_worktrees(args)),
            DomainCommand::RepoBranchDiffs => Box::pin(self.repo_branch_diffs(args)),
            DomainCommand::RepoWorktreeDiffs => Box::pin(self.repo_worktree_diffs(args)),
            DomainCommand::RepoGitStatus => Box::pin(self.repo_git_status(args)),
            DomainCommand::RepoFileDiffs => Box::pin(self.repo_file_diffs(args)),
            DomainCommand::RepoStageFile => Box::pin(self.repo_stage_file(args)),
            DomainCommand::RepoUnstageFile => Box::pin(self.repo_unstage_file(args)),
            DomainCommand::RepoRevertFile => Box::pin(self.repo_revert_file(args)),
            DomainCommand::RepoStageAll => Box::pin(self.repo_stage_all(args)),
            DomainCommand::RepoRevertAll => Box::pin(self.repo_revert_all(args)),
            DomainCommand::RepoCommit => Box::pin(self.repo_commit(args)),
            DomainCommand::RepoGitLog => Box::pin(self.repo_git_log(args)),
            DomainCommand::RepoCheckoutBranch => Box::pin(self.repo_checkout_branch(args)),
            DomainCommand::RepoCreateBranch => Box::pin(self.repo_create_branch(args)),
            DomainCommand::RepoDeleteBranch => Box::pin(self.repo_delete_branch(args)),
            DomainCommand::WorkspaceList => Box::pin(self.list_workspaces(args)),
            DomainCommand::WorkspaceListByProject => {
                Box::pin(self.list_workspaces_by_project(args))
            }
            DomainCommand::WorkspaceGet => Box::pin(self.get_workspace(args)),
            DomainCommand::WorkspaceCount => Box::pin(self.count_workspaces()),
            DomainCommand::WorkspaceRepos => Box::pin(self.workspace_repos(args)),
            DomainCommand::WorkspacePreflightBundle => {
                Box::pin(self.preflight_workspace_bundle(args))
            }
            DomainCommand::WorkspaceAddLinkedRepo => {
                Box::pin(self.add_workspace_linked_repo(args))
            }
            DomainCommand::WorkspaceRepoStatuses => {
                Box::pin(self.get_workspace_repo_statuses(args))
            }
            DomainCommand::WorkspaceBundleDelete => Box::pin(self.delete_workspace_bundle(args)),
            DomainCommand::WorkspaceGitStatus => Box::pin(self.workspace_git_status(args)),
            DomainCommand::WorkspaceStageFile => Box::pin(self.workspace_stage_file(args)),
            DomainCommand::WorkspaceStageAll => Box::pin(self.workspace_stage_all(args)),
            DomainCommand::WorkspaceUnstageFile => Box::pin(self.workspace_unstage_file(args)),
            DomainCommand::WorkspaceRevertFile => Box::pin(self.workspace_revert_file(args)),
            DomainCommand::WorkspaceRevertAll => Box::pin(self.workspace_revert_all(args)),
            DomainCommand::WorkspaceFileDiffs => Box::pin(self.workspace_file_diffs(args)),
            DomainCommand::WorkspaceCommit => Box::pin(self.workspace_commit(args)),
            DomainCommand::WorkspaceGitLog => Box::pin(self.workspace_git_log(args)),
            DomainCommand::WorkspaceCommitDetail => Box::pin(self.workspace_commit_detail(args)),
            DomainCommand::WorkspaceCheckoutBranch => {
                Box::pin(self.workspace_checkout_branch(args))
            }
            DomainCommand::WorkspaceCreateBranch => Box::pin(self.workspace_create_branch(args)),
            DomainCommand::WorkspaceDeleteBranch => Box::pin(self.workspace_delete_branch(args)),
            DomainCommand::SessionList => Box::pin(self.list_sessions(args)),
            DomainCommand::SessionSummaries => Box::pin(self.session_summaries(args)),
            DomainCommand::SessionGet => Box::pin(self.get_session(args)),
            DomainCommand::SessionCreate => Box::pin(self.create_session(args)),
            DomainCommand::SessionCreateProjectRoot => {
                Box::pin(self.create_project_root_session(args))
            }
            DomainCommand::SessionCreateProject => Box::pin(self.create_project_session(args)),
            DomainCommand::SessionEnsureWorkspace => Box::pin(self.ensure_project_workspace(args)),
            DomainCommand::SessionRename => Box::pin(self.rename_session(args)),
            DomainCommand::SessionUpdateWorkspace => Box::pin(self.update_session_workspace(args)),
            DomainCommand::SessionUpdateStatus => Box::pin(self.update_session_status(args)),
            DomainCommand::SessionMarkViewed => Box::pin(self.mark_session_viewed(args)),
            DomainCommand::SessionSetPinned => Box::pin(self.set_session_pinned(args)),
            DomainCommand::SessionDelete => Box::pin(self.delete_session(args)),
            DomainCommand::SessionExtraDirectoriesList => {
                Box::pin(self.get_session_extra_directories(args))
            }
            DomainCommand::SessionExtraDirectoryAdd => {
                Box::pin(self.add_session_extra_directory(args))
            }
            DomainCommand::SessionExtraDirectoryRemove => {
                Box::pin(self.remove_session_extra_directory(args))
            }
            DomainCommand::FileTree => Box::pin(self.file_tree(args)),
            DomainCommand::FileRead => Box::pin(self.read_file(args)),
            DomainCommand::FileSave => Box::pin(self.save_file(args)),
            DomainCommand::FileWriteSshHostFiles => Box::pin(self.write_ssh_host_files(args)),
            DomainCommand::FileDelete => Box::pin(self.delete_file(args)),
            DomainCommand::FileTrash => Box::pin(self.trash_item(args)),
            DomainCommand::FileListChildren => Box::pin(self.list_directory_children(args)),
            DomainCommand::FileReadTruncated => Box::pin(self.read_file_truncated(args)),
            DomainCommand::FileCopy => Box::pin(self.copy_item(args)),
            DomainCommand::FileMove => Box::pin(self.move_item(args)),
            DomainCommand::FileCreateDirectory => Box::pin(self.create_directory(args)),
            DomainCommand::FileSearchText => Box::pin(self.search_workspace_text(args)),
            DomainCommand::FileListDirectory => Box::pin(self.list_directory(args)),
            DomainCommand::FileListGitRepos => Box::pin(self.list_git_repos(args)),
            DomainCommand::FileAtHead => Box::pin(self.file_at_head(args)),
            DomainCommand::TerminalCreate => Box::pin(self.create_terminal(args)),
            DomainCommand::TerminalWrite => Box::pin(self.write_terminal(args)),
            DomainCommand::TerminalResize => Box::pin(self.resize_terminal(args)),
            DomainCommand::TerminalClose => Box::pin(self.close_terminal(args)),
            DomainCommand::TerminalAttach => Box::pin(self.attach_terminal(args)),
            DomainCommand::TerminalSnapshot => Box::pin(self.snapshot_terminal(args)),
            DomainCommand::AgentManagementDetail => Box::pin(self.agent_management_detail(args)),
            DomainCommand::AgentManagementSetEnabled => {
                Box::pin(self.agent_management_set_enabled(args))
            }
            DomainCommand::AgentManagementRefresh => Box::pin(self.agent_management_refresh()),
            other => Box::pin(async move {
                Err(ApplicationError::not_found(format!(
                    "command `{}` is not registered",
                    other.as_str()
                )))
            }),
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
