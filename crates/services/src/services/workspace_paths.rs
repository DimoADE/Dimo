use std::path::{Path, PathBuf};

use db::models::{workspace::Workspace, workspace_repo::RepoWithTargetBranch};

#[derive(Clone, Copy)]
pub struct WorkspacePathRepo<'a> {
    pub name: &'a str,
    pub path: &'a Path,
}

fn path_points_at_repo_root(path: &Path, repo_name: &str) -> bool {
    path.file_name()
        .and_then(|segment| segment.to_str())
        .is_some_and(|segment| segment == repo_name)
}

fn trimmed_agent_working_dir(agent_working_dir: Option<&str>) -> Option<&str> {
    agent_working_dir
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
}

fn agent_working_dir_targets_repo_folder(agent_working_dir: Option<&str>, repo_name: &str) -> bool {
    trimmed_agent_working_dir(agent_working_dir)
        .and_then(|dir| dir.split(['/', '\\']).find(|segment| !segment.is_empty()))
        .is_some_and(|segment| segment == repo_name)
}

fn segments_to_path_string(segments: impl IntoIterator<Item = String>) -> String {
    let mut path = PathBuf::new();
    for segment in segments {
        path.push(segment);
    }
    path.to_string_lossy().to_string()
}

pub fn workspace_base_dir(
    container_ref: &Path,
    use_worktree: bool,
    repo: Option<WorkspacePathRepo<'_>>,
) -> PathBuf {
    let Some(repo) = repo else {
        return container_ref.to_path_buf();
    };

    if !use_worktree {
        return repo.path.to_path_buf();
    }

    if path_points_at_repo_root(container_ref, repo.name) {
        return container_ref
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| container_ref.to_path_buf());
    }

    container_ref.to_path_buf()
}

pub fn local_runtime_workspace_base_dir(
    container_ref: &Path,
    use_worktree: bool,
    repo: Option<WorkspacePathRepo<'_>>,
) -> PathBuf {
    let Some(repo) = repo else {
        return container_ref.to_path_buf();
    };

    if !use_worktree {
        return repo.path.to_path_buf();
    }

    container_ref.to_path_buf()
}

pub fn normalize_agent_working_dir(
    agent_working_dir: Option<&str>,
    use_worktree: bool,
    container_ref: &Path,
    repo_name: Option<&str>,
) -> Option<String> {
    let raw = trimmed_agent_working_dir(agent_working_dir)?;
    let Some(repo_name) = repo_name else {
        return Some(raw.to_string());
    };

    let base_is_repo_root = !use_worktree || path_points_at_repo_root(container_ref, repo_name);
    let mut segments = raw
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();

    if base_is_repo_root && segments.first().is_some_and(|segment| segment == repo_name) {
        segments.remove(0);
        return if segments.is_empty() {
            None
        } else {
            Some(segments_to_path_string(segments))
        };
    }

    if use_worktree
        && !base_is_repo_root
        && segments.first().is_none_or(|segment| segment != repo_name)
    {
        segments.insert(0, repo_name.to_string());
        return Some(segments_to_path_string(segments));
    }

    Some(raw.to_string())
}

/// Resolve a workspace repository path, preferring an explicit disambiguated
/// `member_dir_name` over `repo_name` when present.
pub fn workspace_repo_path(
    workspace_root: &Path,
    use_worktree: bool,
    agent_working_dir: Option<&str>,
    repo_name: &str,
    member_dir_name: Option<&str>,
    workspace_root_is_git_checkout: bool,
) -> PathBuf {
    if !use_worktree {
        return workspace_root.to_path_buf();
    }

    if let Some(dir_name) = member_dir_name.map(str::trim).filter(|dir| !dir.is_empty()) {
        return workspace_root.join(dir_name);
    }

    if workspace_root_is_git_checkout {
        return workspace_root.to_path_buf();
    }

    if agent_working_dir_targets_repo_folder(agent_working_dir, repo_name) {
        return workspace_root.join(repo_name);
    }

    if trimmed_agent_working_dir(agent_working_dir).is_some() {
        return workspace_root.to_path_buf();
    }

    workspace_root.join(repo_name)
}

pub fn workspace_base_path_for_members(
    workspace: &Workspace,
    container_ref: &str,
    members: &[RepoWithTargetBranch],
) -> PathBuf {
    match members {
        [member] if !workspace.use_worktree => member.repo.path.clone(),
        _ => PathBuf::from(container_ref),
    }
}

pub fn resolve_workspace_agent_working_dir(
    workspace: &Workspace,
    container_ref: &str,
    members: &[RepoWithTargetBranch],
) -> Option<String> {
    normalized_agent_working_dir_for_members(workspace, container_ref, members)
        .or_else(|| infer_member_working_dir(workspace, container_ref, members))
}

fn workspace_repo_root_for_members(
    workspace: &Workspace,
    container_ref: &str,
    members: &[RepoWithTargetBranch],
) -> PathBuf {
    let target = match members {
        [member] => Some(member),
        _ => members.iter().find(|member| member.is_primary),
    };
    let Some(member) = target else {
        return PathBuf::from(container_ref);
    };
    if !workspace.use_worktree {
        return member.repo.path.clone();
    }
    let mut workspace = workspace.clone();
    workspace.container_ref = Some(container_ref.to_string());
    workspace
        .repo_path_for_workspace_repo(member)
        .unwrap_or_else(|| PathBuf::from(container_ref))
}

/// Absolute directory passed to `Command::current_dir`, ACP `session/new`, and
/// workspace-relative asset staging (`.vibe-images/`). Relative workspace folders
/// such as a managed worktree's repo name must be joined to the container.
pub fn resolve_absolute_workspace_agent_working_dir(
    workspace: &Workspace,
    container_ref: &str,
    members: &[RepoWithTargetBranch],
) -> String {
    let base = workspace_base_path_for_members(workspace, container_ref, members);
    if let Some(working_dir) =
        resolve_workspace_agent_working_dir(workspace, container_ref, members)
    {
        let path = PathBuf::from(&working_dir);
        if path.is_absolute() {
            return working_dir;
        }
        return base.join(path).to_string_lossy().into_owned();
    }
    workspace_repo_root_for_members(workspace, container_ref, members)
        .to_string_lossy()
        .into_owned()
}

fn normalized_agent_working_dir_for_members(
    workspace: &Workspace,
    container_ref: &str,
    members: &[RepoWithTargetBranch],
) -> Option<String> {
    let raw = workspace
        .agent_working_dir
        .as_deref()
        .map(str::trim)
        .filter(|directory| !directory.is_empty())?;
    let [member] = members else {
        return Some(raw.to_string());
    };
    let dir_name = member.effective_dir_name();
    let container_is_repo_root =
        single_member_base_path_is_repo_root(workspace, container_ref, member);
    let mut segments = raw
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    if container_is_repo_root
        && segments
            .first()
            .is_some_and(|segment| segment == dir_name || segment == &member.repo.name)
    {
        segments.remove(0);
        return rebuild_relative_path(&segments);
    }
    if workspace.use_worktree
        && !container_is_repo_root
        && segments.first().is_none_or(|segment| segment != dir_name)
    {
        segments.insert(0, dir_name.to_string());
        return rebuild_relative_path(&segments);
    }
    Some(raw.to_string())
}

fn infer_member_working_dir(
    workspace: &Workspace,
    container_ref: &str,
    members: &[RepoWithTargetBranch],
) -> Option<String> {
    match members {
        [member] => {
            let default_working_dir = member
                .repo
                .default_working_dir
                .as_deref()
                .map(str::trim)
                .filter(|directory| !directory.is_empty());
            if !workspace.use_worktree {
                return default_working_dir.map(ToOwned::to_owned);
            }
            let container_is_repo_root =
                single_member_base_path_is_repo_root(workspace, container_ref, member);
            let dir_name = member.effective_dir_name();
            match default_working_dir {
                Some(subdirectory) if container_is_repo_root => Some(subdirectory.to_string()),
                Some(subdirectory) => Some(
                    PathBuf::from(dir_name)
                        .join(subdirectory)
                        .to_string_lossy()
                        .to_string(),
                ),
                None if container_is_repo_root => None,
                None => Some(dir_name.to_string()),
            }
        }
        _ if workspace.use_worktree => {
            let primary = members.iter().find(|member| member.is_primary)?;
            let dir_name = primary.effective_dir_name();
            let default_working_dir = primary
                .repo
                .default_working_dir
                .as_deref()
                .map(str::trim)
                .filter(|directory| !directory.is_empty());
            match default_working_dir {
                Some(subdirectory) => Some(
                    PathBuf::from(dir_name)
                        .join(subdirectory)
                        .to_string_lossy()
                        .to_string(),
                ),
                None => Some(dir_name.to_string()),
            }
        }
        _ => None,
    }
}

fn single_member_base_path_is_repo_root(
    workspace: &Workspace,
    container_ref: &str,
    member: &RepoWithTargetBranch,
) -> bool {
    if !workspace.use_worktree {
        return true;
    }
    let mut next = workspace.clone();
    next.container_ref = Some(container_ref.to_string());
    next.repo_path_for_workspace_repo(member)
        .is_some_and(|path| path == Path::new(container_ref))
}

fn rebuild_relative_path(segments: &[String]) -> Option<String> {
    if segments.is_empty() {
        return None;
    }
    let mut path = PathBuf::new();
    for segment in segments {
        path.push(segment);
    }
    Some(path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        WorkspacePathRepo, local_runtime_workspace_base_dir, normalize_agent_working_dir,
        workspace_base_dir, workspace_repo_path,
    };

    fn repo<'a>(name: &'a str, path: &'a Path) -> WorkspacePathRepo<'a> {
        WorkspacePathRepo { name, path }
    }

    fn path_string(segments: &[&str]) -> String {
        let mut path = PathBuf::new();
        for segment in segments {
            path.push(segment);
        }
        path.to_string_lossy().to_string()
    }

    #[test]
    fn workspace_base_dir_uses_repo_path_without_worktree() {
        let repo_path = PathBuf::from("C:/repo");

        assert_eq!(
            workspace_base_dir(
                Path::new("C:/workspace"),
                false,
                Some(repo("repo", &repo_path))
            ),
            repo_path
        );
    }

    #[test]
    fn workspace_base_dir_returns_parent_when_container_points_at_repo_root() {
        assert_eq!(
            workspace_base_dir(
                Path::new("C:/workspace/repo"),
                true,
                Some(repo("repo", Path::new("C:/source/repo")))
            ),
            PathBuf::from("C:/workspace")
        );
    }

    #[test]
    fn local_runtime_workspace_base_dir_uses_repo_path_without_worktree() {
        let repo_path = PathBuf::from("C:/source/repo");

        assert_eq!(
            local_runtime_workspace_base_dir(
                Path::new("C:/workspace"),
                false,
                Some(repo("repo", &repo_path))
            ),
            repo_path
        );
    }

    #[test]
    fn local_runtime_workspace_base_dir_keeps_direct_checkout_root() {
        assert_eq!(
            local_runtime_workspace_base_dir(
                Path::new("C:/workspace/repo"),
                true,
                Some(repo("repo", Path::new("C:/source/repo")))
            ),
            PathBuf::from("C:/workspace/repo")
        );
    }

    #[test]
    fn local_runtime_workspace_base_dir_keeps_container_for_multi_repo_workspace() {
        assert_eq!(
            local_runtime_workspace_base_dir(Path::new("C:/workspace"), true, None),
            PathBuf::from("C:/workspace")
        );
    }

    #[test]
    fn normalize_agent_working_dir_strips_repo_prefix_for_repo_root_base() {
        assert_eq!(
            normalize_agent_working_dir(
                Some("repo/crates/services"),
                true,
                Path::new("C:/workspace/repo"),
                Some("repo")
            ),
            Some(path_string(&["crates", "services"]))
        );
    }

    #[test]
    fn normalize_agent_working_dir_adds_repo_prefix_for_workspace_base() {
        assert_eq!(
            normalize_agent_working_dir(
                Some("crates/services"),
                true,
                Path::new("C:/workspace"),
                Some("repo")
            ),
            Some(path_string(&["repo", "crates", "services"]))
        );
    }

    #[test]
    fn workspace_repo_path_preserves_direct_checkout_root() {
        assert_eq!(
            workspace_repo_path(
                Path::new("C:/workspace/repo"),
                true,
                None,
                "repo",
                None,
                true
            ),
            PathBuf::from("C:/workspace/repo")
        );
    }

    #[test]
    fn workspace_repo_path_uses_repo_folder_when_agent_dir_targets_repo() {
        assert_eq!(
            workspace_repo_path(
                Path::new("C:/workspace"),
                true,
                Some("repo/crates/services"),
                "repo",
                None,
                false
            ),
            PathBuf::from("C:/workspace/repo")
        );
    }

    #[test]
    fn workspace_repo_path_uses_workspace_root_when_agent_dir_is_subdir() {
        assert_eq!(
            workspace_repo_path(
                Path::new("C:/workspace"),
                true,
                Some("crates/services"),
                "repo",
                None,
                false
            ),
            PathBuf::from("C:/workspace")
        );
    }

    #[test]
    fn workspace_repo_path_prefers_disambiguated_member_dir_name() {
        assert_eq!(
            workspace_repo_path(
                Path::new("C:/workspace/bundle-1"),
                true,
                Some("crates/services"),
                "api",
                Some("team-a-api"),
                false
            ),
            PathBuf::from("C:/workspace/bundle-1/team-a-api")
        );
        assert_eq!(
            workspace_repo_path(
                Path::new("C:/source/api"),
                false,
                None,
                "api",
                Some("team-a-api"),
                false
            ),
            PathBuf::from("C:/source/api")
        );
    }
}
