use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use git2::{BranchType, Reference, Repository, Sort};

use crate::{Commit, CommitGraph, CommitGraphNode, GitService, GitServiceError, HeadInfo};

impl GitService {
    pub(crate) fn get_branch_status_inner(
        &self,
        repo: &Repository,
        branch_ref: &Reference,
        base_branch_ref: &Reference,
    ) -> Result<(usize, usize), GitServiceError> {
        let (a, b) = repo.graph_ahead_behind(
            branch_ref.target().ok_or(GitServiceError::BranchNotFound(
                "Branch not found".to_string(),
            ))?,
            base_branch_ref
                .target()
                .ok_or(GitServiceError::BranchNotFound(
                    "Branch not found".to_string(),
                ))?,
        )?;
        Ok((a, b))
    }

    pub fn get_branch_status(
        &self,
        repo_path: &Path,
        branch_name: &str,
        base_branch_name: &str,
    ) -> Result<(usize, usize), GitServiceError> {
        let repo = Repository::open(repo_path)?;
        let branch = Self::find_branch(&repo, branch_name)?;
        let base_branch = Self::find_branch(&repo, base_branch_name)?;
        self.get_branch_status_inner(
            &repo,
            &branch.into_reference(),
            &base_branch.into_reference(),
        )
    }

    /// Collect commit messages from `branch_name` that are ahead of `base_branch_name`.
    /// Returns messages in chronological order (oldest first).
    pub fn get_branch_commit_messages(
        &self,
        repo_path: &Path,
        branch_name: &str,
        base_branch_name: &str,
    ) -> Result<Vec<String>, GitServiceError> {
        let repo = Repository::open(repo_path)?;
        let branch = Self::find_branch(&repo, branch_name)?;
        let base_branch = Self::find_branch(&repo, base_branch_name)?;

        let branch_oid = branch.get().peel_to_commit()?.id();
        let base_oid = base_branch.get().peel_to_commit()?.id();

        let mut revwalk = repo.revwalk()?;
        revwalk.push(branch_oid)?;
        revwalk.hide(base_oid)?;
        revwalk.set_sorting(Sort::TIME | Sort::REVERSE)?;

        let mut messages = Vec::new();
        for oid_result in revwalk {
            let oid = oid_result?;
            if let Ok(commit) = repo.find_commit(oid)
                && let Some(msg) = commit.message()
            {
                let trimmed = msg.trim();
                if !trimmed.is_empty() {
                    messages.push(trimmed.to_string());
                }
            }
        }

        Ok(messages)
    }

    /// Get the full commit graph for two branches.
    ///
    /// Returns commits from both branches starting from their tips down to
    /// a configurable depth past the merge base, or max_commits total.
    /// Commits are ordered newest-first.
    pub fn get_commit_graph(
        &self,
        repo_path: &Path,
        branch_name: &str,
        base_branch_name: &str,
        max_commits: usize,
    ) -> Result<CommitGraph, GitServiceError> {
        let repo = Repository::open(repo_path)?;
        let branch = Self::find_branch(&repo, branch_name)?;
        let base_branch = Self::find_branch(&repo, base_branch_name)?;

        let branch_oid = branch.get().peel_to_commit()?.id();
        let base_oid = base_branch.get().peel_to_commit()?.id();
        let merge_base = repo.merge_base(branch_oid, base_oid).ok();

        let mut ref_map: HashMap<git2::Oid, Vec<String>> = HashMap::new();
        if let Ok(branches) = repo.branches(None) {
            for (b, _) in branches.flatten() {
                if let Ok(Some(name)) = b.name()
                    && let Ok(commit) = b.get().peel_to_commit()
                {
                    ref_map
                        .entry(commit.id())
                        .or_default()
                        .push(name.to_string());
                }
            }
        }

        let branch_only: HashSet<git2::Oid> = {
            let mut rw = repo.revwalk()?;
            rw.push(branch_oid)?;
            rw.hide(base_oid)?;
            rw.filter_map(|r| r.ok()).collect()
        };

        let mut revwalk = repo.revwalk()?;
        revwalk.push(branch_oid)?;
        revwalk.push(base_oid)?;
        revwalk.set_sorting(Sort::TIME)?;

        let mut nodes = Vec::new();
        let past_merge_base_limit = 5;
        let mut past_merge_base = 0usize;
        let mut found_merge_base = false;

        for (count, oid_result) in revwalk.enumerate() {
            if count >= max_commits {
                break;
            }
            if found_merge_base && past_merge_base >= past_merge_base_limit {
                break;
            }

            let oid = oid_result?;
            let commit = repo.find_commit(oid)?;

            if merge_base == Some(oid) {
                found_merge_base = true;
            }
            if found_merge_base {
                past_merge_base += 1;
            }

            let hash_str = format!("{}", oid);
            let short_hash = hash_str[..7.min(hash_str.len())].to_string();
            let message = commit
                .message()
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let author = commit.author().name().unwrap_or("Unknown").to_string();
            let timestamp = commit.time().seconds();
            let parents: Vec<String> = commit.parent_ids().map(|p| format!("{}", p)).collect();
            let refs = ref_map.get(&oid).cloned().unwrap_or_default();
            let is_current_branch = branch_only.contains(&oid);

            nodes.push(CommitGraphNode {
                hash: short_hash,
                full_hash: hash_str,
                message,
                author,
                timestamp,
                parents,
                refs,
                is_current_branch,
            });
        }

        Ok(CommitGraph {
            nodes,
            merge_base: merge_base.map(|o| format!("{}", o)),
            current_branch: branch_name.to_string(),
            target_branch: base_branch_name.to_string(),
        })
    }

    pub fn get_base_commit(
        &self,
        repo_path: &Path,
        branch_name: &str,
        base_branch_name: &str,
    ) -> Result<Commit, GitServiceError> {
        let repo = Repository::open(repo_path)?;
        let branch = Self::find_branch(&repo, branch_name)?;
        let base_branch = Self::find_branch(&repo, base_branch_name)?;
        let oid = repo
            .merge_base(
                branch.get().peel_to_commit()?.id(),
                base_branch.get().peel_to_commit()?.id(),
            )
            .map_err(GitServiceError::from)?;
        Ok(Commit::new(oid))
    }

    /// Get current HEAD information including branch name and commit OID.
    pub fn get_head_info(&self, repo_path: &Path) -> Result<HeadInfo, GitServiceError> {
        let repo = self.open_repo(repo_path)?;
        let head = repo.head()?;

        let branch = if let Some(branch_name) = head.shorthand() {
            branch_name.to_string()
        } else {
            "HEAD".to_string()
        };

        let oid = if let Some(target_oid) = head.target() {
            target_oid.to_string()
        } else {
            return Err(GitServiceError::InvalidRepository(
                "Repository HEAD has no target commit".to_string(),
            ));
        };

        Ok(HeadInfo { branch, oid })
    }

    pub(crate) fn symbolic_head_branch(repo: &Repository) -> Option<String> {
        let head = repo.find_reference("HEAD").ok()?;
        head.symbolic_target()?
            .strip_prefix("refs/heads/")
            .filter(|name| !name.is_empty())
            .map(ToOwned::to_owned)
    }

    /// Return whether `path` is a valid Git repository (or linked worktree) root.
    /// Does not search parent directories.
    pub fn is_git_repo(&self, path: &Path) -> bool {
        path.is_dir() && self.open_repo(path).is_ok()
    }

    /// Check whether `branch` exists as a local or remote-tracking branch in
    /// `repo_path`, without falling back to `HEAD`.
    pub fn branch_exists(
        &self,
        repo_path: &Path,
        branch: &str,
    ) -> Result<bool, GitServiceError> {
        self.check_branch_exists(repo_path, branch)
    }

    /// Check whether a local branch named `branch` exists in `repo_path`.
    pub fn local_branch_exists(
        &self,
        repo_path: &Path,
        branch: &str,
    ) -> Result<bool, GitServiceError> {
        let repo = self.open_repo(repo_path)?;
        Ok(repo.find_branch(branch, BranchType::Local).is_ok())
    }

    /// Return whether `branch` has any commits not reachable from `base_branch`.
    pub fn has_unmerged_commits(
        &self,
        repo_path: &Path,
        branch: &str,
        base_branch: &str,
    ) -> Result<bool, GitServiceError> {
        let repo = self.open_repo(repo_path)?;
        let branch_ref = Self::find_branch(&repo, branch)?;
        let base_ref = Self::find_branch(&repo, base_branch)?;
        let branch_oid = branch_ref.get().peel_to_commit()?.id();
        let base_oid = base_ref.get().peel_to_commit()?.id();
        let (ahead, _) = repo.graph_ahead_behind(branch_oid, base_oid)?;
        Ok(ahead > 0)
    }

    pub fn get_current_branch(&self, repo_path: &Path) -> Result<String, git2::Error> {
        let repo = Repository::open(repo_path)?;
        match repo.head() {
            Ok(head) => Ok(head.shorthand().unwrap_or("HEAD").to_string()),
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => {
                Self::symbolic_head_branch(&repo).ok_or(error)
            }
            Err(error) => Err(error),
        }
    }

    /// Birth an empty default branch if needed, then pick a branch that exists.
    /// A stale requested name (for example `main` after `git init` created
    /// unborn `master`) falls back to the repository's actual default branch.
    pub fn resolve_workspace_branch(
        &self,
        repo_path: &Path,
        requested: Option<&str>,
    ) -> Result<String, GitServiceError> {
        self.ensure_main_branch_exists(repo_path)?;
        let current = self
            .get_current_branch(repo_path)
            .map_err(GitServiceError::from)?;
        let requested = requested.map(str::trim).filter(|name| !name.is_empty());
        match requested {
            None => Ok(current),
            Some(name) if name == current => Ok(current),
            Some(name) if self.local_branch_exists(repo_path, name)? => Ok(name.to_string()),
            Some(name) => {
                let repo = self.open_repo(repo_path)?;
                if repo.find_branch(name, BranchType::Remote).is_ok() {
                    return Ok(name.to_string());
                }
                Err(GitServiceError::BranchNotFound(name.to_string()))
            }
        }
    }

    pub fn checkout_project_root_branch(
        &self,
        repo_path: &Path,
        requested: Option<&str>,
    ) -> Result<String, GitServiceError> {
        let branch = match self.resolve_workspace_branch(repo_path, requested) {
            Ok(branch) => branch,
            Err(GitServiceError::BranchNotFound(_)) => self.get_current_branch(repo_path)?,
            Err(error) => return Err(error),
        };
        let current = self
            .get_current_branch(repo_path)
            .map_err(GitServiceError::from)?;
        if branch != current {
            self.checkout_branch(repo_path, &branch)?;
        }
        Ok(branch)
    }

    /// Get the commit OID for a given branch without modifying HEAD.
    pub fn get_branch_oid(
        &self,
        repo_path: &Path,
        branch_name: &str,
    ) -> Result<String, GitServiceError> {
        let repo = self.open_repo(repo_path)?;
        let branch = Self::find_branch(&repo, branch_name)?;
        let oid = branch.get().peel_to_commit()?.id().to_string();
        Ok(oid)
    }

    pub fn find_branch<'a>(
        repo: &'a Repository,
        branch_name: &str,
    ) -> Result<git2::Branch<'a>, GitServiceError> {
        match repo.find_branch(branch_name, BranchType::Local) {
            Ok(branch) => Ok(branch),
            Err(_) => match repo.find_branch(branch_name, BranchType::Remote) {
                Ok(branch) => Ok(branch),
                Err(_) => Err(GitServiceError::BranchNotFound(branch_name.to_string())),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use git2::Repository;
    use tempfile::TempDir;

    use crate::{GitCli, GitService, GitServiceError};

    fn configure_identity(repo_path: &std::path::Path) {
        let repo = Repository::open(repo_path).unwrap();
        let mut cfg = repo.config().unwrap();
        cfg.set_str("user.name", "Test User").unwrap();
        cfg.set_str("user.email", "test@example.com").unwrap();
    }

    #[test]
    fn is_git_repo_and_branch_exists_distinguish_valid_missing_and_subdirectories() {
        let td = TempDir::new().unwrap();
        let service = GitService::new();

        let non_git = td.path().join("plain-dir");
        std::fs::create_dir_all(&non_git).unwrap();
        assert!(!service.is_git_repo(&non_git));
        assert!(!service.is_git_repo(&td.path().join("does-not-exist")));

        let repo_path = td.path().join("repo");
        service
            .initialize_repo_with_main_branch(&repo_path)
            .unwrap();
        assert!(service.is_git_repo(&repo_path));

        // Subdirectory inside a git repo is not itself a repository root.
        let nested = repo_path.join("subdir");
        std::fs::create_dir_all(&nested).unwrap();
        assert!(!service.is_git_repo(&nested));

        assert!(service.branch_exists(&repo_path, "main").unwrap());
        assert!(service.local_branch_exists(&repo_path, "main").unwrap());
        assert!(!service.branch_exists(&repo_path, "missing-branch").unwrap());
        assert!(
            !service
                .local_branch_exists(&repo_path, "missing-branch")
                .unwrap()
        );
        assert!(service.branch_exists(&non_git, "main").is_err());
    }

    #[test]
    fn has_unmerged_commits_tracks_ahead_state_against_base() {
        let td = TempDir::new().unwrap();
        let repo_path = td.path().join("repo");
        let service = GitService::new();
        service
            .initialize_repo_with_main_branch(&repo_path)
            .unwrap();
        configure_identity(&repo_path);

        let cli = GitCli::new();
        cli.git(&repo_path, ["checkout", "-b", "feature/test"])
            .unwrap();

        // Newly cut branch at same commit as main has no unmerged commits.
        assert!(
            !service
                .has_unmerged_commits(&repo_path, "feature/test", "main")
                .unwrap()
        );

        // Add a commit on feature/test -> now unmerged relative to main.
        std::fs::write(repo_path.join("work.txt"), "hello\n").unwrap();
        service.commit(&repo_path, "feature work").unwrap();
        assert!(
            service
                .has_unmerged_commits(&repo_path, "feature/test", "main")
                .unwrap()
        );

        // Fast-forward merge feature/test into main -> no longer unmerged.
        cli.git(&repo_path, ["checkout", "main"]).unwrap();
        cli.git(&repo_path, ["merge", "--ff-only", "feature/test"])
            .unwrap();
        assert!(
            !service
                .has_unmerged_commits(&repo_path, "feature/test", "main")
                .unwrap()
        );

        // Missing branch returns BranchNotFound.
        assert!(matches!(
            service.has_unmerged_commits(&repo_path, "no-such-branch", "main"),
            Err(GitServiceError::BranchNotFound(_))
        ));
    }
}
