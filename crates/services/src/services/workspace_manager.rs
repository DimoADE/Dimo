use std::path::{Component, Path, PathBuf};

use db::models::{
    repo::Repo, workspace_bundle_intent::WorkspaceBundleIntent,
    workspace_repo::RepoWithTargetBranch,
};
use git::GitService;
use sqlx::{Pool, Sqlite};
use thiserror::Error;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use super::{
    workspace_bundle::{BUNDLE_OWNERSHIP_FILE, remove_empty_parent_slug_dir_sync},
    worktree_manager::{WorktreeCleanup, WorktreeError, WorktreeManager},
};

#[derive(Debug, Clone)]
pub struct RepoWorkspaceInput {
    pub repo: Repo,
    pub target_branch: String,
    pub member_dir_name: Option<String>,
}

impl RepoWorkspaceInput {
    pub fn new(repo: Repo, target_branch: String) -> Self {
        Self {
            repo,
            target_branch,
            member_dir_name: None,
        }
    }

    pub fn with_member_dir_name(mut self, member_dir_name: Option<String>) -> Self {
        self.member_dir_name = member_dir_name;
        self
    }

    pub fn effective_dir_name(&self) -> &str {
        self.member_dir_name
            .as_deref()
            .map(str::trim)
            .filter(|dir| !dir.is_empty())
            .unwrap_or(&self.repo.name)
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use git2::{BranchType, Repository};
    use uuid::Uuid;

    use super::*;

    fn test_repo(path: PathBuf) -> Repo {
        Repo {
            id: Uuid::new_v4(),
            path,
            name: "project".to_string(),
            display_name: "project".to_string(),
            setup_script: None,
            cleanup_script: None,
            archive_script: None,
            copy_files: None,
            parallel_setup_script: false,
            dev_server_script: None,
            default_target_branch: Some("main".to_string()),
            default_working_dir: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn ensure_workspace_refuses_user_project_directory_as_container() {
        let temp = tempfile::tempdir().expect("tempdir");
        let project_dir = temp.path().join("project");
        std::fs::create_dir_all(&project_dir).expect("project dir");
        let repo = test_repo(project_dir.clone());

        let input = RepoWorkspaceInput::new(repo, "main".to_string());
        let result =
            WorkspaceManager::ensure_workspace_exists(&project_dir, &[input], "main").await;

        assert!(matches!(
            result,
            Err(WorkspaceError::UnsafeWorkspacePath(path)) if path == project_dir
        ));
        assert!(project_dir.exists());
    }

    #[tokio::test]
    async fn cleanup_refuses_project_directory_and_reports_failure() {
        let temp = tempfile::tempdir().expect("tempdir");
        let project_dir = temp.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::write(project_dir.join("keep.txt"), "user data").unwrap();
        let result =
            WorkspaceManager::cleanup_workspace(&project_dir, &[test_repo(project_dir.clone())])
                .await;
        assert!(matches!(
            result,
            Err(WorkspaceError::UnsafeWorkspacePath(_))
        ));
        assert_eq!(
            std::fs::read_to_string(project_dir.join("keep.txt")).unwrap(),
            "user data"
        );
    }

    #[tokio::test]
    async fn ensure_workspace_creates_missing_branch_from_target_branch() {
        let temp = tempfile::tempdir().expect("tempdir");
        let repo_path = temp.path().join("source");
        GitService::new()
            .initialize_repo_with_main_branch(&repo_path)
            .expect("init repo");

        let workspace_dir = temp.path().join(".dimo-workspaces").join("workspace");
        let repo = test_repo(repo_path.clone());
        let input = RepoWorkspaceInput::new(repo, "main".to_string());

        WorkspaceManager::ensure_workspace_exists(
            &workspace_dir,
            &[input],
            "vu/9a6c-new-session-work",
        )
        .await
        .expect("ensure workspace");

        assert!(workspace_dir.join("project").join(".git").is_file());

        let repo = Repository::open(&repo_path).expect("open repo");
        assert!(
            repo.find_branch("vu/9a6c-new-session-work", BranchType::Local)
                .is_ok()
        );
    }

    #[tokio::test]
    async fn two_level_orphan_gc_preserves_active_bundle_and_removes_orphans() {
        use std::str::FromStr;

        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory db");
        sqlx::migrate!("../db/migrations")
            .run(&pool)
            .await
            .expect("run migrations");

        let temp = tempfile::tempdir().expect("tempdir");
        let base_dir = temp.path().join(".dimo-workspaces");
        let project_slug_dir = base_dir.join("main-app");
        let active_dir = project_slug_dir.join("1111aaaa");
        let orphan_dir = project_slug_dir.join("2222bbbb");
        let orphan_only_slug_dir = base_dir.join("old-app");
        let orphan_only_ws = orphan_only_slug_dir.join("3333cccc");

        std::fs::create_dir_all(&active_dir).unwrap();
        std::fs::create_dir_all(&orphan_dir).unwrap();
        std::fs::create_dir_all(&orphan_only_ws).unwrap();
        std::fs::write(active_dir.join(BUNDLE_OWNERSHIP_FILE), "{}").unwrap();
        std::fs::write(orphan_dir.join(BUNDLE_OWNERSHIP_FILE), "{}").unwrap();
        std::fs::write(orphan_only_ws.join(BUNDLE_OWNERSHIP_FILE), "{}").unwrap();
        std::fs::write(active_dir.join("keep.txt"), "active").unwrap();

        assert!(WorkspaceManager::is_app_owned_workspace_dir(&active_dir));

        // Register only `active_dir` in the workspaces table.
        let project_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let ws_id = Uuid::new_v4();
        sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, 'main-app', '/repo/main-app', 0)")
            .bind(project_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'Active')")
            .bind(task_id)
            .bind(project_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO workspaces (id, task_id, project_id, branch, container_ref, use_worktree)
             VALUES (?, ?, ?, 'feat/active', ?, 1)",
        )
        .bind(ws_id)
        .bind(task_id)
        .bind(project_id)
        .bind(active_dir.to_string_lossy().to_string())
        .execute(&pool)
        .await
        .unwrap();

        WorkspaceManager::cleanup_orphans_in_directory(&pool, &base_dir).await;

        assert!(
            active_dir.exists(),
            "active 2-level bundle must be preserved"
        );
        assert_eq!(
            std::fs::read_to_string(active_dir.join("keep.txt")).unwrap(),
            "active"
        );
        assert!(
            !orphan_dir.exists(),
            "orphan 2-level bundle under active project slug must be removed"
        );
        assert!(
            project_slug_dir.exists(),
            "project slug dir with active workspace must remain"
        );
        assert!(
            !orphan_only_ws.exists(),
            "orphan 2-level bundle under orphan project slug must be removed"
        );
        assert!(
            !orphan_only_slug_dir.exists(),
            "empty project slug dir must be removed after cleaning its orphans"
        );
    }

    #[test]
    fn is_app_owned_workspace_dir_enforces_strict_containment() {
        let temp = tempfile::tempdir().expect("tempdir");

        let default_base = WorktreeManager::get_default_worktree_base_dir();
        let configured_base = WorktreeManager::get_worktree_base_dir();
        let custom_base = temp.path().join(".dimo-workspaces");
        std::fs::create_dir_all(&custom_base).unwrap();

        // Base roots themselves must NEVER be accepted as workspace dirs.
        assert!(!WorkspaceManager::is_app_owned_workspace_dir(&default_base));
        assert!(!WorkspaceManager::is_app_owned_workspace_dir(
            &configured_base
        ));
        assert!(!WorkspaceManager::is_app_owned_workspace_dir(&custom_base));

        // Strict children inside base roots are accepted.
        assert!(WorkspaceManager::is_app_owned_workspace_dir(
            &default_base.join("ws-1")
        ));
        assert!(WorkspaceManager::is_app_owned_workspace_dir(
            &configured_base.join("slug").join("ws-1")
        ));
        assert!(WorkspaceManager::is_app_owned_workspace_dir(
            &custom_base.join("ws-1")
        ));
        assert!(WorkspaceManager::is_app_owned_workspace_dir_within(
            &temp.path().join("custom-root").join("ws-1"),
            &temp.path().join("custom-root"),
        ));
        assert!(!WorkspaceManager::is_app_owned_workspace_dir_within(
            &temp.path().join("custom-root"),
            &temp.path().join("custom-root"),
        ));

        // Forged `.dimo-workspace.json` outside workspace storage must NOT bypass containment.
        let outside = temp.path().join("outside-user-dir");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join(BUNDLE_OWNERSHIP_FILE), "{}").unwrap();
        assert!(!WorkspaceManager::is_app_owned_workspace_dir(&outside));

        // Path traversal via `..` (even through non-existent segments) must NOT bypass containment.
        let escaped = custom_base
            .join("nonexistent")
            .join("..")
            .join("..")
            .join("outside-user-dir");
        assert!(!WorkspaceManager::is_app_owned_workspace_dir(&escaped));
        assert!(!WorkspaceManager::is_app_owned_workspace_dir(
            &default_base.join("nonexistent").join("..").join("..")
        ));
    }

    #[tokio::test]
    async fn orphan_gc_preserves_slug_with_stray_git_and_in_progress_create_intent() {
        use std::str::FromStr;

        use db::models::workspace_bundle_intent::BundleIntentOperation;
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory db");
        sqlx::migrate!("../db/migrations")
            .run(&pool)
            .await
            .expect("run migrations");

        let temp = tempfile::tempdir().expect("tempdir");
        let base_dir = temp.path().join(".dimo-workspaces");

        // (a) `<slug>/` contains both a stray `.git` dir (and a stray repo dir with `.git`)
        //     AND an active workspace child.
        let slug_with_stray_git = base_dir.join("slug-with-stray-git");
        let stray_git_dir = slug_with_stray_git.join(".git");
        let stray_repo_dir = slug_with_stray_git.join("stray-repo");
        let active_child = slug_with_stray_git.join("aaaa1111");
        let orphan_child = slug_with_stray_git.join("bbbb2222");
        std::fs::create_dir_all(&stray_git_dir).unwrap();
        std::fs::create_dir_all(stray_repo_dir.join(".git")).unwrap();
        std::fs::create_dir_all(&active_child).unwrap();
        std::fs::create_dir_all(&orphan_child).unwrap();
        std::fs::write(active_child.join("keep.txt"), "do not delete").unwrap();
        std::fs::write(orphan_child.join(BUNDLE_OWNERSHIP_FILE), "{}").unwrap();

        // (b) An in-flight `create_bundle` intent (`status = 'in_progress'`) protects its directory
        //     even before `workspaces.container_ref` is updated or `.dimo-initialization.json` exists.
        let inflight_slug = base_dir.join("inflight-app");
        let inflight_dir = inflight_slug.join("cccc3333");
        std::fs::create_dir_all(&inflight_dir).unwrap();
        std::fs::write(inflight_dir.join("inflight.txt"), "creating").unwrap();

        let project_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let active_ws_id = Uuid::new_v4();
        let inflight_ws_id = Uuid::new_v4();
        sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, 'proj', '/repo/proj', 0)")
            .bind(project_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'Task')")
            .bind(task_id)
            .bind(project_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO workspaces (id, task_id, project_id, branch, container_ref, use_worktree)
             VALUES (?, ?, ?, 'feat/active', ?, 1)",
        )
        .bind(active_ws_id)
        .bind(task_id)
        .bind(project_id)
        .bind(active_child.to_string_lossy().to_string())
        .execute(&pool)
        .await
        .unwrap();
        // Notice `container_ref` is NULL for `inflight_ws_id` (not updated yet!).
        sqlx::query(
            "INSERT INTO workspaces (id, task_id, project_id, branch, container_ref, use_worktree)
             VALUES (?, ?, ?, 'feat/inflight', NULL, 1)",
        )
        .bind(inflight_ws_id)
        .bind(task_id)
        .bind(project_id)
        .execute(&pool)
        .await
        .unwrap();

        let manifest_json = serde_json::json!({
            "version": 1,
            "workspace_id": inflight_ws_id,
            "branch": "feat/inflight",
            "container_dir": inflight_dir,
            "members": []
        })
        .to_string();
        WorkspaceBundleIntent::create(
            &pool,
            inflight_ws_id,
            BundleIntentOperation::Create,
            &manifest_json,
        )
        .await
        .unwrap();

        WorkspaceManager::cleanup_orphans_in_directory(&pool, &base_dir).await;

        assert!(
            active_child.exists(),
            "active workspace child inside slug with stray .git must NOT be wiped"
        );
        assert_eq!(
            std::fs::read_to_string(active_child.join("keep.txt")).unwrap(),
            "do not delete"
        );
        assert!(
            !orphan_child.exists(),
            "orphan sibling inside slug with active workspace should still be cleaned"
        );
        assert!(
            inflight_dir.exists(),
            "in-progress create_bundle intent must protect its directory before container_ref is set"
        );
        assert_eq!(
            std::fs::read_to_string(inflight_dir.join("inflight.txt")).unwrap(),
            "creating"
        );
    }
}

#[derive(Debug, Error)]
pub enum WorkspaceError {
    #[error(transparent)]
    Worktree(#[from] WorktreeError),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("No repositories provided")]
    NoRepositories,
    #[error("Unsafe workspace path outside Dimo-owned storage: {0}")]
    UnsafeWorkspacePath(PathBuf),
    #[error("Partial workspace creation failed: {0}")]
    PartialCreation(String),
}

/// Info about a single repo's worktree within a workspace
#[derive(Debug, Clone)]
pub struct RepoWorktree {
    pub repo_id: Uuid,
    pub repo_name: String,
    pub source_repo_path: PathBuf,
    pub worktree_path: PathBuf,
}

/// A container directory holding worktrees for all project repos
#[derive(Debug, Clone)]
pub struct WorktreeContainer {
    pub workspace_dir: PathBuf,
    pub worktrees: Vec<RepoWorktree>,
}

pub struct WorkspaceManager;

impl WorkspaceManager {
    const CUSTOM_WORKSPACE_DIR_NAME: &'static str = ".dimo-workspaces";

    fn normalize_lexical(path: &Path) -> PathBuf {
        let stripped = utils::path::normalize_windows_extended_path_prefix(path);
        let mut out = PathBuf::new();
        for component in stripped.components() {
            match component {
                Component::Prefix(prefix) => out.push(prefix.as_os_str()),
                Component::RootDir => out.push(Component::RootDir.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => {
                    let can_pop = matches!(out.components().next_back(), Some(Component::Normal(_)));
                    if can_pop {
                        out.pop();
                    } else if !out.has_root() {
                        out.push(Component::ParentDir.as_os_str());
                    }
                }
                Component::Normal(seg) => out.push(seg),
            }
        }
        out
    }

    pub(crate) fn canonicalize_for_safety(path: &Path) -> PathBuf {
        let stripped = utils::path::normalize_windows_extended_path_prefix(path);
        if let Ok(canon) = dunce::canonicalize(&stripped) {
            return utils::path::normalize_windows_extended_path_prefix(canon);
        }

        // Resolve left-to-right so existing symlink ancestors are canonicalized and
        // non-existent `.` / `..` segments cannot bypass prefix containment.
        let mut resolved = PathBuf::new();
        for component in stripped.components() {
            match component {
                Component::Prefix(prefix) => resolved.push(prefix.as_os_str()),
                Component::RootDir => resolved.push(Component::RootDir.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => {
                    if !resolved.as_os_str().is_empty()
                        && let Ok(canon) = dunce::canonicalize(&resolved)
                    {
                        resolved = utils::path::normalize_windows_extended_path_prefix(canon);
                    }
                    let can_pop = matches!(
                        resolved.components().next_back(),
                        Some(Component::Normal(_))
                    );
                    if can_pop {
                        resolved.pop();
                    } else if !resolved.has_root() {
                        resolved.push(Component::ParentDir.as_os_str());
                    }
                }
                Component::Normal(segment) => {
                    resolved.push(segment);
                    if let Ok(canon) = dunce::canonicalize(&resolved) {
                        resolved = utils::path::normalize_windows_extended_path_prefix(canon);
                    } else if let Ok(meta) = std::fs::symlink_metadata(&resolved)
                        && meta.file_type().is_symlink()
                        && let Ok(target) = std::fs::read_link(&resolved)
                    {
                        let next = if target.is_absolute() {
                            target
                        } else {
                            resolved
                                .parent()
                                .map(|parent| parent.join(&target))
                                .unwrap_or(target)
                        };
                        resolved = Self::normalize_lexical(&next);
                    }
                }
            }
        }
        resolved
    }

    fn component_matches(a: Component<'_>, b: Component<'_>) -> bool {
        #[cfg(windows)]
        {
            match (a, b) {
                (Component::Prefix(pa), Component::Prefix(pb)) => pa
                    .as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&pb.as_os_str().to_string_lossy()),
                (Component::Normal(na), Component::Normal(nb)) => na
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&nb.to_string_lossy()),
                _ => a == b,
            }
        }
        #[cfg(not(windows))]
        {
            a == b
        }
    }

    pub(crate) fn paths_equal(a: &Path, b: &Path) -> bool {
        let a_comps: Vec<_> = a.components().collect();
        let b_comps: Vec<_> = b.components().collect();
        a_comps.len() == b_comps.len()
            && a_comps
                .into_iter()
                .zip(b_comps)
                .all(|(ca, cb)| Self::component_matches(ca, cb))
    }

    pub(crate) fn is_strict_descendant(path: &Path, base: &Path) -> bool {
        let path_comps: Vec<_> = path.components().collect();
        let base_comps: Vec<_> = base.components().collect();
        if base_comps.is_empty() || path_comps.len() <= base_comps.len() {
            return false;
        }
        let prefix_matches = base_comps
            .iter()
            .copied()
            .zip(path_comps.iter().copied())
            .all(|(b, p)| Self::component_matches(b, p));
        if !prefix_matches {
            return false;
        }
        path_comps[base_comps.len()..]
            .iter()
            .all(|c| matches!(c, Component::Normal(_)))
    }

    fn is_custom_workspace_dir_name(name: &str) -> bool {
        #[cfg(windows)]
        {
            name.eq_ignore_ascii_case(Self::CUSTOM_WORKSPACE_DIR_NAME)
        }
        #[cfg(not(windows))]
        {
            name == Self::CUSTOM_WORKSPACE_DIR_NAME
        }
    }

    pub(crate) fn is_app_owned_workspace_base_dir(path: &Path) -> bool {
        let path = Self::canonicalize_for_safety(path);
        let configured_base =
            Self::canonicalize_for_safety(&WorktreeManager::get_worktree_base_dir());
        if Self::paths_equal(&path, &configured_base) {
            return true;
        }

        let default_base =
            Self::canonicalize_for_safety(&WorktreeManager::get_default_worktree_base_dir());
        if Self::paths_equal(&path, &default_base) {
            return true;
        }

        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(Self::is_custom_workspace_dir_name)
    }

    pub fn is_app_owned_workspace_dir_within(path: &Path, base_dir: &Path) -> bool {
        let path = Self::canonicalize_for_safety(path);
        let base = Self::canonicalize_for_safety(base_dir);
        Self::is_strict_descendant(&path, &base)
    }

    pub fn is_app_owned_workspace_dir(path: &Path) -> bool {
        let path = Self::canonicalize_for_safety(path);
        let configured_base =
            Self::canonicalize_for_safety(&WorktreeManager::get_worktree_base_dir());
        if Self::is_strict_descendant(&path, &configured_base) {
            return true;
        }

        let default_base =
            Self::canonicalize_for_safety(&WorktreeManager::get_default_worktree_base_dir());
        if Self::is_strict_descendant(&path, &default_base) {
            return true;
        }

        path.ancestors().skip(1).any(|ancestor| {
            ancestor
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(Self::is_custom_workspace_dir_name)
        })
    }

    fn overlaps_known_repo(path: &Path, repos: &[Repo]) -> bool {
        let path = Self::canonicalize_for_safety(path);

        repos.iter().any(|repo| {
            let repo_path = Self::canonicalize_for_safety(&repo.path);
            Self::paths_equal(&path, &repo_path)
                || Self::is_strict_descendant(&path, &repo_path)
                || Self::is_strict_descendant(&repo_path, &path)
        })
    }

    fn refuse_unsafe_cleanup(path: &Path, repos: &[Repo]) -> bool {
        if !Self::is_app_owned_workspace_dir(path) {
            warn!(
                "Refusing to clean workspace path outside Dimo-owned workspace storage: {}",
                path.display()
            );
            return true;
        }

        if Self::overlaps_known_repo(path, repos) {
            warn!(
                "Refusing to clean workspace path that overlaps a registered repository: {}",
                path.display()
            );
            return true;
        }

        false
    }

    pub fn validate_workspace_container_path(path: &Path) -> Result<(), WorkspaceError> {
        if Self::is_app_owned_workspace_dir(path) {
            return Ok(());
        }

        warn!(
            "Refusing to use workspace path outside Dimo-owned workspace storage: {}",
            path.display()
        );
        Err(WorkspaceError::UnsafeWorkspacePath(path.to_path_buf()))
    }

    /// Create a workspace with worktrees for all repositories.
    /// On failure, rolls back any already-created worktrees.
    pub async fn create_workspace(
        workspace_dir: &Path,
        repos: &[RepoWorkspaceInput],
        branch_name: &str,
    ) -> Result<WorktreeContainer, WorkspaceError> {
        if repos.is_empty() {
            return Err(WorkspaceError::NoRepositories);
        }
        Self::validate_workspace_container_path(workspace_dir)?;

        info!(
            "Creating workspace at {} with {} repositories",
            workspace_dir.display(),
            repos.len()
        );

        tokio::fs::create_dir_all(workspace_dir).await?;

        let mut created_worktrees: Vec<RepoWorktree> = Vec::new();

        for input in repos {
            let dir_name = input.effective_dir_name();
            let worktree_path = workspace_dir.join(dir_name);

            debug!(
                "Creating worktree for repo '{}' at {}",
                dir_name,
                worktree_path.display()
            );

            match WorktreeManager::create_worktree(
                &input.repo.path,
                branch_name,
                &worktree_path,
                &input.target_branch,
                true,
            )
            .await
            {
                Ok(()) => {
                    created_worktrees.push(RepoWorktree {
                        repo_id: input.repo.id,
                        repo_name: dir_name.to_string(),
                        source_repo_path: input.repo.path.clone(),
                        worktree_path,
                    });
                }
                Err(e) => {
                    error!(
                        "Failed to create worktree for repo '{}': {}. Rolling back...",
                        dir_name, e
                    );

                    // Rollback: cleanup all worktrees we've created so far
                    Self::cleanup_created_worktrees(&created_worktrees).await;

                    // Also remove the workspace directory if it's empty
                    if let Err(cleanup_err) = tokio::fs::remove_dir(workspace_dir).await {
                        debug!(
                            "Could not remove workspace dir during rollback: {}",
                            cleanup_err
                        );
                    }

                    return Err(WorkspaceError::PartialCreation(format!(
                        "Failed to create worktree for repo '{}': {}",
                        dir_name, e
                    )));
                }
            }
        }

        info!(
            "Successfully created workspace with {} worktrees",
            created_worktrees.len()
        );

        Ok(WorktreeContainer {
            workspace_dir: workspace_dir.to_path_buf(),
            worktrees: created_worktrees,
        })
    }

    /// Copy uncommitted tracked/untracked files from each source repo into the
    /// matching worktree. Source checkouts are left unchanged.
    pub async fn copy_uncommitted_changes(
        workspace_dir: &Path,
        repos: &[Repo],
    ) -> Result<(), WorkspaceError> {
        for repo in repos {
            let dest = workspace_dir.join(&repo.name);
            let source = repo.path.clone();
            tokio::task::spawn_blocking(move || {
                GitService::new().copy_uncommitted_changes(&source, &dest)
            })
            .await
            .map_err(|error| WorkspaceError::PartialCreation(format!("Task join error: {error}")))?
            .map_err(WorktreeError::from)?;
        }
        Ok(())
    }

    /// Copy uncommitted tracked/untracked files from each source repo into its
    /// disambiguated member worktree directory.
    pub async fn copy_uncommitted_changes_for_members(
        workspace_dir: &Path,
        repos: &[RepoWorkspaceInput],
    ) -> Result<(), WorkspaceError> {
        for input in repos {
            let dest = workspace_dir.join(input.effective_dir_name());
            let source = input.repo.path.clone();
            tokio::task::spawn_blocking(move || {
                GitService::new().copy_uncommitted_changes(&source, &dest)
            })
            .await
            .map_err(|error| WorkspaceError::PartialCreation(format!("Task join error: {error}")))?
            .map_err(WorktreeError::from)?;
        }
        Ok(())
    }

    /// Ensure all worktrees in a workspace exist (for cold restart scenarios)
    pub async fn ensure_workspace_exists(
        workspace_dir: &Path,
        repos: &[RepoWorkspaceInput],
        branch_name: &str,
    ) -> Result<(), WorkspaceError> {
        if repos.is_empty() {
            return Err(WorkspaceError::NoRepositories);
        }
        Self::validate_workspace_container_path(workspace_dir)?;

        // Try legacy migration first (single repo projects only)
        // Old layout had worktree directly at workspace_dir; new layout has it at workspace_dir/{repo_name}
        if repos.len() == 1
            && repos[0].member_dir_name.is_none()
            && Self::migrate_legacy_worktree(workspace_dir, &repos[0].repo).await?
        {
            return Ok(());
        }

        if !workspace_dir.exists() {
            tokio::fs::create_dir_all(workspace_dir).await?;
        }

        for input in repos {
            let dir_name = input.effective_dir_name();
            let worktree_path = workspace_dir.join(dir_name);

            debug!(
                "Ensuring worktree exists for repo '{}' at {}",
                dir_name,
                worktree_path.display()
            );

            WorktreeManager::ensure_worktree_exists_from_ref(
                &input.repo.path,
                branch_name,
                &worktree_path,
                Some(input.target_branch.as_str()).filter(|branch| !branch.trim().is_empty()),
            )
            .await?;
        }

        Ok(())
    }

    /// Clean up all worktrees in a workspace
    pub async fn cleanup_workspace(
        workspace_dir: &Path,
        repos: &[Repo],
    ) -> Result<(), WorkspaceError> {
        let members: Vec<(Repo, String)> = repos
            .iter()
            .map(|repo| (repo.clone(), repo.name.clone()))
            .collect();
        Self::cleanup_workspace_entries(workspace_dir, &members).await
    }

    /// Clean up all member worktrees in a workspace, respecting disambiguated `member_dir_name`.
    pub async fn cleanup_workspace_members(
        workspace_dir: &Path,
        members: &[RepoWithTargetBranch],
    ) -> Result<(), WorkspaceError> {
        let entries: Vec<(Repo, String)> = members
            .iter()
            .map(|member| (member.repo.clone(), member.effective_dir_name().to_string()))
            .collect();
        Self::cleanup_workspace_entries(workspace_dir, &entries).await
    }

    async fn cleanup_workspace_entries(
        workspace_dir: &Path,
        entries: &[(Repo, String)],
    ) -> Result<(), WorkspaceError> {
        info!("Cleaning up workspace at {}", workspace_dir.display());
        let repos: Vec<Repo> = entries.iter().map(|(repo, _)| repo.clone()).collect();
        if Self::refuse_unsafe_cleanup(workspace_dir, &repos) {
            return Err(WorkspaceError::UnsafeWorkspacePath(
                workspace_dir.to_path_buf(),
            ));
        }

        let cleanup_data: Vec<WorktreeCleanup> = entries
            .iter()
            .map(|(repo, dir_name)| {
                let worktree_path = workspace_dir.join(dir_name);
                WorktreeCleanup::new(worktree_path, Some(repo.path.clone()))
            })
            .collect();

        WorktreeManager::batch_cleanup_worktrees(&cleanup_data).await?;

        // Remove the workspace directory itself
        if workspace_dir.exists() {
            tokio::fs::remove_dir_all(workspace_dir).await?;
        }

        // If this was a 2-level bundle container, remove its parent slug dir when now empty.
        let dir_for_parent = workspace_dir.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || {
            remove_empty_parent_slug_dir_sync(&dir_for_parent);
        })
        .await;

        Ok(())
    }

    /// Get the base directory for workspaces (same as worktree base dir)
    pub fn get_workspace_base_dir() -> PathBuf {
        WorktreeManager::get_worktree_base_dir()
    }

    /// Migrate a legacy single-worktree layout to the new workspace layout.
    /// Old layout: workspace_dir IS the worktree
    /// New layout: workspace_dir contains worktrees at workspace_dir/{repo_name}
    ///
    /// Returns Ok(true) if migration was performed, Ok(false) if no migration needed.
    pub async fn migrate_legacy_worktree(
        workspace_dir: &Path,
        repo: &Repo,
    ) -> Result<bool, WorkspaceError> {
        if workspace_dir.join(BUNDLE_OWNERSHIP_FILE).exists() {
            return Ok(false);
        }

        let expected_worktree_path = workspace_dir.join(&repo.name);

        // Detect old-style: workspace_dir exists AND has .git file (worktree marker)
        // AND expected new location doesn't exist
        let git_file = workspace_dir.join(".git");
        let is_old_style = workspace_dir.exists()
            && git_file.exists()
            && git_file.is_file() // .git file = worktree, .git dir = main repo
            && !expected_worktree_path.exists();

        if !is_old_style {
            return Ok(false);
        }

        info!(
            "Detected legacy worktree at {}, migrating to new layout",
            workspace_dir.display()
        );

        // Move old worktree to temp location (can't move into subdirectory of itself)
        let temp_name = format!(
            "{}-migrating",
            workspace_dir
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
        );
        let temp_path = workspace_dir.with_file_name(temp_name);

        WorktreeManager::move_worktree(&repo.path, workspace_dir, &temp_path).await?;

        // Create new workspace directory
        tokio::fs::create_dir_all(workspace_dir).await?;

        // Move worktree to final location using git worktree move
        WorktreeManager::move_worktree(&repo.path, &temp_path, &expected_worktree_path).await?;

        if temp_path.exists() {
            let _ = tokio::fs::remove_dir_all(&temp_path).await;
        }

        info!(
            "Successfully migrated legacy worktree to {}",
            expected_worktree_path.display()
        );

        Ok(true)
    }

    /// Helper to cleanup worktrees during rollback
    async fn cleanup_created_worktrees(worktrees: &[RepoWorktree]) {
        for worktree in worktrees {
            let cleanup = WorktreeCleanup::new(
                worktree.worktree_path.clone(),
                Some(worktree.source_repo_path.clone()),
            );

            if let Err(e) = WorktreeManager::cleanup_worktree(&cleanup).await {
                error!(
                    "Failed to cleanup worktree '{}' during rollback: {}",
                    worktree.repo_name, e
                );
            }
        }
    }

    pub async fn cleanup_orphan_workspaces(db: &Pool<Sqlite>) {
        if std::env::var("DISABLE_WORKTREE_CLEANUP").is_ok() {
            info!(
                "Orphan workspace cleanup is disabled via DISABLE_WORKTREE_CLEANUP environment variable"
            );
            return;
        }

        // Always clean up the default directory
        let default_dir = WorktreeManager::get_default_worktree_base_dir();
        Self::cleanup_orphans_in_directory(db, &default_dir).await;

        // Also clean up custom directory if it's different from the default
        let current_dir = Self::get_workspace_base_dir();
        if current_dir != default_dir {
            Self::cleanup_orphans_in_directory(db, &current_dir).await;
        }
    }

    async fn collect_protected_workspace_paths(
        db: &Pool<Sqlite>,
    ) -> Result<Vec<PathBuf>, sqlx::Error> {
        let mut protected = Vec::new();

        let container_refs: Vec<String> = sqlx::query_scalar(
            "SELECT container_ref FROM workspaces WHERE container_ref IS NOT NULL",
        )
        .fetch_all(db)
        .await?;
        for raw in container_refs {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                protected.push(Self::canonicalize_for_safety(Path::new(trimmed)));
            }
        }

        #[derive(serde::Deserialize)]
        struct IntentContainerDir {
            container_dir: Option<PathBuf>,
        }

        let in_progress_intents = WorkspaceBundleIntent::find_in_progress(db).await?;
        for intent in in_progress_intents {
            if let Ok(parsed) = serde_json::from_str::<IntentContainerDir>(&intent.manifest_json)
                && let Some(dir) = parsed.container_dir
                && !dir.as_os_str().is_empty()
            {
                protected.push(Self::canonicalize_for_safety(&dir));
            }
        }

        Ok(protected)
    }

    fn is_exact_protected_path(path: &Path, protected: &[PathBuf]) -> bool {
        let canon = Self::canonicalize_for_safety(path);
        protected.iter().any(|p| Self::paths_equal(&canon, p))
    }

    fn is_path_or_descendant_protected(path: &Path, protected: &[PathBuf]) -> bool {
        let canon = Self::canonicalize_for_safety(path);
        protected
            .iter()
            .any(|p| Self::paths_equal(&canon, p) || Self::is_strict_descendant(p, &canon))
    }

    async fn cleanup_orphans_in_directory(db: &Pool<Sqlite>, workspace_base_dir: &Path) {
        if !Self::is_app_owned_workspace_base_dir(workspace_base_dir) {
            warn!(
                "Skipping orphan cleanup for non Dimo-owned workspace directory: {}",
                workspace_base_dir.display()
            );
            return;
        }

        if !workspace_base_dir.exists() {
            debug!(
                "Workspace base directory {} does not exist, skipping orphan cleanup",
                workspace_base_dir.display()
            );
            return;
        }

        let protected = match Self::collect_protected_workspace_paths(db).await {
            Ok(paths) => paths,
            Err(e) => {
                warn!(
                    "Failed to query active workspaces/intents before orphan cleanup: {}",
                    e
                );
                return;
            }
        };

        let entries = match std::fs::read_dir(workspace_base_dir) {
            Ok(entries) => entries,
            Err(e) => {
                error!(
                    "Failed to read workspace base directory {}: {}",
                    workspace_base_dir.display(),
                    e
                );
                return;
            }
        };

        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    warn!("Failed to read directory entry: {}", e);
                    continue;
                }
            };

            let path = entry.path();
            if !path.is_dir() {
                continue;
            }

            let workspace_path_str = path.to_string_lossy().to_string();
            if path.join(".dimo-initialization.json").exists()
                || path.join(".dimo-deletion.json").exists()
            {
                debug!(
                    "Preserving workspace lifecycle evidence for explicit recovery: {}",
                    workspace_path_str
                );
                continue;
            }

            if Self::is_exact_protected_path(&path, &protected) {
                continue;
            }

            if Self::is_project_slug_grouping_dir(&protected, &path) {
                let child_entries = match std::fs::read_dir(&path) {
                    Ok(entries) => entries,
                    Err(e) => {
                        warn!(
                            "Failed to read project workspace grouping directory {}: {}",
                            path.display(),
                            e
                        );
                        continue;
                    }
                };
                for child_entry in child_entries.flatten() {
                    let child_path = child_entry.path();
                    if !child_path.is_dir() {
                        continue;
                    }
                    Self::cleanup_orphan_candidate_dir(db, &child_path).await;
                }

                // Remove the grouping directory only if it is now completely empty and unprotected.
                if let Ok(fresh_protected) = Self::collect_protected_workspace_paths(db).await
                    && !Self::is_path_or_descendant_protected(&path, &fresh_protected)
                    && let Ok(mut remaining) = std::fs::read_dir(&path)
                    && remaining.next().is_none()
                    && let Err(e) = tokio::fs::remove_dir(&path).await
                {
                    debug!(
                        "Could not remove empty project workspace grouping directory {}: {}",
                        path.display(),
                        e
                    );
                }
                continue;
            }

            Self::cleanup_orphan_candidate_dir(db, &path).await;
        }
    }

    async fn cleanup_orphan_candidate_dir(db: &Pool<Sqlite>, path: &Path) {
        let workspace_path_str = path.to_string_lossy().to_string();
        if path.join(".dimo-initialization.json").exists()
            || path.join(".dimo-deletion.json").exists()
        {
            debug!(
                "Preserving workspace lifecycle evidence for explicit recovery: {}",
                workspace_path_str
            );
            return;
        }
        let protected = match Self::collect_protected_workspace_paths(db).await {
            Ok(paths) => paths,
            Err(e) => {
                warn!(
                    "Skipping orphan deletion for {} because active workspace query failed: {}",
                    workspace_path_str, e
                );
                return;
            }
        };
        if Self::is_path_or_descendant_protected(path, &protected) {
            debug!(
                "Preserving workspace directory referenced by active workspace or in-progress intent: {}",
                workspace_path_str
            );
            return;
        }

        info!("Found orphaned workspace: {}", workspace_path_str);
        if let Err(e) = Self::cleanup_workspace_without_repos(path).await {
            error!(
                "Failed to remove orphaned workspace {}: {}",
                workspace_path_str, e
            );
        } else {
            info!(
                "Successfully removed orphaned workspace: {}",
                workspace_path_str
            );
        }
    }

    fn dir_has_child_git_worktree(dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let child = entry.path();
            child.is_dir() && child.join(".git").exists()
        })
    }

    /// Detect whether `dir` is a 2-level `<primary-project-slug>/` grouping directory rather than
    /// a direct workspace container (`<ws-id>/`).
    fn is_project_slug_grouping_dir(protected: &[PathBuf], dir: &Path) -> bool {
        if dir.join(BUNDLE_OWNERSHIP_FILE).exists()
            || dir.join(".dimo-initialization.json").exists()
            || dir.join(".dimo-deletion.json").exists()
        {
            return false;
        }

        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };

        let mut child_dirs = Vec::new();
        for entry in entries.flatten() {
            let child = entry.path();
            if child.is_dir() {
                child_dirs.push(child);
            }
        }

        // Inspect ALL children before ever returning false: any child with workspace lifecycle
        // markers or referenced by an active workspace / in-progress bundle intent proves `dir`
        // is a grouping directory even if a stray `.git` directory sits alongside it.
        for child in &child_dirs {
            if child.join(BUNDLE_OWNERSHIP_FILE).exists()
                || child.join(".dimo-initialization.json").exists()
                || child.join(".dimo-deletion.json").exists()
                || Self::is_path_or_descendant_protected(child, protected)
            {
                return true;
            }
        }

        if dir.join(".git").exists() || child_dirs.iter().any(|child| child.join(".git").exists()) {
            return false;
        }

        child_dirs
            .iter()
            .any(|child| Self::dir_has_child_git_worktree(child))
    }

    async fn cleanup_workspace_without_repos(workspace_dir: &Path) -> Result<(), WorkspaceError> {
        info!(
            "Cleaning up orphaned workspace at {}",
            workspace_dir.display()
        );
        if !Self::is_app_owned_workspace_dir(workspace_dir) {
            warn!(
                "Refusing to remove orphan workspace outside Dimo-owned storage: {}",
                workspace_dir.display()
            );
            return Ok(());
        }

        let entries = match std::fs::read_dir(workspace_dir) {
            Ok(entries) => entries,
            Err(e) => {
                debug!(
                    "Cannot read workspace directory {}, attempting direct removal: {}",
                    workspace_dir.display(),
                    e
                );
                return tokio::fs::remove_dir_all(workspace_dir)
                    .await
                    .map_err(WorkspaceError::Io);
            }
        };

        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_dir()
                && let Err(e) = WorktreeManager::cleanup_suspected_worktree(&path).await
            {
                warn!("Failed to cleanup suspected worktree: {}", e);
            }
        }

        if workspace_dir.exists()
            && let Err(e) = tokio::fs::remove_dir_all(workspace_dir).await
        {
            debug!(
                "Could not remove workspace directory {}: {}",
                workspace_dir.display(),
                e
            );
        }

        Ok(())
    }
}
