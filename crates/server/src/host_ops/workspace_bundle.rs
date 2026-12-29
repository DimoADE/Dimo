use std::path::{Path, PathBuf};

use application::ApplicationError;
use db::models::{
    conversation_turn::ConversationTurnRecord,
    execution_process::{ExecutionProcess, ExecutionProcessStatus},
    project::Project,
    project_repo::ProjectRepo,
    repo::Repo,
    task::Task,
    workspace::Workspace,
    workspace_repo::{RepoWithTargetBranch, WorkspaceRepo},
};
use deployment::Deployment;
use git::GitService;
use serde::Deserialize;
use serde_json::{Value, json};
use services::services::{
    settings_store::{read_section, write_section},
    workspace_bundle::{
        AddBundleMemberInput, BundleDeleteResult, BundlePreflightIssue, BundlePreflightIssueCode,
        BundlePreflightRepoSpec, BundlePreflightResult, BundlePreflightSeverity,
        LinkedWorktreeRepoInput, WorkspaceBundleError, WorkspaceBundleOrchestrator,
        WorkspaceRepoMemberStatus,
    },
    workspace_lifecycle::{WorkspaceInitialization, workspace_operation},
    worktree_settings::{
        run_project_workspace_create_command, run_project_workspace_delete_command,
    },
};
use sqlx::SqlitePool;
use uuid::Uuid;

use super::ProjectSessionRepoInput;
use crate::{
    domains::{ServerApplicationDomains, internal_error, parse, serialize},
    host::events::{HostEventBus, WORKSPACE_REPOS_CHANGED_EVENT, WorkspaceReposChanged},
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreflightWorkspaceBundleArgs {
    project_id: Uuid,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    base_branch: Option<String>,
    #[serde(default)]
    include_uncommitted: bool,
    #[serde(default)]
    repos: Option<Vec<ProjectSessionRepoInput>>,
    #[serde(default)]
    linked_worktree_repos: Option<Vec<LinkedWorktreeRepoInput>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddWorkspaceLinkedRepoArgs {
    workspace_id: Uuid,
    project_id: Uuid,
    #[serde(default)]
    base_branch: Option<String>,
    #[serde(default)]
    session_id: Option<Uuid>,
    #[serde(default)]
    include_uncommitted: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetWorkspaceRepoStatusesArgs {
    workspace_id: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteWorkspaceBundleArgs {
    workspace_id: Uuid,
    #[serde(default)]
    force: bool,
    #[serde(default)]
    keep_unmerged_branches: Option<bool>,
    #[serde(default)]
    delete_branches: Option<bool>,
}

pub(super) fn map_workspace_bundle_error(error: WorkspaceBundleError) -> ApplicationError {
    match error {
        WorkspaceBundleError::PreflightFailed(result) => {
            let message = WorkspaceBundleError::PreflightFailed(result.clone()).to_string();
            ApplicationError::bad_request(message).with_detail(json!({ "preflight": result }))
        }
        WorkspaceBundleError::MemberAlreadyExists(repo_id, workspace_id) => {
            ApplicationError::conflict(format!(
                "Repository {repo_id} is already a member of workspace {workspace_id}"
            ))
        }
        WorkspaceBundleError::DirtyMembers(members) => ApplicationError::conflict(format!(
            "Cannot delete bundle without force; dirty repositories: {members}"
        ))
        .with_detail(json!({ "type": "dirty_members", "members": members })),
        WorkspaceBundleError::NotAWorktreeWorkspace(_)
        | WorkspaceBundleError::UnsafeWorkspacePath(_)
        | WorkspaceBundleError::InvalidMemberDirName(_)
        | WorkspaceBundleError::EmptyMembers => ApplicationError::bad_request(error.to_string()),
        WorkspaceBundleError::CreateFailed { .. }
        | WorkspaceBundleError::DeleteFailed(_)
        | WorkspaceBundleError::Git(_)
        | WorkspaceBundleError::Database(_)
        | WorkspaceBundleError::Io(_)
        | WorkspaceBundleError::Serde(_)
        | WorkspaceBundleError::TaskJoin(_) => internal_error(error),
    }
}

pub(super) fn emit_workspace_repos_changed(
    events: &HostEventBus,
    workspace_id: Uuid,
    project_id: Option<Uuid>,
    repo_id: Option<Uuid>,
) {
    events.emit(
        WORKSPACE_REPOS_CHANGED_EVENT,
        WorkspaceReposChanged {
            workspace_id,
            project_id,
            repo_id,
        },
    );
}

fn derive_candidate_branch(explicit_branch: Option<&str>, git_branch_prefix: &str) -> String {
    if let Some(branch) = explicit_branch
        .map(str::trim)
        .filter(|branch| !branch.is_empty())
    {
        return branch.to_string();
    }
    let short_id = &Uuid::new_v4().simple().to_string()[..8];
    let prefix = git_branch_prefix.trim().trim_matches('/');
    if prefix.is_empty() {
        format!("worktree-{short_id}")
    } else {
        format!("{prefix}/worktree-{short_id}")
    }
}

pub(super) fn resolve_repo_base_branch_sync(
    git: &GitService,
    repo: &Repo,
    explicit: Option<&str>,
) -> String {
    if let Some(branch) = explicit.map(str::trim).filter(|b| !b.is_empty()) {
        return branch.to_string();
    }
    if let Some(default_branch) = repo
        .default_target_branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        return default_branch.to_string();
    }
    git.get_current_branch(&repo.path).unwrap_or_default()
}

async fn resolve_repo_base_branch(
    git: &GitService,
    repo: &Repo,
    explicit: Option<&str>,
) -> Result<String, ApplicationError> {
    if let Some(branch) = explicit.map(str::trim).filter(|b| !b.is_empty()) {
        return Ok(branch.to_string());
    }
    if let Some(default_branch) = repo
        .default_target_branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        return Ok(default_branch.to_string());
    }
    let git = git.clone();
    let repo = repo.clone();
    tokio::task::spawn_blocking(move || resolve_repo_base_branch_sync(&git, &repo, None))
        .await
        .map_err(internal_error)
}

pub(super) async fn record_initialized_bundle_members(
    container_dir: &Path,
    repo_ids: &[Uuid],
    include_uncommitted: bool,
) -> Result<(), services::services::settings_store::SettingsStoreError> {
    let journal_path = container_dir.join(".dimo-initialization.json");
    let mut initialization: WorkspaceInitialization = read_section(&journal_path, "initialization")
        .await?
        .unwrap_or_default();
    initialization.phase = "ready".into();
    initialization.error = None;
    initialization.include_uncommitted |= include_uncommitted;
    for &repo_id in repo_ids {
        if !initialization.completed_repos.contains(&repo_id) {
            initialization.completed_repos.push(repo_id);
        }
        if !initialization.copied_repos.contains(&repo_id) {
            initialization.copied_repos.push(repo_id);
        }
    }
    write_section(&journal_path, "initialization", &initialization).await
}

async fn workspace_has_active_terminals(
    pty: &local_deployment::pty::PtyService,
    workspace: &Workspace,
    members: &[RepoWithTargetBranch],
) -> Result<bool, ApplicationError> {
    let mut roots = Vec::new();
    if let Some(root) = workspace.container_path() {
        roots.push(std::fs::canonicalize(&root).unwrap_or(root));
    }
    for member in members {
        if let Some(member_path) = workspace.repo_path_for_workspace_repo(member) {
            let canonical = std::fs::canonicalize(&member_path).unwrap_or(member_path);
            if !roots.contains(&canonical) {
                roots.push(canonical);
            }
        }
    }
    for root in &roots {
        if pty.has_running_in_directory(root).map_err(internal_error)? {
            return Ok(true);
        }
    }
    if !roots.is_empty()
        && agents::terminal::agent_terminal_registry()
            .list_live()
            .await
            .iter()
            .any(|terminal| {
                terminal.cwd.as_ref().is_some_and(|cwd| {
                    let canonical_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.clone());
                    roots.iter().any(|root| canonical_cwd.starts_with(root))
                })
            })
    {
        return Ok(true);
    }
    Ok(false)
}

async fn preflight_workspace_bundle_inner(
    pool: &SqlitePool,
    git: &GitService,
    git_branch_prefix: &str,
    args: PreflightWorkspaceBundleArgs,
) -> Result<BundlePreflightResult, ApplicationError> {
    let branch = derive_candidate_branch(args.branch.as_deref(), git_branch_prefix);
    let mut pre_issues: Vec<BundlePreflightIssue> = Vec::new();
    let mut specs: Vec<BundlePreflightRepoSpec> = Vec::new();

    if let Some(explicit_repos) = args.repos.as_deref().filter(|repos| !repos.is_empty()) {
        for (idx, repo_input) in explicit_repos.iter().enumerate() {
            match Repo::find_by_id(pool, repo_input.repo_id)
                .await
                .map_err(internal_error)?
            {
                Some(repo) => {
                    let base_branch = resolve_repo_base_branch(
                        git,
                        &repo,
                        Some(repo_input.target_branch.as_str()),
                    )
                    .await?;
                    specs.push(BundlePreflightRepoSpec {
                        project_id: Some(args.project_id),
                        repo_id: Some(repo.id),
                        display_name: repo.display_name,
                        repo_path: repo.path,
                        base_branch,
                        include_uncommitted: args.include_uncommitted,
                        is_primary: idx == 0,
                    });
                }
                None => pre_issues.push(BundlePreflightIssue {
                    project_id: Some(args.project_id),
                    repo_id: Some(repo_input.repo_id),
                    display_name: repo_input.repo_id.to_string(),
                    code: BundlePreflightIssueCode::DirectoryMissing,
                    severity: BundlePreflightSeverity::Error,
                    message: format!("Repository {} not found", repo_input.repo_id),
                }),
            }
        }
    } else {
        match Project::find_by_id(pool, args.project_id)
            .await
            .map_err(internal_error)?
        {
            None => pre_issues.push(BundlePreflightIssue {
                project_id: Some(args.project_id),
                repo_id: None,
                display_name: args.project_id.to_string(),
                code: BundlePreflightIssueCode::DirectoryMissing,
                severity: BundlePreflightSeverity::Error,
                message: format!("Project {} not found", args.project_id),
            }),
            Some(project) => {
                let project_repos = ProjectRepo::find_repos_for_project(pool, project.id)
                    .await
                    .map_err(internal_error)?;
                if project_repos.is_empty() {
                    pre_issues.push(BundlePreflightIssue {
                        project_id: Some(project.id),
                        repo_id: None,
                        display_name: project.name.clone(),
                        code: BundlePreflightIssueCode::NotAGitRepo,
                        severity: BundlePreflightSeverity::Error,
                        message: format!("Project '{}' has no Git repository", project.name),
                    });
                } else {
                    for (idx, repo) in project_repos.into_iter().enumerate() {
                        let base_branch =
                            resolve_repo_base_branch(git, &repo, args.base_branch.as_deref())
                                .await?;
                        specs.push(BundlePreflightRepoSpec {
                            project_id: Some(project.id),
                            repo_id: Some(repo.id),
                            display_name: repo.display_name,
                            repo_path: repo.path,
                            base_branch,
                            include_uncommitted: args.include_uncommitted,
                            is_primary: idx == 0,
                        });
                    }
                }
            }
        }
    }

    for linked in args.linked_worktree_repos.unwrap_or_default() {
        match Project::find_by_id(pool, linked.project_id)
            .await
            .map_err(internal_error)?
        {
            None => pre_issues.push(BundlePreflightIssue {
                project_id: Some(linked.project_id),
                repo_id: None,
                display_name: linked.project_id.to_string(),
                code: BundlePreflightIssueCode::DirectoryMissing,
                severity: BundlePreflightSeverity::Error,
                message: format!("Linked project {} not found", linked.project_id),
            }),
            Some(project) => {
                let project_repos = ProjectRepo::find_repos_for_project(pool, project.id)
                    .await
                    .map_err(internal_error)?;
                let Some(repo) = project_repos.into_iter().next() else {
                    pre_issues.push(BundlePreflightIssue {
                        project_id: Some(project.id),
                        repo_id: None,
                        display_name: project.name.clone(),
                        code: BundlePreflightIssueCode::NotAGitRepo,
                        severity: BundlePreflightSeverity::Error,
                        message: format!(
                            "Linked project '{}' is not a Git repository",
                            project.name
                        ),
                    });
                    continue;
                };
                let base_branch =
                    resolve_repo_base_branch(git, &repo, linked.base_branch.as_deref()).await?;
                specs.push(BundlePreflightRepoSpec {
                    project_id: Some(project.id),
                    repo_id: Some(repo.id),
                    display_name: repo.display_name,
                    repo_path: repo.path,
                    base_branch,
                    include_uncommitted: linked.include_uncommitted,
                    is_primary: false,
                });
            }
        }
    }

    let mut result = WorkspaceBundleOrchestrator::preflight_bundle(git, &branch, &specs)
        .await
        .map_err(map_workspace_bundle_error)?;
    if !pre_issues.is_empty() {
        pre_issues.extend(result.issues);
        result.issues = pre_issues;
        result.ok = !result
            .issues
            .iter()
            .any(|issue| issue.severity == BundlePreflightSeverity::Error);
    }
    Ok(result)
}

struct AddedLinkedRepoOutcome {
    member_view: RepoWithTargetBranch,
    source_repo: Repo,
    member_dir_name: String,
    worktree_path: PathBuf,
    container_dir: Option<PathBuf>,
}

async fn ensure_workspace_not_actively_running(
    pool: &SqlitePool,
    pty: &local_deployment::pty::PtyService,
    workspace: &Workspace,
    members: &[RepoWithTargetBranch],
) -> Result<(), ApplicationError> {
    if !ConversationTurnRecord::in_flight_conversation_ids_for_workspace(pool, workspace.id)
        .await
        .map_err(internal_error)?
        .is_empty()
        || ExecutionProcess::has_running_non_dev_server_processes_for_workspace(pool, workspace.id)
            .await
            .map_err(internal_error)?
        || workspace_has_active_terminals(pty, workspace, members).await?
    {
        return Err(ApplicationError::conflict(
            "Cannot delete workspace while turns, processes, or terminals are running. Stop them first.",
        ));
    }
    Ok(())
}

const fn resolve_bundle_delete_branches(delete_branches: Option<bool>) -> bool {
    match delete_branches {
        Some(value) => value,
        None => false,
    }
}

async fn add_workspace_linked_repo_inner(
    pool: &SqlitePool,
    git: &GitService,
    workspace: &Workspace,
    args: &AddWorkspaceLinkedRepoArgs,
) -> Result<AddedLinkedRepoOutcome, ApplicationError> {
    let project = Project::find_by_id(pool, args.project_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| {
            ApplicationError::not_found(format!("Project {} not found", args.project_id))
        })?;
    let repo = ProjectRepo::find_repos_for_project(pool, project.id)
        .await
        .map_err(internal_error)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "Project '{}' has no Git repository",
                project.name
            ))
        })?;

    let base_branch = resolve_repo_base_branch(git, &repo, args.base_branch.as_deref()).await?;

    let added = WorkspaceBundleOrchestrator::add_linked_repo_member(
        pool,
        git,
        workspace,
        AddBundleMemberInput {
            repo: repo.clone(),
            source_project_id: Some(project.id),
            base_branch,
            include_uncommitted: args.include_uncommitted,
        },
    )
    .await
    .map_err(map_workspace_bundle_error)?;

    let container_dir = workspace.container_path();
    if let Some(ref dir) = container_dir
        && let Err(error) =
            record_initialized_bundle_members(dir, &[repo.id], args.include_uncommitted).await
    {
        tracing::warn!(
            workspace_id = %workspace.id,
            repo_id = %repo.id,
            %error,
            "failed to update workspace initialization journal after adding linked repo"
        );
    }

    let mut member_repo = repo.clone();
    member_repo.path = added.worktree_path.clone();
    let member_view = RepoWithTargetBranch {
        repo: member_repo,
        target_branch: added.workspace_repo.target_branch,
        member_dir_name: added.workspace_repo.member_dir_name,
        source_project_id: added.workspace_repo.source_project_id,
        is_primary: added.workspace_repo.is_primary,
    };

    Ok(AddedLinkedRepoOutcome {
        member_view,
        source_repo: repo,
        member_dir_name: added.member_dir_name,
        worktree_path: added.worktree_path,
        container_dir,
    })
}

#[allow(clippy::too_many_arguments)]
async fn delete_workspace_bundle_inner(
    pool: &SqlitePool,
    git: &GitService,
    events: &HostEventBus,
    settings_path: &Path,
    workspace: &Workspace,
    force: bool,
    keep_unmerged_branches: bool,
    delete_branches: bool,
) -> Result<BundleDeleteResult, ApplicationError> {
    if workspace.use_worktree && !force {
        let statuses =
            WorkspaceBundleOrchestrator::get_workspace_repo_statuses(pool, git, workspace)
                .await
                .map_err(map_workspace_bundle_error)?;
        let dirty_members: Vec<String> = statuses
            .into_iter()
            .filter(|status| status.exists && status.has_uncommitted_changes)
            .map(|status| status.display_name)
            .collect();
        if !dirty_members.is_empty() {
            return Err(map_workspace_bundle_error(
                WorkspaceBundleError::DirtyMembers(dirty_members.join(", ")),
            ));
        }
    }

    if workspace.use_worktree
        && let Some(workspace_dir) = workspace.container_path()
        && workspace_dir.exists()
    {
        let members =
            WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id)
                .await
                .map_err(internal_error)?;
        for member in &members {
            let member_path = workspace
                .repo_path_for_workspace_repo(member)
                .unwrap_or_else(|| workspace_dir.join(member.effective_dir_name()));
            if !member_path.exists() {
                continue;
            }
            let mut repo_for_hook = member.repo.clone();
            repo_for_hook.name = member.effective_dir_name().to_string();
            let source_project_id = member.source_project_id.unwrap_or(workspace.project_id);
            if let Err(error) = run_project_workspace_delete_command(
                settings_path,
                source_project_id,
                workspace.id,
                &workspace_dir,
                std::slice::from_ref(&repo_for_hook),
            )
            .await
            {
                tracing::warn!(
                    workspace_id = %workspace.id,
                    project_id = %source_project_id,
                    repo_id = %member.repo.id,
                    %error,
                    "best-effort workspace delete command failed for bundle member"
                );
            }
        }
    }

    let result = WorkspaceBundleOrchestrator::delete_bundle(
        pool,
        git,
        workspace,
        force,
        keep_unmerged_branches,
        delete_branches,
    )
    .await
    .map_err(map_workspace_bundle_error)?;

    let mut tx = pool.begin().await.map_err(internal_error)?;
    Task::nullify_children_by_workspace_id(&mut *tx, workspace.id)
        .await
        .map_err(internal_error)?;
    Workspace::delete(&mut *tx, workspace.id)
        .await
        .map_err(internal_error)?;
    tx.commit().await.map_err(internal_error)?;

    emit_workspace_repos_changed(events, workspace.id, Some(workspace.project_id), None);
    Ok(result)
}

impl ServerApplicationDomains {
    pub(super) async fn preflight_workspace_bundle(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: PreflightWorkspaceBundleArgs = parse(args)?;
        let prefix = self
            .deployment
            .config()
            .read()
            .await
            .git_branch_prefix
            .clone();
        let result = preflight_workspace_bundle_inner(
            self.reader_pool(),
            self.deployment.git(),
            &prefix,
            args,
        )
        .await?;
        serialize(result)
    }

    pub(super) async fn add_workspace_linked_repo(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AddWorkspaceLinkedRepoArgs = parse(args)?;
        let outcome = {
            let operation = workspace_operation(args.workspace_id);
            let _guard = operation.write().await;
            let workspace = self.require_workspace(args.workspace_id).await?;
            let outcome = add_workspace_linked_repo_inner(
                self.writer_pool(),
                self.deployment.git(),
                &workspace,
                &args,
            )
            .await?;

            if let Some(copy_files) = outcome
                .source_repo
                .copy_files
                .as_deref()
                .map(str::trim)
                .filter(|files| !files.is_empty())
                && let Err(error) = self
                    .deployment
                    .container()
                    .copy_project_files(
                        &outcome.source_repo.path,
                        &outcome.worktree_path,
                        copy_files,
                    )
                    .await
            {
                tracing::warn!(
                    workspace_id = %workspace.id,
                    repo_id = %outcome.source_repo.id,
                    %error,
                    "best-effort copy_files failed for dynamically added linked repo"
                );
            }

            if let Some(container_dir) = outcome.container_dir.as_deref() {
                let mut repo_for_hook = outcome.source_repo.clone();
                repo_for_hook.name = outcome.member_dir_name.clone();
                if let Err(error) = run_project_workspace_create_command(
                    self.deployment.settings_path(),
                    args.project_id,
                    workspace.id,
                    container_dir,
                    std::slice::from_ref(&repo_for_hook),
                )
                .await
                {
                    tracing::warn!(
                        workspace_id = %workspace.id,
                        project_id = %args.project_id,
                        repo_id = %outcome.source_repo.id,
                        %error,
                        "best-effort workspace create command failed for dynamically added linked repo"
                    );
                }
            }

            emit_workspace_repos_changed(
                &self.events,
                workspace.id,
                Some(args.project_id),
                Some(outcome.source_repo.id),
            );

            outcome
        };

        if let Err(error) = self
            .conversations
            .refresh_workspace_sessions_additional_directories(args.workspace_id)
            .await
        {
            tracing::warn!(
                workspace_id = %args.workspace_id,
                session_id = ?args.session_id,
                %error,
                "failed to refresh additional_directories for live workspace sessions after adding linked repo"
            );
        }

        serialize(outcome.member_view)
    }

    pub(super) async fn get_workspace_repo_statuses(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: GetWorkspaceRepoStatusesArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let statuses: Vec<WorkspaceRepoMemberStatus> =
            WorkspaceBundleOrchestrator::get_workspace_repo_statuses(
                self.reader_pool(),
                self.deployment.git(),
                &workspace,
            )
            .await
            .map_err(map_workspace_bundle_error)?;
        serialize(statuses)
    }

    pub(super) async fn delete_workspace_bundle(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: DeleteWorkspaceBundleArgs = parse(args)?;
        let operation = workspace_operation(args.workspace_id);
        let _guard = operation.write().await;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let members = WorkspaceRepo::find_repos_with_target_branch_for_workspace(
            self.reader_pool(),
            workspace.id,
        )
        .await
        .map_err(internal_error)?;

        // `force` strictly overrides dirty-worktree checks and must never
        // destroy an active running turn, non-dev process, or live terminal.
        ensure_workspace_not_actively_running(
            self.reader_pool(),
            self.deployment.pty(),
            &workspace,
            &members,
        )
        .await?;

        for process in ExecutionProcess::find_running_dev_servers_by_workspace(
            self.reader_pool(),
            workspace.id,
        )
        .await
        .map_err(internal_error)?
        {
            if let Err(error) = self
                .deployment
                .container()
                .stop_execution(&process, ExecutionProcessStatus::Killed)
                .await
            {
                tracing::warn!(
                    workspace_id = %workspace.id,
                    process_id = %process.id,
                    %error,
                    "best-effort stop dev server failed before bundle deletion"
                );
            }
        }

        let default_keep_unmerged = self
            .deployment
            .config()
            .read()
            .await
            .worktree_settings
            .keep_unmerged_branches_on_cleanup;
        let keep_unmerged_branches = args.keep_unmerged_branches.unwrap_or(default_keep_unmerged);
        let delete_branches = resolve_bundle_delete_branches(args.delete_branches);

        let result = delete_workspace_bundle_inner(
            self.writer_pool(),
            self.deployment.git(),
            &self.events,
            self.deployment.settings_path(),
            &workspace,
            args.force,
            keep_unmerged_branches,
            delete_branches,
        )
        .await?;

        serialize(result)
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, str::FromStr};

    use db::models::{
        project::{CreateProject, Project},
        project_repo::ProjectRepo,
        repo::Repo,
        task::{CreateTask, Task, TaskStatus},
        workspace::{CreateWorkspace, Workspace},
        workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
    };
    use git::GitService;
    use serde_json::json;
    use services::services::{
        workspace_bundle::{
            BundleMemberSpec, BundlePreflightIssueCode, BundlePreflightSeverity,
            WorkspaceBundleOrchestrator, compute_bundle_container_dir,
        },
        worktree_manager::WorktreeManager,
    };
    use sqlx::{
        SqlitePool,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    };
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::*;

    async fn setup_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("connect sqlite");
        sqlx::migrate!("../db/migrations")
            .run(&pool)
            .await
            .expect("migrate");
        pool
    }

    fn init_git_repo(dir: &Path, branch: &str) {
        std::fs::create_dir_all(dir).expect("mkdir");
        let git = GitService::new();
        git.initialize_repo_with_main_branch(dir)
            .expect("init repo");
        if branch != "main" {
            let repo = git2::Repository::open(dir).expect("open git repo");
            let head = repo.head().expect("head").peel_to_commit().expect("commit");
            repo.branch(branch, &head, true).expect("branch");
            repo.set_head(&format!("refs/heads/{branch}"))
                .expect("set head");
        }
    }

    async fn create_project_with_repo(
        pool: &SqlitePool,
        name: &str,
        repo_dir: &Path,
        default_branch: Option<&str>,
    ) -> (Project, Repo) {
        let project = Project::create(
            pool,
            &CreateProject {
                name: name.to_string(),
                repositories: Vec::new(),
                parent_project_id: None,
                root_path: repo_dir.to_string_lossy().into_owned(),
            },
            Uuid::new_v4(),
        )
        .await
        .expect("create project");
        let repo =
            ProjectRepo::add_repo_to_project(pool, project.id, &repo_dir.to_string_lossy(), name)
                .await
                .expect("attach repo");
        if let Some(branch) = default_branch {
            sqlx::query("UPDATE repos SET default_target_branch = ? WHERE id = ?")
                .bind(branch)
                .bind(repo.id)
                .execute(pool)
                .await
                .expect("update default_target_branch");
        }
        let repo = Repo::find_by_id(pool, repo.id)
            .await
            .expect("reload repo")
            .expect("repo exists");
        (project, repo)
    }

    #[test]
    fn bundle_args_decode_canonical_camel_case_and_nested_linked_repo_input() {
        let (project_id, linked_id, workspace_id, session_id) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );

        let preflight_camel: PreflightWorkspaceBundleArgs = parse(json!({
            "projectId": project_id, "branch": "dimo/feat", "baseBranch": "main",
            "includeUncommitted": true,
            "linkedWorktreeRepos": [{ "project_id": linked_id, "base_branch": "develop", "include_uncommitted": true }]
        }))
        .expect("camel preflight args with snake_case LinkedWorktreeRepoInput");
        assert_eq!(preflight_camel.project_id, project_id);
        assert!(preflight_camel.include_uncommitted);
        assert_eq!(
            preflight_camel
                .linked_worktree_repos
                .as_ref()
                .expect("linked")[0]
                .project_id,
            linked_id
        );
        assert_eq!(
            preflight_camel
                .linked_worktree_repos
                .as_ref()
                .expect("linked")[0]
                .base_branch
                .as_deref(),
            Some("develop")
        );

        let add_camel: AddWorkspaceLinkedRepoArgs = parse(json!({
            "workspaceId": workspace_id, "projectId": linked_id, "baseBranch": "main",
            "sessionId": session_id, "includeUncommitted": true
        }))
        .expect("camel add args");
        assert_eq!(
            (add_camel.workspace_id, add_camel.session_id),
            (workspace_id, Some(session_id))
        );

        let del_camel: DeleteWorkspaceBundleArgs = parse(json!({
            "workspaceId": workspace_id, "force": true, "keepUnmergedBranches": false, "deleteBranches": true
        }))
        .expect("camel delete args");
        assert_eq!(
            (
                del_camel.force,
                del_camel.keep_unmerged_branches,
                del_camel.delete_branches
            ),
            (true, Some(false), Some(true))
        );

        assert!(
            parse::<DeleteWorkspaceBundleArgs>(json!({ "workspace_id": workspace_id })).is_err(),
            "snake_case outer command field must be rejected"
        );
        assert!(!resolve_bundle_delete_branches(None));
        assert!(resolve_bundle_delete_branches(Some(true)));
        assert!(!resolve_bundle_delete_branches(Some(false)));
    }

    #[tokio::test]
    async fn active_turn_blocks_bundle_deletion_regardless_of_force_flag() {
        let pool = setup_pool().await;
        let temp = TempDir::new().expect("tempdir");
        let repo_dir = temp.path().join("repo");
        init_git_repo(&repo_dir, "main");
        let (project, _repo) =
            create_project_with_repo(&pool, "Repo", &repo_dir, Some("main")).await;

        let task = Task::create(
            &pool,
            &CreateTask {
                project_id: project.id,
                title: "Active turn guard".to_string(),
                description: None,
                status: Some(TaskStatus::Todo),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .expect("create task");
        let workspace = Workspace::create(
            &pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: "dimo/active-guard".to_string(),
                container_ref: Some(repo_dir.to_string_lossy().into_owned()),
                use_worktree: true,
                agent_working_dir: Some("repo".to_string()),
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .expect("create workspace");

        let pty = local_deployment::pty::PtyService::new();
        ensure_workspace_not_actively_running(&pool, &pty, &workspace, &[])
            .await
            .expect("idle workspace may be deleted");

        let session_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO sessions (id, workspace_id, executor) VALUES (?, ?, 'claude_code')",
        )
        .bind(session_id)
        .bind(workspace.id)
        .execute(&pool)
        .await
        .expect("insert session");
        let turn_id = Uuid::new_v4();
        ConversationTurnRecord::create_pending(
            &pool,
            turn_id,
            db::models::conversation_turn::CreateConversationTurn {
                conversation_id: session_id,
                prompt_id: None,
                text_preview: Some("running turn"),
                input_blocks_json: "[]",
            },
        )
        .await
        .expect("insert active turn");

        let err = ensure_workspace_not_actively_running(&pool, &pty, &workspace, &[])
            .await
            .expect_err("running turn must block bundle deletion even when force=true");
        assert_eq!(err.envelope().code, remote_protocol::ErrorCode::Conflict);
    }

    #[tokio::test]
    async fn preflight_aggregates_missing_and_non_git_projects_without_fail_fast() {
        let pool = setup_pool().await;
        let temp = TempDir::new().expect("tempdir");
        let primary_dir = temp.path().join("primary");
        init_git_repo(&primary_dir, "main");
        let (primary_project, _primary_repo) =
            create_project_with_repo(&pool, "Primary", &primary_dir, Some("main")).await;

        let non_git_project = Project::create(
            &pool,
            &CreateProject {
                name: "DocsOnly".to_string(),
                repositories: Vec::new(),
                parent_project_id: None,
                root_path: temp.path().join("docs-only").to_string_lossy().into_owned(),
            },
            Uuid::new_v4(),
        )
        .await
        .expect("create non-git project");
        let missing_project_id = Uuid::new_v4();

        let git = GitService::new();
        let result = preflight_workspace_bundle_inner(
            &pool,
            &git,
            "dimo",
            PreflightWorkspaceBundleArgs {
                project_id: primary_project.id,
                branch: Some("dimo/test-bundle".to_string()),
                base_branch: Some("nonexistent-branch".to_string()),
                include_uncommitted: false,
                repos: None,
                linked_worktree_repos: Some(vec![
                    LinkedWorktreeRepoInput {
                        project_id: missing_project_id,
                        base_branch: Some("main".to_string()),
                        include_uncommitted: false,
                    },
                    LinkedWorktreeRepoInput {
                        project_id: non_git_project.id,
                        base_branch: Some("main".to_string()),
                        include_uncommitted: false,
                    },
                ]),
            },
        )
        .await
        .expect("preflight result");

        assert!(!result.ok);
        let codes: Vec<BundlePreflightIssueCode> = result.issues.iter().map(|i| i.code).collect();
        assert!(codes.contains(&BundlePreflightIssueCode::DirectoryMissing));
        assert!(codes.contains(&BundlePreflightIssueCode::NotAGitRepo));
        assert!(codes.contains(&BundlePreflightIssueCode::BaseBranchMissing));
        assert_eq!(
            result
                .issues
                .iter()
                .filter(|issue| issue.severity == BundlePreflightSeverity::Error)
                .count(),
            3
        );
    }

    #[tokio::test]
    async fn add_linked_repo_and_delete_bundle_emit_events_and_clean_db() {
        let pool = setup_pool().await;
        let temp = TempDir::new().expect("tempdir");
        let worktree_base = WorktreeManager::get_worktree_base_dir();
        let (repo_a_dir, repo_b_dir) = (temp.path().join("repo-a"), temp.path().join("repo-b"));
        init_git_repo(&repo_a_dir, "main");
        init_git_repo(&repo_b_dir, "main");

        let (project_a, repo_a) =
            create_project_with_repo(&pool, "RepoA", &repo_a_dir, Some("main")).await;
        let (project_b, repo_b) =
            create_project_with_repo(&pool, "RepoB", &repo_b_dir, Some("main")).await;

        let task = Task::create(
            &pool,
            &CreateTask {
                project_id: project_a.id,
                title: "Bundle test".to_string(),
                description: None,
                status: Some(TaskStatus::Todo),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .expect("create task");
        let workspace_id = Uuid::new_v4();
        let container_dir =
            compute_bundle_container_dir(&worktree_base, "bundle-test", workspace_id);
        let branch = format!("dimo/test-{}", &workspace_id.simple().to_string()[..8]);
        let workspace = Workspace::create(
            &pool,
            &CreateWorkspace {
                project_id: project_a.id,
                parent_workspace_id: None,
                branch,
                container_ref: Some(container_dir.to_string_lossy().into_owned()),
                use_worktree: true,
                agent_working_dir: Some("repo-a".to_string()),
            },
            workspace_id,
            task.id,
        )
        .await
        .expect("create workspace");
        WorkspaceRepo::create_many_members(
            &pool,
            workspace.id,
            &[CreateWorkspaceRepoMember {
                repo_id: repo_a.id,
                target_branch: "main".to_string(),
                member_dir_name: Some("repo-a".to_string()),
                source_project_id: Some(project_a.id),
                is_primary: true,
            }],
        )
        .await
        .expect("insert primary member");

        let git = GitService::new();
        WorkspaceBundleOrchestrator::create_bundle(
            &pool,
            &git,
            &workspace,
            &container_dir,
            &[BundleMemberSpec {
                repo: repo_a.clone(),
                source_project_id: Some(project_a.id),
                member_dir_name: "repo-a".to_string(),
                base_branch: "main".to_string(),
                include_uncommitted: false,
                is_primary: true,
            }],
        )
        .await
        .expect("create initial bundle");
        record_initialized_bundle_members(&container_dir, &[repo_a.id], false)
            .await
            .expect("record initial journal");

        let events = HostEventBus::new();
        let mut rx = events.subscribe();

        let added = add_workspace_linked_repo_inner(
            &pool,
            &git,
            &workspace,
            &AddWorkspaceLinkedRepoArgs {
                workspace_id: workspace.id,
                project_id: project_b.id,
                base_branch: Some("main".to_string()),
                session_id: None,
                include_uncommitted: false,
            },
        )
        .await
        .expect("add linked repo");
        assert_eq!(added.member_view.repo.id, repo_b.id);
        assert_eq!(added.member_view.repo.path, added.worktree_path);
        assert!(added.worktree_path.is_dir());

        // `WorkspaceReposChanged` must NOT fire before post-create copy/hook steps finish.
        assert!(
            rx.try_recv().is_err(),
            "add_workspace_linked_repo_inner must defer WorkspaceReposChanged until post-create hooks finish"
        );

        let init_state: WorkspaceInitialization = read_section(
            &container_dir.join(".dimo-initialization.json"),
            "initialization",
        )
        .await
        .expect("read initialization journal")
        .expect("initialization journal present");
        assert_eq!(init_state.phase, "ready");
        assert!(init_state.completed_repos.contains(&repo_a.id));
        assert!(init_state.completed_repos.contains(&repo_b.id));
        assert!(init_state.copied_repos.contains(&repo_a.id));
        assert!(init_state.copied_repos.contains(&repo_b.id));

        let settings_path = temp.path().join("settings.json");
        let deleted = delete_workspace_bundle_inner(
            &pool,
            &git,
            &events,
            &settings_path,
            &workspace,
            true,
            true,
            true,
        )
        .await
        .expect("delete bundle");
        assert_eq!(
            (deleted.workspace_id, deleted.removed_worktrees.len()),
            (workspace.id, 2)
        );
        assert!(
            Workspace::find_by_id(&pool, workspace.id)
                .await
                .expect("find")
                .is_none()
        );
        assert!(!container_dir.exists());

        let del_event = rx
            .try_recv()
            .expect("workspace-repos-changed event on delete");
        assert_eq!(del_event.channel, WORKSPACE_REPOS_CHANGED_EVENT);
        let del_payload: WorkspaceReposChanged =
            serde_json::from_value(del_event.payload).expect("decode delete event");
        assert_eq!(
            (del_payload.workspace_id, del_payload.repo_id),
            (workspace.id, None)
        );
    }
}
