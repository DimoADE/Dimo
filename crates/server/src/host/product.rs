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

    pub(crate) fn product_command<'a>(
        &'a self,
        command: DomainCommand,
        args: Value,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Value, ApplicationError>> + Send + 'a>,
    > {
        match command {
            DomainCommand::WorkspaceCreate => Box::pin(self.create_workspace(args)),
            DomainCommand::WorkspaceUpdate => Box::pin(self.update_workspace(args)),
            DomainCommand::WorkspaceDelete => Box::pin(self.delete_workspace(args)),
            DomainCommand::WorkspaceInitializationStatus => {
                Box::pin(self.workspace_initialization_status(args))
            }
            DomainCommand::WorkspaceCancelInitialization => {
                Box::pin(self.workspace_cancel_initialization(args))
            }
            DomainCommand::WorkspaceRetryInitialization => {
                Box::pin(self.workspace_retry_initialization(args))
            }
            DomainCommand::WorkspaceMarkSeen => Box::pin(self.workspace_mark_seen(args)),
            DomainCommand::WorkspaceChildren => Box::pin(self.workspace_children(args)),
            DomainCommand::WorkspaceBranchStatus
            | DomainCommand::WorkspaceCommitHistory
            | DomainCommand::WorkspaceCommitGraph
            | DomainCommand::WorkspaceCommitDiffs => {
                Box::pin(self.workspace_git_read(command, args))
            }
            DomainCommand::WorkspacePush => Box::pin(self.push_workspace_branch(args)),
            DomainCommand::WorkspacePull => Box::pin(self.pull_workspace_branch(args)),
            DomainCommand::WorkspaceFetch => Box::pin(self.fetch_workspace(args)),
            DomainCommand::WorkspaceMerge => Box::pin(self.merge_workspace(args)),
            DomainCommand::WorkspaceRebase => Box::pin(self.rebase_workspace(args)),
            DomainCommand::WorkspaceRebaseBack => Box::pin(self.rebase_back_workspace(args)),
            DomainCommand::WorkspaceContinueRebase => {
                Box::pin(self.continue_workspace_rebase(args))
            }
            DomainCommand::WorkspaceAbortConflicts => {
                Box::pin(self.abort_workspace_conflicts(args))
            }
            DomainCommand::WorkspaceStash => Box::pin(self.stash_workspace(args)),
            DomainCommand::WorkspaceStashList => Box::pin(self.workspace_stash_list(args)),
            DomainCommand::WorkspaceStashApply => {
                Box::pin(self.stash_op(args, git::GitService::stash_apply))
            }
            DomainCommand::WorkspaceStashPop => {
                Box::pin(self.stash_op(args, git::GitService::stash_pop))
            }
            DomainCommand::WorkspaceStashDrop => {
                Box::pin(self.stash_op(args, git::GitService::stash_drop))
            }
            DomainCommand::WorkspaceRenameBranch => Box::pin(self.rename_workspace_branch(args)),
            DomainCommand::WorkspaceChangeTargetBranch => {
                Box::pin(self.change_workspace_target_branch(args))
            }
            DomainCommand::AttentionInboxList => Box::pin(self.attention_inbox()),
            DomainCommand::AttentionInboxDismiss => Box::pin(self.attention_inbox_dismiss(args)),
            DomainCommand::GetProjectSummaries => {
                Box::pin(crate::host::project_summary_stream::get_project_summaries(self))
            }
            DomainCommand::SubscribeProjectSummaries => Box::pin(
                crate::host::project_summary_stream::subscribe_project_summaries(self),
            ),
            DomainCommand::ScratchGet => Box::pin(self.scratch_get(args)),
            DomainCommand::ScratchCreate => Box::pin(self.scratch_create(args)),
            DomainCommand::ScratchUpdate => Box::pin(self.scratch_update(args)),
            DomainCommand::ScratchDelete => Box::pin(self.scratch_delete(args)),
            DomainCommand::TagList => Box::pin(self.tag_list(args)),
            DomainCommand::TagCreate => Box::pin(self.tag_create(args)),
            DomainCommand::TagUpdate => Box::pin(self.tag_update(args)),
            DomainCommand::TagDelete => Box::pin(self.tag_delete(args)),
            DomainCommand::TaskGet => Box::pin(self.task_get(args)),
            DomainCommand::TaskCreate => Box::pin(self.task_create(args)),
            DomainCommand::TaskCreateAndStart => Box::pin(self.create_task_and_start_host(args)),
            DomainCommand::TaskUpdate => Box::pin(self.task_update(args)),
            DomainCommand::TaskDelete => Box::pin(self.task_delete(args)),
            DomainCommand::RepoUpdate => Box::pin(self.repo_update(args)),
            DomainCommand::RepoPush => Box::pin(self.repo_push(args)),
            DomainCommand::RepoPull => Box::pin(self.pull_repo(args)),
            DomainCommand::RepoFetch => Box::pin(self.repo_fetch(args)),
            DomainCommand::RepoRemotes => Box::pin(self.repo_remotes(args)),
            DomainCommand::RepoAddRemote => Box::pin(self.repo_add_remote(args)),
            DomainCommand::RepoRemoveRemote => Box::pin(self.repo_remove_remote(args)),
            DomainCommand::RepoSetRemoteUrl => Box::pin(self.repo_set_remote_url(args)),
            DomainCommand::RepoCommitDetail => Box::pin(self.commit_read(args)),
            DomainCommand::RepoCommitDiffs => Box::pin(self.repo_commit_diffs(args)),
            DomainCommand::RepoSearch => Box::pin(self.repo_search(args)),
            DomainCommand::RepoIssues => Box::pin(self.repo_issues(args)),
            DomainCommand::RepoOpenPrs => Box::pin(self.repo_open_prs(args)),
            DomainCommand::WorkflowSourceRead => Box::pin(self.workflow_source_read(args)),
            DomainCommand::WorkflowSourceWrite => Box::pin(self.workflow_source_write(args)),
            DomainCommand::WorkflowCanvasFocus => Box::pin(self.workflow_canvas_focus(args)),
            DomainCommand::AgentListLiveTerminals => Box::pin(self.agent_list_live_terminals()),
            DomainCommand::AgentPlanUsage => Box::pin(self.agent_plan_usage(args)),
            DomainCommand::FrontendPreferencesGet => Box::pin(self.frontend_preferences_get()),
            DomainCommand::FrontendPreferencesUpdate => {
                Box::pin(self.frontend_preferences_update(args))
            }
            DomainCommand::ProjectWorktreeSettingsGet => {
                Box::pin(self.project_worktree_settings_get(args))
            }
            DomainCommand::ProjectWorktreeSettingsUpdate => {
                Box::pin(self.project_worktree_settings_update(args))
            }
            DomainCommand::ReadBinaryAsset => Box::pin(self.read_binary_asset(args)),
            DomainCommand::AutomationUpdateWorkflow => Box::pin(self.automation_update(args)),
            DomainCommand::WorkspaceContinueConflicts => {
                Box::pin(self.continue_workspace_conflicts(args))
            }
            DomainCommand::WorkspaceConflictFile => Box::pin(self.workspace_conflict_file(args)),
            DomainCommand::WorkspaceWriteConflictResolution => {
                Box::pin(self.workspace_write_conflict_resolution(args))
            }
            DomainCommand::WorkspaceRunSetupScript
            | DomainCommand::WorkspaceRunCleanupScript
            | DomainCommand::WorkspaceRunArchiveScript => {
                Box::pin(self.run_workspace_script(command, args))
            }
            DomainCommand::WorkspaceCreatePr => Box::pin(self.create_workspace_pr_host(args)),
            DomainCommand::WorkspaceCreateFromPr => {
                Box::pin(self.create_workspace_from_pr_host(args))
            }
            DomainCommand::DatabaseMaintenanceStats => {
                Box::pin(crate::host::database_maintenance::database_maintenance_stats(self))
            }
            DomainCommand::DatabaseCompactNow => {
                Box::pin(crate::host::database_maintenance::database_compact_now(self))
            }
            other => Box::pin(async move {
                Err(ApplicationError::internal(format!(
                    "product command {} has no host implementation",
                    other.as_str()
                )))
            }),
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
