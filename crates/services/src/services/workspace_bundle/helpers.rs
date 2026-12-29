use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use chrono::Utc;
use db::models::{
    repo::Repo,
    workspace::Workspace,
    workspace_bundle_intent::{BundleIntentStatus, WorkspaceBundleIntent},
    workspace_repo::{RepoWithTargetBranch, WorkspaceRepo},
};
use git::GitService;
use sqlx::SqlitePool;
use tracing::{debug, info, warn};
use uuid::Uuid;

use super::{
    super::{
        project_link::path_dedup_key, workspace_manager::WorkspaceManager,
        worktree_manager::WorktreeManager,
    },
    layout::is_valid_single_dir_name,
    types::{
        BUNDLE_MANIFEST_VERSION, BUNDLE_OWNERSHIP_FILE, BundleDeleteResult, BundleIntentManifest,
        BundleOwnershipManifest, BundleOwnershipMember, WorkspaceBundleError,
    },
};

pub(super) struct MemberCreateError {
    pub(super) reason: String,
    pub(super) worktree_or_branch_touched: bool,
    pub(super) created_branch: bool,
}

pub(super) enum AddMemberRecoveryOutcome {
    Completed,
    RolledBack,
    Failed,
}

pub(super) async fn update_intent_manifest(
    pool: &SqlitePool,
    intent_id: Uuid,
    manifest: &BundleIntentManifest,
) -> Result<(), WorkspaceBundleError> {
    WorkspaceBundleIntent::update_manifest(pool, intent_id, &serde_json::to_string(manifest)?)
        .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn rollback_add_member(
    pool: &SqlitePool,
    git: &GitService,
    container_dir: &Path,
    workspace: &Workspace,
    intent_id: Uuid,
    pending: &BundleOwnershipMember,
    delete_db_row: bool,
    reason: &str,
) {
    if delete_db_row {
        let _ = WorkspaceRepo::delete_member(pool, workspace.id, pending.repo_id).await;
    }
    rollback_created_members(
        git,
        container_dir,
        &workspace.branch,
        std::slice::from_ref(pending),
    )
    .await;
    let _ = WorkspaceBundleIntent::update_status(
        pool,
        intent_id,
        BundleIntentStatus::RolledBack,
        Some(reason),
    )
    .await;
}

pub(super) async fn collect_dirty_member_names(
    git: &GitService,
    workspace: &Workspace,
    members: &[RepoWithTargetBranch],
) -> Result<Vec<String>, WorkspaceBundleError> {
    let (git, ws, members) = (git.clone(), workspace.clone(), members.to_vec());
    tokio::task::spawn_blocking(move || {
        let mut dirty = Vec::new();
        for member in &members {
            let Some(path) = ws.repo_path_for_workspace_repo(member) else {
                continue;
            };
            if !path.exists() {
                continue;
            }
            match git.get_worktree_status(&path) {
                Ok(st) if !st.entries.is_empty() => dirty.push(member.repo.display_name.clone()),
                Ok(_) => {}
                Err(err) => dirty.push(format!("{} ({err})", member.repo.display_name)),
            }
        }
        dirty
    })
    .await
    .map_err(|e| WorkspaceBundleError::TaskJoin(e.to_string()))
}

pub(super) async fn recover_create_intent(
    pool: &SqlitePool,
    git: &GitService,
    intent: &WorkspaceBundleIntent,
    manifest: &BundleIntentManifest,
    container_dir: Option<&Path>,
    disk_manifest: Option<&BundleOwnershipManifest>,
) -> Result<bool, WorkspaceBundleError> {
    let workspace_id = intent.workspace_id.unwrap_or(manifest.workspace_id);
    let combined = merge_members_for_recovery(
        &manifest.members,
        disk_manifest.map(|m| m.members.as_slice()),
    );
    if let Some(dir) = container_dir {
        if !WorkspaceManager::is_app_owned_workspace_dir(dir) {
            let msg = format!(
                "Unsafe workspace path outside Dimo-owned storage: {}",
                dir.display()
            );
            warn!(
                intent_id = %intent.id,
                %workspace_id,
                path = %dir.display(),
                "Refusing bundle create recovery outside Dimo-owned workspace storage"
            );
            WorkspaceBundleIntent::update_status(
                pool,
                intent.id,
                BundleIntentStatus::Failed,
                Some(&msg),
            )
            .await?;
            return Ok(false);
        }
        rollback_created_members(git, dir, &manifest.branch, &combined).await;
        cleanup_container_dir_and_empty_parent(dir).await;
    } else {
        for member in combined
            .iter()
            .rev()
            .filter(|m| m.created_branch && manifest.branch.trim() != m.base_branch.trim())
        {
            let (git_c, repo_path, branch) = (
                git.clone(),
                member.repo_path.clone(),
                manifest.branch.clone(),
            );
            let _ = tokio::task::spawn_blocking(move || {
                let _ = git_c.delete_local_branch(&repo_path, &branch, true);
            })
            .await;
        }
    }
    WorkspaceBundleIntent::update_status(
        pool,
        intent.id,
        BundleIntentStatus::RolledBack,
        Some("Recovered interrupted bundle create on startup"),
    )
    .await?;
    info!(
        intent_id = %intent.id,
        %workspace_id,
        "Recovered interrupted bundle create intent"
    );
    Ok(true)
}

pub(super) async fn recover_add_member_intent(
    pool: &SqlitePool,
    git: &GitService,
    intent: &WorkspaceBundleIntent,
    manifest: &BundleIntentManifest,
    container_dir: Option<&Path>,
    disk_manifest: Option<BundleOwnershipManifest>,
) -> Result<AddMemberRecoveryOutcome, WorkspaceBundleError> {
    let workspace_id = intent.workspace_id.unwrap_or(manifest.workspace_id);
    if let Some(dir) = container_dir
        && !WorkspaceManager::is_app_owned_workspace_dir(dir)
    {
        let msg = format!(
            "Unsafe workspace path outside Dimo-owned storage: {}",
            dir.display()
        );
        warn!(
            intent_id = %intent.id,
            %workspace_id,
            path = %dir.display(),
            "Refusing bundle add_member recovery outside Dimo-owned workspace storage"
        );
        WorkspaceBundleIntent::update_status(
            pool,
            intent.id,
            BundleIntentStatus::Failed,
            Some(&msg),
        )
        .await?;
        return Ok(AddMemberRecoveryOutcome::Failed);
    }

    let Some(target) = manifest
        .pending_member
        .clone()
        .or_else(|| manifest.members.last().cloned())
    else {
        WorkspaceBundleIntent::update_status(
            pool,
            intent.id,
            BundleIntentStatus::RolledBack,
            Some("No pending member recorded in add_member intent"),
        )
        .await?;
        return Ok(AddMemberRecoveryOutcome::RolledBack);
    };

    if !is_safe_member_dir_name(&target.member_dir_name) {
        let msg = format!(
            "Invalid member directory name '{}' in add_member intent",
            target.member_dir_name
        );
        WorkspaceBundleIntent::update_status(
            pool,
            intent.id,
            BundleIntentStatus::Failed,
            Some(&msg),
        )
        .await?;
        return Ok(AddMemberRecoveryOutcome::Failed);
    }

    let db_row =
        WorkspaceRepo::find_by_workspace_and_repo_id(pool, workspace_id, target.repo_id).await?;
    let worktree_valid = if let Some(dir) = container_dir {
        match resolve_safe_member_child_path(dir, &target.member_dir_name) {
            Ok(member_path) => {
                let git_c = git.clone();
                tokio::task::spawn_blocking(move || {
                    member_path.is_dir() && git_c.is_git_repo(&member_path)
                })
                .await
                .unwrap_or(false)
            }
            Err(err) => {
                WorkspaceBundleIntent::update_status(
                    pool,
                    intent.id,
                    BundleIntentStatus::Failed,
                    Some(&err),
                )
                .await?;
                return Ok(AddMemberRecoveryOutcome::Failed);
            }
        }
    } else {
        false
    };

    if db_row.is_some() && worktree_valid {
        if let (Some(dir), Some(mut on_disk)) = (container_dir, disk_manifest)
            && !on_disk.members.iter().any(|m| m.repo_id == target.repo_id)
        {
            on_disk.members.push(target);
            let _ = write_ownership_manifest(dir, &on_disk).await;
        }
        WorkspaceBundleIntent::update_status(pool, intent.id, BundleIntentStatus::Completed, None)
            .await?;
        Ok(AddMemberRecoveryOutcome::Completed)
    } else {
        if let Some(dir) = container_dir {
            rollback_created_members(git, dir, &manifest.branch, std::slice::from_ref(&target))
                .await;
        }
        if db_row.is_some() {
            let _ = WorkspaceRepo::delete_member(pool, workspace_id, target.repo_id).await;
        }
        WorkspaceBundleIntent::update_status(
            pool,
            intent.id,
            BundleIntentStatus::RolledBack,
            Some("Recovered interrupted add_member intent on startup"),
        )
        .await?;
        Ok(AddMemberRecoveryOutcome::RolledBack)
    }
}

pub(super) async fn recover_delete_intent(
    pool: &SqlitePool,
    git: &GitService,
    intent: &WorkspaceBundleIntent,
    manifest: &BundleIntentManifest,
    container_dir: Option<&Path>,
    disk_manifest: Option<&BundleOwnershipManifest>,
) -> Result<bool, WorkspaceBundleError> {
    let workspace_id = intent.workspace_id.unwrap_or(manifest.workspace_id);
    if let Some(dir) = container_dir
        && !WorkspaceManager::is_app_owned_workspace_dir(dir)
    {
        let msg = format!(
            "Unsafe workspace path outside Dimo-owned storage: {}",
            dir.display()
        );
        warn!(
            intent_id = %intent.id,
            %workspace_id,
            path = %dir.display(),
            "Refusing bundle delete recovery outside Dimo-owned workspace storage"
        );
        WorkspaceBundleIntent::update_status(
            pool,
            intent.id,
            BundleIntentStatus::Failed,
            Some(&msg),
        )
        .await?;
        return Ok(false);
    }

    let combined = merge_members_for_recovery(
        &manifest.members,
        disk_manifest.map(|m| m.members.as_slice()),
    );
    let (_res, errors) = execute_bundle_member_deletions(
        git,
        workspace_id,
        &manifest.branch,
        container_dir,
        &combined,
        manifest.delete_branches,
        manifest.keep_unmerged_branches,
    )
    .await;
    if errors.is_empty() {
        if let Some(dir) = container_dir {
            cleanup_container_dir_and_empty_parent(dir).await;
        }
        let _ = Workspace::clear_container_ref(pool, workspace_id).await;
        WorkspaceBundleIntent::update_status(pool, intent.id, BundleIntentStatus::Completed, None)
            .await?;
        Ok(true)
    } else {
        let joined = errors.join("; ");
        WorkspaceBundleIntent::update_status(
            pool,
            intent.id,
            BundleIntentStatus::Failed,
            Some(&joined),
        )
        .await?;
        Ok(false)
    }
}

pub(super) fn is_valid_git_branch_name(branch: &str) -> bool {
    !branch.is_empty()
        && !branch.starts_with('-')
        && !branch.chars().any(|c| c.is_whitespace() || c.is_control())
        && git2::Branch::name_is_valid(branch).unwrap_or(false)
}

pub(super) fn is_safe_member_dir_name(name: &str) -> bool {
    name == name.trim() && is_valid_single_dir_name(name)
}

fn is_strict_child_of(child_canon: &Path, parent_canon: &Path) -> bool {
    WorkspaceManager::is_strict_descendant(child_canon, parent_canon)
        && child_canon
            .parent()
            .is_some_and(|parent| WorkspaceManager::paths_equal(parent, parent_canon))
}

fn resolve_safe_member_child_path(
    container_dir: &Path,
    member_dir_name: &str,
) -> Result<PathBuf, String> {
    if !is_safe_member_dir_name(member_dir_name) {
        return Err(format!("Invalid member directory name '{member_dir_name}'"));
    }
    let member_path = container_dir.join(member_dir_name);
    let container_canon = WorkspaceManager::canonicalize_for_safety(container_dir);
    let member_canon = WorkspaceManager::canonicalize_for_safety(&member_path);
    if !is_strict_child_of(&member_canon, &container_canon) {
        return Err(format!(
            "Member path '{}' escapes workspace container '{}'",
            member_path.display(),
            container_dir.display()
        ));
    }
    Ok(member_path)
}

pub(super) fn canonical_dedup_key(path: &Path) -> String {
    let resolved = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    path_dedup_key(&resolved.to_string_lossy())
}

pub(super) fn validate_bundle_container_safety(
    container_dir: &Path,
    repos: &[Repo],
) -> Result<(), WorkspaceBundleError> {
    if !WorkspaceManager::is_app_owned_workspace_dir(container_dir) {
        return Err(WorkspaceBundleError::UnsafeWorkspacePath(
            container_dir.to_path_buf(),
        ));
    }
    let container_canon = WorkspaceManager::canonicalize_for_safety(container_dir);
    for repo in repos {
        let repo_canon = WorkspaceManager::canonicalize_for_safety(&repo.path);
        if WorkspaceManager::paths_equal(&container_canon, &repo_canon)
            || WorkspaceManager::is_strict_descendant(&container_canon, &repo_canon)
            || WorkspaceManager::is_strict_descendant(&repo_canon, &container_canon)
        {
            return Err(WorkspaceBundleError::UnsafeWorkspacePath(
                container_dir.to_path_buf(),
            ));
        }
    }
    Ok(())
}

pub(super) async fn write_ownership_manifest(
    container_dir: &Path,
    manifest: &BundleOwnershipManifest,
) -> Result<(), std::io::Error> {
    let json = serde_json::to_string_pretty(manifest).map_err(std::io::Error::other)?;
    tokio::fs::write(container_dir.join(BUNDLE_OWNERSHIP_FILE), json).await
}

pub(super) async fn load_or_synthesize_ownership_manifest(
    container_dir: &Path,
    workspace: &Workspace,
    existing_members: &[RepoWithTargetBranch],
) -> BundleOwnershipManifest {
    if let Ok(raw) = tokio::fs::read_to_string(container_dir.join(BUNDLE_OWNERSHIP_FILE)).await
        && let Ok(parsed) = serde_json::from_str::<BundleOwnershipManifest>(&raw)
        && parsed.workspace_id == workspace.id
        && parsed
            .members
            .iter()
            .all(|member| is_safe_member_dir_name(&member.member_dir_name))
    {
        return parsed;
    }
    BundleOwnershipManifest {
        version: BUNDLE_MANIFEST_VERSION,
        workspace_id: workspace.id,
        branch: workspace.branch.clone(),
        created_at: Utc::now().to_rfc3339(),
        members: existing_members
            .iter()
            .map(BundleOwnershipMember::from_repo_member)
            .collect(),
    }
}

pub(super) async fn read_and_verify_ownership_manifest(
    container_dir: &Path,
    expected_workspace_id: Uuid,
) -> Result<Option<BundleOwnershipManifest>, String> {
    let ownership_path = container_dir.join(BUNDLE_OWNERSHIP_FILE);
    if !ownership_path.exists() {
        return Ok(None);
    }
    let raw = tokio::fs::read_to_string(&ownership_path)
        .await
        .map_err(|e| format!("Failed to read {BUNDLE_OWNERSHIP_FILE}: {e}"))?;
    let parsed: BundleOwnershipManifest = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed to parse {BUNDLE_OWNERSHIP_FILE}: {e}"))?;
    if parsed.workspace_id != expected_workspace_id {
        return Err(format!(
            "Ownership marker workspace_id {} does not match intent workspace_id {}",
            parsed.workspace_id, expected_workspace_id
        ));
    }
    for member in &parsed.members {
        if !is_safe_member_dir_name(&member.member_dir_name) {
            return Err(format!(
                "Invalid member directory name '{}' in {BUNDLE_OWNERSHIP_FILE}",
                member.member_dir_name
            ));
        }
    }
    Ok(Some(parsed))
}

fn merge_members_for_recovery(
    intent_members: &[BundleOwnershipMember],
    disk_members: Option<&[BundleOwnershipMember]>,
) -> Vec<BundleOwnershipMember> {
    let mut merged: Vec<BundleOwnershipMember> = Vec::new();
    let mut index_by_repo: HashMap<Uuid, usize> = HashMap::new();
    for member in intent_members
        .iter()
        .chain(disk_members.unwrap_or(&[]).iter())
    {
        if let Some(&idx) = index_by_repo.get(&member.repo_id) {
            merged[idx].created_branch |= member.created_branch;
        } else {
            index_by_repo.insert(member.repo_id, merged.len());
            merged.push(member.clone());
        }
    }
    merged
}

pub(super) async fn create_single_member_worktree(
    git: &GitService,
    repo_path: &Path,
    member_path: &Path,
    branch: &str,
    base_branch: &str,
    include_uncommitted: bool,
) -> Result<bool, MemberCreateError> {
    let (git, repo_path, member_path, branch, base_branch) = (
        git.clone(),
        repo_path.to_path_buf(),
        member_path.to_path_buf(),
        branch.to_string(),
        base_branch.to_string(),
    );

    tokio::task::spawn_blocking(move || {
        let existed_locally = git
            .local_branch_exists(&repo_path, &branch)
            .map_err(|err| MemberCreateError {
                reason: err.to_string(),
                worktree_or_branch_touched: false,
                created_branch: false,
            })?;
        let created_branch = !existed_locally;
        let add_res = if existed_locally {
            git.add_worktree(&repo_path, &member_path, &branch, false)
        } else {
            git.add_worktree_from_ref(&repo_path, &member_path, &branch, &base_branch)
        };
        if let Err(err) = add_res {
            let branch_now = created_branch
                && git
                    .local_branch_exists(&repo_path, &branch)
                    .unwrap_or(false);
            return Err(MemberCreateError {
                reason: err.to_string(),
                worktree_or_branch_touched: member_path.exists() || branch_now,
                created_branch: branch_now,
            });
        }

        let meta = fs::symlink_metadata(&member_path).map_err(|err| MemberCreateError {
            reason: format!("Worktree directory missing after creation: {err}"),
            worktree_or_branch_touched: true,
            created_branch,
        })?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(MemberCreateError {
                reason: "Worktree path is not a real directory".to_string(),
                worktree_or_branch_touched: true,
                created_branch,
            });
        }

        if include_uncommitted {
            let (tracked, untracked) =
                git.get_worktree_change_counts(&repo_path)
                    .map_err(|err| MemberCreateError {
                        reason: err.to_string(),
                        worktree_or_branch_touched: true,
                        created_branch,
                    })?;
            if tracked > 0 || untracked > 0 {
                git.copy_uncommitted_changes(&repo_path, &member_path)
                    .map_err(|err| MemberCreateError {
                        reason: err.to_string(),
                        worktree_or_branch_touched: true,
                        created_branch,
                    })?;
            }
        }
        Ok(created_branch)
    })
    .await
    .map_err(|err| MemberCreateError {
        reason: format!("Task join error: {err}"),
        worktree_or_branch_touched: false,
        created_branch: false,
    })?
}

pub(super) async fn rollback_created_members(
    git: &GitService,
    container_dir: &Path,
    branch: &str,
    members: &[BundleOwnershipMember],
) {
    let (git, container_dir, branch) =
        (git.clone(), container_dir.to_path_buf(), branch.to_string());
    let reversed: Vec<BundleOwnershipMember> = members.iter().rev().cloned().collect();
    let _ = tokio::task::spawn_blocking(move || {
        let container_safe = WorkspaceManager::is_app_owned_workspace_dir(&container_dir);
        for member in reversed {
            if container_safe {
                match resolve_safe_member_child_path(&container_dir, &member.member_dir_name) {
                    Ok(member_path) => {
                        remove_member_worktree_sync(
                            &git,
                            &container_dir,
                            &member.repo_path,
                            &member_path,
                        );
                    }
                    Err(err) => {
                        warn!(
                            container = %container_dir.display(),
                            member_dir = %member.member_dir_name,
                            %err,
                            "Skipping unsafe member directory during rollback"
                        );
                    }
                }
            } else {
                warn!(
                    container = %container_dir.display(),
                    "Refusing to delete member worktrees outside Dimo-owned workspace storage during rollback"
                );
            }
            if member.created_branch
                && !branch.trim().is_empty()
                && branch.trim() != member.base_branch.trim()
                && let Err(err) = git.delete_local_branch(&member.repo_path, &branch, true)
            {
                debug!(
                    repo = %member.repo_path.display(),
                    %branch,
                    %err,
                    "Rollback branch delete non-fatal error"
                );
            }
        }
    })
    .await;
}

pub(super) async fn execute_bundle_member_deletions(
    git: &GitService,
    workspace_id: Uuid,
    branch: &str,
    container_dir: Option<&Path>,
    members: &[BundleOwnershipMember],
    delete_branches: bool,
    keep_unmerged_branches: bool,
) -> (BundleDeleteResult, Vec<String>) {
    let (git, branch, container_dir, members) = (
        git.clone(),
        branch.to_string(),
        container_dir.map(Path::to_path_buf),
        members.to_vec(),
    );

    tokio::task::spawn_blocking(move || {
        let (mut removed_worktrees, mut deleted_branches, mut kept_unmerged_branches, mut errors) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());

        let is_direct_single_repo_worktree = members.len() == 1
            && container_dir
                .as_ref()
                .is_some_and(|dir| dir.join(".git").exists());

        for member in &members {
            if let Some(ref dir) = container_dir {
                let repo_canon = WorkspaceManager::canonicalize_for_safety(&member.repo_path);
                if is_direct_single_repo_worktree {
                    let dir_canon = WorkspaceManager::canonicalize_for_safety(dir);
                    if !WorkspaceManager::is_app_owned_workspace_dir(dir)
                        || WorkspaceManager::paths_equal(&dir_canon, &repo_canon)
                    {
                        errors.push(format!(
                            "Refusing to remove unsafe direct worktree directory {}",
                            dir.display()
                        ));
                        continue;
                    }
                    remove_direct_worktree_sync(&git, &member.repo_path, dir);
                    if dir.exists() {
                        errors.push(format!(
                            "Failed to remove direct worktree directory {}",
                            dir.display()
                        ));
                        continue;
                    }
                    removed_worktrees.push(member.repo_id);
                } else {
                    let member_path =
                        match resolve_safe_member_child_path(dir, &member.member_dir_name) {
                            Ok(path) => path,
                            Err(err) => {
                                errors.push(err);
                                continue;
                            }
                        };
                    if member_path.exists() {
                        let member_canon = WorkspaceManager::canonicalize_for_safety(&member_path);
                        if WorkspaceManager::paths_equal(&member_canon, &repo_canon) {
                            errors.push(format!(
                                "Refusing to remove member path {} pointing at source repo",
                                member_path.display()
                            ));
                            continue;
                        }
                        remove_member_worktree_sync(&git, dir, &member.repo_path, &member_path);
                        if member_path.exists() {
                            errors.push(format!(
                                "Failed to remove member directory {}",
                                member_path.display()
                            ));
                            continue;
                        }
                        removed_worktrees.push(member.repo_id);
                    }
                }
            }

            if delete_branches
                && member.created_branch
                && !branch.trim().is_empty()
                && branch.trim() != member.base_branch.trim()
            {
                match git.local_branch_exists(&member.repo_path, &branch) {
                    Ok(false) => {}
                    Ok(true) => {
                        let keep = keep_unmerged_branches
                            && git
                                .has_unmerged_commits(
                                    &member.repo_path,
                                    &branch,
                                    &member.base_branch,
                                )
                                .unwrap_or(true);
                        if keep {
                            kept_unmerged_branches.push(member.repo_id);
                        } else if let Err(err) =
                            git.delete_local_branch(&member.repo_path, &branch, true)
                        {
                            errors.push(format!(
                                "Failed to delete branch '{}' in {}: {err}",
                                branch,
                                member.repo_path.display()
                            ));
                        } else {
                            deleted_branches.push(member.repo_id);
                        }
                    }
                    Err(err) => errors.push(format!(
                        "Failed to inspect branch '{}' in {}: {err}",
                        branch,
                        member.repo_path.display()
                    )),
                }
            }
        }

        (
            BundleDeleteResult {
                workspace_id,
                removed_worktrees,
                deleted_branches,
                kept_unmerged_branches,
            },
            errors,
        )
    })
    .await
    .unwrap_or_else(|err| {
        (
            BundleDeleteResult {
                workspace_id,
                removed_worktrees: Vec::new(),
                deleted_branches: Vec::new(),
                kept_unmerged_branches: Vec::new(),
            },
            vec![format!("Task join error: {err}")],
        )
    })
}

fn remove_member_worktree_sync(
    git: &GitService,
    container_dir: &Path,
    repo_path: &Path,
    member_path: &Path,
) {
    let container_canon = WorkspaceManager::canonicalize_for_safety(container_dir);
    let member_canon = WorkspaceManager::canonicalize_for_safety(member_path);
    if !WorkspaceManager::is_app_owned_workspace_dir(container_dir)
        || !is_strict_child_of(&member_canon, &container_canon)
    {
        warn!(
            container = %container_dir.display(),
            member = %member_path.display(),
            "Refusing to remove member worktree outside verified container directory"
        );
        return;
    }

    if repo_path.is_dir() {
        let _ = git.remove_worktree(repo_path, member_path, true);
    }
    if member_path.exists() {
        let member_canon_after = WorkspaceManager::canonicalize_for_safety(member_path);
        if is_strict_child_of(&member_canon_after, &container_canon) {
            let _ = remove_dir_all_retrying(member_path);
        }
    }
    if repo_path.is_dir() {
        let _ = git.prune_worktrees(repo_path);
    }
}

fn remove_direct_worktree_sync(git: &GitService, repo_path: &Path, worktree_dir: &Path) {
    if !WorkspaceManager::is_app_owned_workspace_dir(worktree_dir) {
        warn!(
            path = %worktree_dir.display(),
            "Refusing to remove direct worktree outside Dimo-owned workspace storage"
        );
        return;
    }

    if repo_path.is_dir() {
        let _ = git.remove_worktree(repo_path, worktree_dir, true);
    }
    if worktree_dir.exists() {
        let _ = remove_dir_all_retrying(worktree_dir);
    }
    if repo_path.is_dir() {
        let _ = git.prune_worktrees(repo_path);
    }
}

pub(super) async fn cleanup_container_dir_and_empty_parent(container_dir: &Path) {
    if !WorkspaceManager::is_app_owned_workspace_dir(container_dir) {
        warn!(
            path = %container_dir.display(),
            "Refusing to delete container directory outside Dimo-owned workspace storage"
        );
        return;
    }
    let dir = container_dir.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || {
        let ownership = dir.join(BUNDLE_OWNERSHIP_FILE);
        if ownership.exists() {
            let _ = fs::remove_file(&ownership);
        }
        if dir.exists() {
            let _ = remove_dir_all_retrying(&dir);
        }
        remove_empty_parent_slug_dir_sync(&dir);
    })
    .await;
}

/// Remove `<primary-project-slug>` parent directory if empty and strictly inside Dimo-owned storage.
pub(crate) fn remove_empty_parent_slug_dir_sync(container_dir: &Path) {
    let Some(parent) = container_dir.parent().filter(|p| p.is_dir()) else {
        return;
    };
    let parent_canon = WorkspaceManager::canonicalize_for_safety(parent);
    let default_base = WorkspaceManager::canonicalize_for_safety(
        &WorktreeManager::get_default_worktree_base_dir(),
    );
    let current_base =
        WorkspaceManager::canonicalize_for_safety(&WorkspaceManager::get_workspace_base_dir());
    if WorkspaceManager::paths_equal(&parent_canon, &default_base)
        || WorkspaceManager::paths_equal(&parent_canon, &current_base)
        || WorkspaceManager::is_app_owned_workspace_base_dir(parent)
        || !WorkspaceManager::is_app_owned_workspace_dir(parent)
    {
        return;
    }
    if let Ok(mut entries) = fs::read_dir(parent)
        && entries.next().is_none()
    {
        let _ = fs::remove_dir(parent);
    }
}

fn clear_readonly_recursive(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return;
        }
        #[cfg(windows)]
        #[allow(clippy::permissions_set_readonly_false)]
        {
            let mut perms = meta.permissions();
            if perms.readonly() {
                perms.set_readonly(false);
                let _ = fs::set_permissions(path, perms);
            }
        }
        if meta.file_type().is_dir()
            && let Ok(entries) = fs::read_dir(path)
        {
            for entry in entries.flatten() {
                clear_readonly_recursive(&entry.path());
            }
        }
    }
}

fn remove_dir_all_retrying(path: &Path) -> std::io::Result<()> {
    let mut delay_ms = 40_u64;
    for attempt in 0..6 {
        match fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) if attempt == 5 => return Err(err),
            Err(_) => {
                clear_readonly_recursive(path);
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                delay_ms = (delay_ms * 2).min(400);
            }
        }
    }
    Ok(())
}
