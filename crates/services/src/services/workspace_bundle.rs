use std::{collections::HashSet, path::Path};

use chrono::Utc;
use db::models::{
    repo::Repo,
    workspace::Workspace,
    workspace_bundle_intent::{BundleIntentOperation, BundleIntentStatus, WorkspaceBundleIntent},
    workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
};
use git::GitService;
use sqlx::SqlitePool;
use tracing::warn;

mod helpers;
mod layout;
mod types;

#[cfg(test)]
mod tests;

pub(crate) use helpers::remove_empty_parent_slug_dir_sync;
use helpers::{
    AddMemberRecoveryOutcome, canonical_dedup_key, cleanup_container_dir_and_empty_parent,
    collect_dirty_member_names, create_single_member_worktree, execute_bundle_member_deletions,
    is_valid_git_branch_name, load_or_synthesize_ownership_manifest,
    read_and_verify_ownership_manifest, recover_add_member_intent, recover_create_intent,
    recover_delete_intent, rollback_add_member, rollback_created_members, update_intent_manifest,
    validate_bundle_container_safety, write_ownership_manifest,
};
use layout::is_valid_single_dir_name;
pub use layout::{
    compute_bundle_container_dir, disambiguate_member_dir_names, disambiguate_new_member_dir_name,
    sanitize_dir_segment,
};
use types::BundleIntentManifest;
pub use types::{
    AddBundleMemberInput, AddedBundleMember, BUNDLE_MANIFEST_VERSION, BUNDLE_OWNERSHIP_FILE,
    BundleDeleteResult, BundleMemberSpec, BundleOwnershipManifest, BundleOwnershipMember,
    BundlePreflightIssue, BundlePreflightIssueCode, BundlePreflightRepoSpec, BundlePreflightResult,
    BundlePreflightSeverity, BundleRecoveryReport, CreatedBundle, LinkedWorktreeRepoInput,
    WorkspaceBundleError, WorkspaceRepoMemberStatus,
};

pub struct WorkspaceBundleOrchestrator;

impl WorkspaceBundleOrchestrator {
    /// Non-fail-fast batch preflight across every repository in `repos`.
    pub async fn preflight_bundle(
        git: &GitService,
        branch: &str,
        repos: &[BundlePreflightRepoSpec],
    ) -> Result<BundlePreflightResult, WorkspaceBundleError> {
        let (git, branch, repos) = (git.clone(), branch.to_string(), repos.to_vec());
        tokio::task::spawn_blocking(move || Self::preflight_bundle_sync(&git, &branch, &repos))
            .await
            .map_err(|e| WorkspaceBundleError::TaskJoin(e.to_string()))
    }

    /// Synchronous implementation of non-fail-fast batch preflight.
    pub fn preflight_bundle_sync(
        git: &GitService,
        branch: &str,
        repos: &[BundlePreflightRepoSpec],
    ) -> BundlePreflightResult {
        use BundlePreflightIssueCode as Code;
        use BundlePreflightSeverity as Sev;

        let mut issues = Vec::new();
        let trimmed_branch = branch.trim();
        let branch_valid = is_valid_git_branch_name(trimmed_branch);

        if !branch_valid {
            let primary = repos
                .iter()
                .find(|r| r.is_primary)
                .or_else(|| repos.first());
            issues.push(BundlePreflightIssue {
                project_id: primary.and_then(|r| r.project_id),
                repo_id: primary.and_then(|r| r.repo_id),
                display_name: primary
                    .map(|r| r.display_name.clone())
                    .unwrap_or_else(|| trimmed_branch.to_string()),
                code: Code::InvalidBranchName,
                severity: Sev::Error,
                message: format!("Invalid target branch name: '{trimmed_branch}'"),
            });
        }

        let mut seen_repo_ids = HashSet::new();
        let mut seen_paths = HashSet::new();

        for spec in repos {
            let path_key = canonical_dedup_key(&spec.repo_path);
            let dup_id = spec.repo_id.is_some_and(|id| !seen_repo_ids.insert(id));
            let dup_path = !path_key.is_empty() && !seen_paths.insert(path_key);
            if dup_id || dup_path {
                issues.push(BundlePreflightIssue::from_spec(
                    spec,
                    Code::DuplicateRepo,
                    Sev::Error,
                    format!(
                        "Repository '{}' is selected more than once",
                        spec.display_name
                    ),
                ));
                continue;
            }
            if !spec.repo_path.is_dir() {
                issues.push(BundlePreflightIssue::from_spec(
                    spec,
                    Code::DirectoryMissing,
                    Sev::Error,
                    format!(
                        "Repository directory does not exist: {}",
                        spec.repo_path.display()
                    ),
                ));
                continue;
            }
            if !git.is_git_repo(&spec.repo_path) {
                issues.push(BundlePreflightIssue::from_spec(
                    spec,
                    Code::NotAGitRepo,
                    Sev::Error,
                    format!(
                        "Directory is not a Git repository: {}",
                        spec.repo_path.display()
                    ),
                ));
                continue;
            }

            let base_branch = spec.base_branch.trim();
            let base_exists = !base_branch.is_empty()
                && git
                    .branch_exists(&spec.repo_path, base_branch)
                    .unwrap_or(false);
            if !base_exists {
                issues.push(BundlePreflightIssue::from_spec(
                    spec,
                    Code::BaseBranchMissing,
                    Sev::Error,
                    format!(
                        "Base branch '{}' does not exist in '{}'",
                        base_branch, spec.display_name
                    ),
                ));
            }

            if branch_valid {
                match git.find_worktree_path_for_branch(&spec.repo_path, trimmed_branch) {
                    Ok(Some(existing_wt)) => issues.push(BundlePreflightIssue::from_spec(
                        spec,
                        Code::BranchAlreadyCheckedOut,
                        Sev::Error,
                        format!(
                            "Branch '{}' is already checked out at {}",
                            trimmed_branch,
                            existing_wt.display()
                        ),
                    )),
                    Ok(None)
                        if git
                            .local_branch_exists(&spec.repo_path, trimmed_branch)
                            .unwrap_or(false) =>
                    {
                        issues.push(BundlePreflightIssue::from_spec(
                            spec,
                            Code::BranchAlreadyExists,
                            Sev::Warning,
                            format!(
                                "Local branch '{trimmed_branch}' already exists and will be reused"
                            ),
                        ));
                    }
                    Ok(None) => {}
                    Err(err) => issues.push(BundlePreflightIssue::from_spec(
                        spec,
                        Code::NotAGitRepo,
                        Sev::Error,
                        format!("Failed to inspect worktrees: {err}"),
                    )),
                }
            }

            if spec.include_uncommitted
                && base_exists
                && let Err(err) =
                    git.preflight_copy_uncommitted_changes(&spec.repo_path, base_branch)
            {
                issues.push(BundlePreflightIssue::from_spec(
                    spec,
                    Code::UncommittedPatchUnsupported,
                    Sev::Error,
                    err.to_string(),
                ));
            }
        }

        BundlePreflightResult {
            ok: !issues.iter().any(|i| i.severity == Sev::Error),
            branch: trimmed_branch.to_string(),
            issues,
        }
    }

    /// Two-phase atomic bundle creation with reverse-order rollback on any member failure.
    pub async fn create_bundle(
        pool: &SqlitePool,
        git: &GitService,
        workspace: &Workspace,
        container_dir: &Path,
        members: &[BundleMemberSpec],
    ) -> Result<CreatedBundle, WorkspaceBundleError> {
        if members.is_empty() {
            return Err(WorkspaceBundleError::EmptyMembers);
        }
        let repos: Vec<Repo> = members.iter().map(|m| m.repo.clone()).collect();
        validate_bundle_container_safety(container_dir, &repos)?;
        for member in members {
            if !is_valid_single_dir_name(&member.member_dir_name) {
                return Err(WorkspaceBundleError::InvalidMemberDirName(
                    member.member_dir_name.clone(),
                ));
            }
        }

        let preflight_specs: Vec<BundlePreflightRepoSpec> = members
            .iter()
            .map(|m| BundlePreflightRepoSpec {
                project_id: m.source_project_id,
                repo_id: Some(m.repo.id),
                display_name: m.repo.display_name.clone(),
                repo_path: m.repo.path.clone(),
                base_branch: m.base_branch.clone(),
                include_uncommitted: m.include_uncommitted,
                is_primary: m.is_primary,
            })
            .collect();
        let preflight = Self::preflight_bundle(git, &workspace.branch, &preflight_specs).await?;
        if !preflight.ok {
            return Err(WorkspaceBundleError::PreflightFailed(preflight));
        }

        tokio::fs::create_dir_all(container_dir).await?;
        let mut manifest = BundleOwnershipManifest {
            version: BUNDLE_MANIFEST_VERSION,
            workspace_id: workspace.id,
            branch: workspace.branch.clone(),
            created_at: Utc::now().to_rfc3339(),
            members: Vec::with_capacity(members.len()),
        };
        write_ownership_manifest(container_dir, &manifest).await?;

        let mut intent_manifest = BundleIntentManifest::new(
            workspace,
            Some(container_dir.to_path_buf()),
            Vec::with_capacity(members.len()),
            None,
            false,
            false,
        );
        let intent = WorkspaceBundleIntent::create(
            pool,
            workspace.id,
            BundleIntentOperation::Create,
            &serde_json::to_string(&intent_manifest)?,
        )
        .await?;

        for member in members {
            let member_path = container_dir.join(&member.member_dir_name);
            match create_single_member_worktree(
                git,
                &member.repo.path,
                &member_path,
                &workspace.branch,
                &member.base_branch,
                member.include_uncommitted,
            )
            .await
            {
                Ok(created_branch) => {
                    let record = BundleOwnershipMember::from_spec(member, created_branch);
                    manifest.members.push(record.clone());
                    intent_manifest.members.push(record);
                    let _ = update_intent_manifest(pool, intent.id, &intent_manifest).await;
                    let _ = write_ownership_manifest(container_dir, &manifest).await;
                }
                Err(member_err) => {
                    let reason = member_err.reason;
                    if member_err.worktree_or_branch_touched {
                        manifest.members.push(BundleOwnershipMember::from_spec(
                            member,
                            member_err.created_branch,
                        ));
                    }
                    warn!(
                        workspace_id = %workspace.id,
                        repo = %member.repo.display_name,
                        %reason,
                        "Bundle member creation failed; rolling back in reverse order"
                    );
                    rollback_created_members(
                        git,
                        container_dir,
                        &workspace.branch,
                        &manifest.members,
                    )
                    .await;
                    cleanup_container_dir_and_empty_parent(container_dir).await;
                    let _ = WorkspaceBundleIntent::update_status(
                        pool,
                        intent.id,
                        BundleIntentStatus::RolledBack,
                        Some(&reason),
                    )
                    .await;
                    return Err(WorkspaceBundleError::CreateFailed {
                        repo_name: member.repo.display_name.clone(),
                        reason,
                        rolled_back: true,
                    });
                }
            }
        }

        write_ownership_manifest(container_dir, &manifest).await?;
        update_intent_manifest(pool, intent.id, &intent_manifest).await?;
        WorkspaceBundleIntent::update_status(pool, intent.id, BundleIntentStatus::Completed, None)
            .await?;

        Ok(CreatedBundle {
            container_dir: container_dir.to_path_buf(),
            manifest,
            intent_id: intent.id,
        })
    }

    /// Dynamically add a linked Git repository to an existing worktree workspace on the same branch.
    pub async fn add_linked_repo_member(
        pool: &SqlitePool,
        git: &GitService,
        workspace: &Workspace,
        input: AddBundleMemberInput,
    ) -> Result<AddedBundleMember, WorkspaceBundleError> {
        let Some(container_dir) = workspace
            .container_path()
            .filter(|_| workspace.use_worktree)
        else {
            return Err(WorkspaceBundleError::NotAWorktreeWorkspace(workspace.id));
        };
        if container_dir.join(".git").exists() {
            return Err(WorkspaceBundleError::UnsafeWorkspacePath(container_dir));
        }

        let existing_members =
            WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id).await?;
        let new_path_key = canonical_dedup_key(&input.repo.path);
        if existing_members.iter().any(|m| {
            m.repo.id == input.repo.id || canonical_dedup_key(&m.repo.path) == new_path_key
        }) {
            return Err(WorkspaceBundleError::MemberAlreadyExists(
                input.repo.id,
                workspace.id,
            ));
        }

        let mut all_repos: Vec<Repo> = existing_members.iter().map(|m| m.repo.clone()).collect();
        all_repos.push(input.repo.clone());
        validate_bundle_container_safety(&container_dir, &all_repos)?;

        let preflight = Self::preflight_bundle(
            git,
            &workspace.branch,
            &[BundlePreflightRepoSpec {
                project_id: input.source_project_id,
                repo_id: Some(input.repo.id),
                display_name: input.repo.display_name.clone(),
                repo_path: input.repo.path.clone(),
                base_branch: input.base_branch.clone(),
                include_uncommitted: input.include_uncommitted,
                is_primary: false,
            }],
        )
        .await?;
        if !preflight.ok {
            return Err(WorkspaceBundleError::PreflightFailed(preflight));
        }

        let existing_names: Vec<String> = existing_members
            .iter()
            .map(|m| m.effective_dir_name().to_string())
            .collect();
        let member_dir_name =
            disambiguate_new_member_dir_name(&existing_names, &input.repo.path, &input.repo.name);
        if !is_valid_single_dir_name(&member_dir_name) {
            return Err(WorkspaceBundleError::InvalidMemberDirName(member_dir_name));
        }

        tokio::fs::create_dir_all(&container_dir).await?;
        let mut manifest =
            load_or_synthesize_ownership_manifest(&container_dir, workspace, &existing_members)
                .await;
        write_ownership_manifest(&container_dir, &manifest).await?;

        let mut pending = BundleOwnershipMember {
            repo_id: input.repo.id,
            source_project_id: input.source_project_id,
            repo_path: input.repo.path.clone(),
            member_dir_name: member_dir_name.clone(),
            base_branch: input.base_branch.clone(),
            is_primary: false,
            created_branch: false,
        };
        let mut intent_manifest = BundleIntentManifest::new(
            workspace,
            Some(container_dir.clone()),
            manifest.members.clone(),
            Some(pending.clone()),
            false,
            false,
        );
        let intent = WorkspaceBundleIntent::create(
            pool,
            workspace.id,
            BundleIntentOperation::AddMember,
            &serde_json::to_string(&intent_manifest)?,
        )
        .await?;

        let member_path = container_dir.join(&member_dir_name);
        let created_branch = match create_single_member_worktree(
            git,
            &input.repo.path,
            &member_path,
            &workspace.branch,
            &input.base_branch,
            input.include_uncommitted,
        )
        .await
        {
            Ok(created) => created,
            Err(member_err) => {
                pending.created_branch = member_err.created_branch;
                rollback_add_member(
                    pool,
                    git,
                    &container_dir,
                    workspace,
                    intent.id,
                    &pending,
                    false,
                    &member_err.reason,
                )
                .await;
                return Err(WorkspaceBundleError::CreateFailed {
                    repo_name: input.repo.display_name,
                    reason: member_err.reason,
                    rolled_back: true,
                });
            }
        };

        pending.created_branch = created_branch;
        intent_manifest.pending_member = Some(pending.clone());
        let _ = update_intent_manifest(pool, intent.id, &intent_manifest).await;

        let workspace_repo = match WorkspaceRepo::insert_member(
            pool,
            workspace.id,
            &CreateWorkspaceRepoMember {
                repo_id: input.repo.id,
                target_branch: input.base_branch.clone(),
                member_dir_name: Some(member_dir_name.clone()),
                source_project_id: input.source_project_id,
                is_primary: false,
            },
        )
        .await
        {
            Ok(row) => row,
            Err(db_err) => {
                rollback_add_member(
                    pool,
                    git,
                    &container_dir,
                    workspace,
                    intent.id,
                    &pending,
                    false,
                    &db_err.to_string(),
                )
                .await;
                return Err(WorkspaceBundleError::Database(db_err));
            }
        };

        manifest.members.push(pending.clone());
        intent_manifest.members = manifest.members.clone();
        intent_manifest.pending_member = None;
        if let Err(io_err) = write_ownership_manifest(&container_dir, &manifest).await {
            rollback_add_member(
                pool,
                git,
                &container_dir,
                workspace,
                intent.id,
                &pending,
                true,
                &io_err.to_string(),
            )
            .await;
            return Err(WorkspaceBundleError::Io(io_err));
        }

        update_intent_manifest(pool, intent.id, &intent_manifest).await?;
        WorkspaceBundleIntent::update_status(pool, intent.id, BundleIntentStatus::Completed, None)
            .await?;

        Ok(AddedBundleMember {
            workspace_repo,
            member_dir_name,
            worktree_path: member_path,
        })
    }

    /// Inspect every member repository of a workspace and return per-repo Git status metrics.
    pub async fn get_workspace_repo_statuses(
        pool: &SqlitePool,
        git: &GitService,
        workspace: &Workspace,
    ) -> Result<Vec<WorkspaceRepoMemberStatus>, WorkspaceBundleError> {
        let members =
            WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id).await?;
        let (git, workspace) = (git.clone(), workspace.clone());

        tokio::task::spawn_blocking(move || {
            members
                .into_iter()
                .map(|member| {
                    let member_dir_name = member.effective_dir_name().to_string();
                    let worktree_path = workspace
                        .repo_path_for_workspace_repo(&member)
                        .unwrap_or_else(|| member.repo.path.clone());
                    let exists = worktree_path.is_dir();
                    let branch = if exists {
                        git.get_head_info(&worktree_path)
                            .map(|h| h.branch)
                            .unwrap_or_else(|_| workspace.branch.clone())
                    } else {
                        workspace.branch.clone()
                    };
                    let (changed_files, untracked_files, conflict_files) = if exists {
                        git.get_worktree_status(&worktree_path)
                            .map(|st| {
                                let conflicts = st
                                    .entries
                                    .iter()
                                    .filter(|e| {
                                        matches!(
                                            (e.staged, e.unstaged),
                                            ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D')
                                        )
                                    })
                                    .count();
                                (st.uncommitted_tracked, st.untracked, conflicts)
                            })
                            .unwrap_or((0, 0, 0))
                    } else {
                        (0, 0, 0)
                    };
                    let (ahead, behind) = git
                        .get_branch_status(&member.repo.path, &branch, &member.target_branch)
                        .unwrap_or((0, 0));
                    let has_unmerged_commits = git
                        .has_unmerged_commits(&member.repo.path, &branch, &member.target_branch)
                        .unwrap_or(ahead > 0);
                    WorkspaceRepoMemberStatus {
                        repo_id: member.repo.id,
                        source_project_id: member.source_project_id,
                        display_name: member.repo.display_name,
                        member_dir_name,
                        worktree_path,
                        primary_repo_path: member.repo.path,
                        branch,
                        target_branch: member.target_branch,
                        is_primary: member.is_primary,
                        exists,
                        changed_files,
                        untracked_files,
                        conflict_files,
                        ahead,
                        behind,
                        has_uncommitted_changes: changed_files > 0
                            || untracked_files > 0
                            || conflict_files > 0,
                        has_unmerged_commits,
                    }
                })
                .collect()
        })
        .await
        .map_err(|e| WorkspaceBundleError::TaskJoin(e.to_string()))
    }

    /// Atomically delete all member worktrees in a bundle, respecting `force` and branch cleanup policy.
    pub async fn delete_bundle(
        pool: &SqlitePool,
        git: &GitService,
        workspace: &Workspace,
        force: bool,
        keep_unmerged_branches: bool,
        delete_branches: bool,
    ) -> Result<BundleDeleteResult, WorkspaceBundleError> {
        let members =
            WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id).await?;
        if !workspace.use_worktree {
            return Ok(BundleDeleteResult {
                workspace_id: workspace.id,
                removed_worktrees: Vec::new(),
                deleted_branches: Vec::new(),
                kept_unmerged_branches: Vec::new(),
            });
        }

        let container_dir = workspace.container_path();
        let disk_manifest = if let Some(ref dir) = container_dir
            && dir.exists()
        {
            let repos: Vec<Repo> = members.iter().map(|m| m.repo.clone()).collect();
            validate_bundle_container_safety(dir, &repos)?;
            read_and_verify_ownership_manifest(dir, workspace.id)
                .await
                .map_err(WorkspaceBundleError::DeleteFailed)?
        } else {
            None
        };

        if !force {
            let dirty_members = collect_dirty_member_names(git, workspace, &members).await?;
            if !dirty_members.is_empty() {
                return Err(WorkspaceBundleError::DirtyMembers(dirty_members.join(", ")));
            }
        }

        let intent_members: Vec<BundleOwnershipMember> = members
            .iter()
            .map(|member| {
                let mut record = BundleOwnershipMember::from_repo_member(member);
                record.created_branch = if let Some(ref manifest) = disk_manifest {
                    manifest
                        .members
                        .iter()
                        .find(|m| {
                            m.repo_id == member.repo.id
                                || canonical_dedup_key(&m.repo_path)
                                    == canonical_dedup_key(&member.repo.path)
                        })
                        .map(|m| m.created_branch)
                        .unwrap_or(false)
                } else {
                    workspace.branch.trim() != member.target_branch.trim()
                };
                record
            })
            .collect();
        let intent_manifest = BundleIntentManifest::new(
            workspace,
            container_dir.clone(),
            intent_members.clone(),
            None,
            delete_branches,
            keep_unmerged_branches,
        );
        let intent = WorkspaceBundleIntent::create(
            pool,
            workspace.id,
            BundleIntentOperation::Delete,
            &serde_json::to_string(&intent_manifest)?,
        )
        .await?;

        let (result, errors) = execute_bundle_member_deletions(
            git,
            workspace.id,
            &workspace.branch,
            container_dir.as_deref(),
            &intent_members,
            delete_branches,
            keep_unmerged_branches,
        )
        .await;

        if !errors.is_empty() {
            let joined = errors.join("; ");
            let _ = WorkspaceBundleIntent::update_status(
                pool,
                intent.id,
                BundleIntentStatus::Failed,
                Some(&joined),
            )
            .await;
            return Err(WorkspaceBundleError::DeleteFailed(joined));
        }

        if let Some(ref dir) = container_dir {
            cleanup_container_dir_and_empty_parent(dir).await;
        }

        Workspace::clear_container_ref(pool, workspace.id).await?;
        WorkspaceBundleIntent::update_status(pool, intent.id, BundleIntentStatus::Completed, None)
            .await?;
        Ok(result)
    }

    /// Startup crash recovery for `status = 'in_progress'` bundle intents.
    pub async fn recover_in_progress_intents(
        pool: &SqlitePool,
        git: &GitService,
    ) -> Result<BundleRecoveryReport, WorkspaceBundleError> {
        let intents = WorkspaceBundleIntent::find_in_progress(pool).await?;
        let mut report = BundleRecoveryReport::default();

        for intent in intents {
            let manifest: BundleIntentManifest = match serde_json::from_str(&intent.manifest_json) {
                Ok(parsed) => parsed,
                Err(err) => {
                    let msg = format!("Corrupted bundle intent manifest: {err}");
                    let _ = WorkspaceBundleIntent::update_status(
                        pool,
                        intent.id,
                        BundleIntentStatus::Failed,
                        Some(&msg),
                    )
                    .await;
                    report.failed_recoveries += 1;
                    continue;
                }
            };

            let container_dir = match manifest.container_dir.clone() {
                Some(dir) => Some(dir),
                None => Workspace::find_by_id(pool, intent.workspace_id)
                    .await?
                    .and_then(|ws| ws.container_path()),
            };
            let disk_manifest = if let Some(ref dir) = container_dir {
                match read_and_verify_ownership_manifest(dir, intent.workspace_id).await {
                    Ok(m) => m,
                    Err(ownership_err) => {
                        warn!(
                            intent_id = %intent.id,
                            workspace_id = %intent.workspace_id,
                            %ownership_err,
                            "Refusing bundle recovery due to ownership mismatch"
                        );
                        let _ = WorkspaceBundleIntent::update_status(
                            pool,
                            intent.id,
                            BundleIntentStatus::Failed,
                            Some(&ownership_err),
                        )
                        .await;
                        report.failed_recoveries += 1;
                        continue;
                    }
                }
            } else {
                None
            };

            match intent.operation {
                BundleIntentOperation::Create => {
                    if recover_create_intent(
                        pool,
                        git,
                        &intent,
                        &manifest,
                        container_dir.as_deref(),
                        disk_manifest.as_ref(),
                    )
                    .await?
                    {
                        report.rolled_back_creates += 1;
                    } else {
                        report.failed_recoveries += 1;
                    }
                }
                BundleIntentOperation::AddMember => {
                    match recover_add_member_intent(
                        pool,
                        git,
                        &intent,
                        &manifest,
                        container_dir.as_deref(),
                        disk_manifest,
                    )
                    .await?
                    {
                        AddMemberRecoveryOutcome::Completed => report.completed_adds += 1,
                        AddMemberRecoveryOutcome::RolledBack => report.rolled_back_adds += 1,
                        AddMemberRecoveryOutcome::Failed => report.failed_recoveries += 1,
                    }
                }
                BundleIntentOperation::Delete => {
                    if recover_delete_intent(
                        pool,
                        git,
                        &intent,
                        &manifest,
                        container_dir.as_deref(),
                        disk_manifest.as_ref(),
                    )
                    .await?
                    {
                        report.completed_deletes += 1;
                    } else {
                        report.failed_recoveries += 1;
                    }
                }
            }
        }
        Ok(report)
    }
}
