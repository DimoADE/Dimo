mod preferences_and_assets;
mod records;
mod repo_git;
mod workflow_source;
mod workspace_git;
mod workspace_lifecycle;

#[cfg(test)]
mod tests;

use application::{ApplicationError, DomainCommand};
use db::models::workspace_host_store::WorkspaceHostStore;
use serde_json::Value;

use crate::domains::{ServerApplicationDomains, parse};

impl ServerApplicationDomains {
    pub(crate) fn workspace_host_store(&self) -> WorkspaceHostStore {
        WorkspaceHostStore::new(self.db_service())
    }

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
                self.workspace_initialization_status(args).await
            }
            DomainCommand::WorkspaceCancelInitialization => {
                self.workspace_cancel_initialization(args).await
            }
            DomainCommand::WorkspaceRetryInitialization => {
                self.workspace_retry_initialization(args).await
            }
            DomainCommand::WorkspaceMarkSeen => self.workspace_mark_seen(args).await,
            DomainCommand::WorkspaceChildren => self.workspace_children(args).await,
            DomainCommand::WorkspaceBranchStatus
            | DomainCommand::WorkspaceCommitHistory
            | DomainCommand::WorkspaceCommitGraph
            | DomainCommand::WorkspaceCommitDiffs => self.workspace_git_read(command, args).await,
            DomainCommand::WorkspacePush => self.push_workspace_branch(args).await,
            DomainCommand::WorkspacePull => self.pull_workspace_branch(args).await,
            DomainCommand::WorkspaceFetch => self.fetch_workspace(args).await,
            DomainCommand::WorkspaceMerge => self.merge_workspace(args).await,
            DomainCommand::WorkspaceRebase => self.rebase_workspace(args).await,
            DomainCommand::WorkspaceRebaseBack => self.rebase_back_workspace(args).await,
            DomainCommand::WorkspaceContinueRebase => self.continue_workspace_rebase(args).await,
            DomainCommand::WorkspaceAbortConflicts => self.abort_workspace_conflicts(args).await,
            DomainCommand::WorkspaceStash => self.stash_workspace(args).await,
            DomainCommand::WorkspaceStashList => self.workspace_stash_list(args).await,
            DomainCommand::WorkspaceStashApply => {
                self.stash_op(args, git::GitService::stash_apply).await
            }
            DomainCommand::WorkspaceStashPop => {
                self.stash_op(args, git::GitService::stash_pop).await
            }
            DomainCommand::WorkspaceStashDrop => {
                self.stash_op(args, git::GitService::stash_drop).await
            }
            DomainCommand::WorkspaceRenameBranch => self.rename_workspace_branch(args).await,
            DomainCommand::WorkspaceChangeTargetBranch => {
                self.change_workspace_target_branch(args).await
            }
            DomainCommand::AttentionInboxList => self.attention_inbox().await,
            DomainCommand::ScratchGet => self.scratch_get(args).await,
            DomainCommand::ScratchCreate => self.scratch_create(args).await,
            DomainCommand::ScratchUpdate => self.scratch_update(args).await,
            DomainCommand::ScratchDelete => self.scratch_delete(args).await,
            DomainCommand::TagList => self.tag_list(args).await,
            DomainCommand::TagCreate => self.tag_create(args).await,
            DomainCommand::TagUpdate => self.tag_update(args).await,
            DomainCommand::TagDelete => self.tag_delete(args).await,
            DomainCommand::TaskGet => self.task_get(args).await,
            DomainCommand::TaskCreate => self.task_create(args).await,
            DomainCommand::TaskCreateAndStart => self.create_task_and_start_host(args).await,
            DomainCommand::TaskUpdate => self.task_update(args).await,
            DomainCommand::TaskDelete => self.task_delete(args).await,
            DomainCommand::RepoUpdate => self.repo_update(args).await,
            DomainCommand::RepoPush => self.repo_push(args).await,
            DomainCommand::RepoPull => self.pull_repo(args).await,
            DomainCommand::RepoFetch => self.repo_fetch(args).await,
            DomainCommand::RepoRemotes => self.repo_remotes(args).await,
            DomainCommand::RepoAddRemote => self.repo_add_remote(args).await,
            DomainCommand::RepoRemoveRemote => self.repo_remove_remote(args).await,
            DomainCommand::RepoSetRemoteUrl => self.repo_set_remote_url(args).await,
            DomainCommand::RepoCommitDetail => self.commit_read(args).await,
            DomainCommand::RepoCommitDiffs => self.repo_commit_diffs(args).await,
            DomainCommand::RepoSearch => self.repo_search(args).await,
            DomainCommand::RepoIssues => self.repo_issues(args).await,
            DomainCommand::RepoOpenPrs => self.repo_open_prs(args).await,
            DomainCommand::WorkflowSourceRead => self.workflow_source_read(args).await,
            DomainCommand::WorkflowSourceWrite => self.workflow_source_write(args).await,
            DomainCommand::WorkflowCanvasFocus => self.workflow_canvas_focus(args).await,
            DomainCommand::AgentListLiveTerminals => self.agent_list_live_terminals().await,
            DomainCommand::AgentPlanUsage => self.agent_plan_usage(args).await,
            DomainCommand::FrontendPreferencesGet => self.frontend_preferences_get().await,
            DomainCommand::FrontendPreferencesUpdate => {
                self.frontend_preferences_update(args).await
            }
            DomainCommand::ProjectWorktreeSettingsGet => {
                self.project_worktree_settings_get(args).await
            }
            DomainCommand::ProjectWorktreeSettingsUpdate => {
                self.project_worktree_settings_update(args).await
            }
            DomainCommand::ReadBinaryAsset => self.read_binary_asset(args).await,
            DomainCommand::AutomationUpdateWorkflow => self.automation_update(args).await,
            DomainCommand::WorkspaceContinueConflicts => {
                self.continue_workspace_conflicts(args).await
            }
            DomainCommand::WorkspaceConflictFile => self.workspace_conflict_file(args).await,
            DomainCommand::WorkspaceWriteConflictResolution => {
                self.workspace_write_conflict_resolution(args).await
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
}

pub(super) fn parse_payload_or_value<T: serde::de::DeserializeOwned>(
    args: Value,
) -> Result<T, ApplicationError> {
    if let Some(payload) = args.get("payload") {
        return parse(payload.clone());
    }
    parse(args)
}
