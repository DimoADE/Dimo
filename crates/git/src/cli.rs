//! Why we prefer the Git CLI here
//!
//! - Safer working-tree semantics: the `git` CLI refuses to clobber uncommitted
//!   tracked changes and untracked files during checkout/merge/rebase unless you
//!   explicitly force it. libgit2 does not enforce those protections by default,
//!   which means callers must re‑implement a lot of safety checks to avoid data loss.
//! - Sparse‑checkout correctness: the CLI natively respects sparse‑checkout.
//!   libgit2 does not yet support sparse‑checkout semantics the same way, which
//!   led to incorrect diffs and staging in our workflows.
//! - Cross‑platform stability: we observed libgit2 corrupt repositories shared
//!   between WSL and Windows in scenarios where the `git` CLI did not. Delegating
//!   working‑tree mutations to the CLI has proven more reliable in practice.
//!
//! Given these reasons, this module centralizes destructive or working‑tree‑
//! touching operations (rebase, merge, checkout, add/commit, etc.) through the
//! `git` CLI, while keeping libgit2 for read‑only graph queries and credentialed
//! network operations when useful.
use std::{
    ffi::{OsStr, OsString},
    io::Write as _,
    path::{Path, PathBuf},
    process::Stdio,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use thiserror::Error;
use utils::{
    path::{ALWAYS_SKIP_DIRS, get_dimo_temp_dir},
    process::{
        ProcessTreeJob, isolate_std_process_group, new_hidden_std_command,
        terminate_std_child_group,
    },
    shell::resolve_executable_path_blocking,
};
use wait_timeout::ChildExt;

use crate::repo_lock::{
    LOCK_RETRY_DELAYS_MS, is_mutating_git_command, is_transient_git_lock_error,
    retry_backoff_duration, with_repo_mutation_lock,
};

static GIT_EXECUTABLE: OnceLock<PathBuf> = OnceLock::new();
static EMPTY_HOOKS_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Maximum stdout bytes buffered from a single `git` CLI invocation (64 MiB).
const MAX_GIT_STDOUT_BYTES: usize = 64 * 1024 * 1024;
/// Maximum stderr bytes buffered from a single `git` CLI invocation (4 MiB).
const MAX_GIT_STDERR_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum GitCliError {
    #[error("git executable not found or not runnable")]
    NotAvailable,
    #[error("git command failed: {0}")]
    CommandFailed(String),
    #[error("git command timed out after {0}s")]
    TimedOut(u64),
    #[error("authentication failed: {0}")]
    AuthFailed(String),
    #[error("push rejected: {0}")]
    PushRejected(String),
    #[error("rebase in progress in this worktree")]
    RebaseInProgress,
}

fn worktree_add_error_is_fatal_without_retry(error: &GitCliError) -> bool {
    match error {
        GitCliError::TimedOut(_) => true,
        GitCliError::RebaseInProgress => false,
        GitCliError::CommandFailed(message) => {
            let lowered = message.to_ascii_lowercase();
            lowered.contains("already checked out")
                || lowered.contains("already exists")
                || lowered.contains("invalid reference")
                || lowered.contains("needed a single revision")
                || lowered.contains("unknown revision")
                || lowered.contains("not a valid object name")
                || lowered.contains("a branch named")
        }
        _ => true,
    }
}

fn empty_hooks_dir() -> &'static Path {
    EMPTY_HOOKS_DIR.get_or_init(|| {
        let dir = get_dimo_temp_dir().join("empty-git-hooks");
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
}

fn strip_inherited_git_environment(cmd: &mut std::process::Command) {
    let keys: Vec<OsString> = std::env::vars_os()
        .filter_map(|(key, _)| {
            let name = key.to_str()?;
            if name.starts_with("GIT_") || name.eq_ignore_ascii_case("GCM_INTERACTIVE") {
                Some(key)
            } else {
                None
            }
        })
        .collect();
    for key in keys {
        cmd.env_remove(key);
    }
}

fn timeout_for_git_args(args: &[OsString]) -> Duration {
    let mut verbs = Vec::new();
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        let Some(text) = arg.to_str() else {
            continue;
        };
        if text == "-c" || text == "-C" {
            skip_next = true;
            continue;
        }
        if text.starts_with('-') {
            continue;
        }
        verbs.push(text);
        if verbs.len() == 2 {
            break;
        }
    }

    match verbs.as_slice() {
        ["clone" | "fetch" | "pull" | "push" | "ls-remote", ..] => GitCli::CLONE_TIMEOUT,
        ["worktree", "add" | "remove" | "move"] => GitCli::CHECKOUT_TIMEOUT,
        [
            "checkout" | "reset" | "merge" | "rebase" | "cherry-pick" | "revert",
            ..,
        ]
        | ["sparse-checkout", ..] => GitCli::CHECKOUT_TIMEOUT,
        _ => GitCli::DEFAULT_COMMAND_TIMEOUT,
    }
}

/// Drain a child pipe up to `max_bytes`, continuing to discard excess bytes so the
/// child process never deadlocks on a full OS pipe buffer.
fn read_pipe_bounded(
    mut pipe: impl std::io::Read,
    max_bytes: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let mut truncated = false;

    loop {
        let n = pipe.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        if !truncated {
            let remaining = max_bytes.saturating_sub(out.len());
            if n <= remaining {
                out.extend_from_slice(&chunk[..n]);
            } else {
                out.extend_from_slice(&chunk[..remaining]);
                truncated = true;
            }
        }
    }

    Ok((out, truncated))
}

#[derive(Clone, Default)]
pub struct GitCli;

/// Parsed change type from `git diff --name-status` output
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeType {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Unmerged,
    Unknown(String),
}

/// One entry from a status diff (name-status + paths)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusDiffEntry {
    pub change: ChangeType,
    pub path: String,
    pub old_path: Option<String>,
}

/// Parsed worktree entry from `git worktree list --porcelain`
#[derive(Debug, Clone)]
pub struct WorktreeEntry {
    pub path: String,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub is_detached: bool,
    pub is_bare: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UntrackedFiles {
    No,
    Normal,
    All,
}

impl UntrackedFiles {
    fn as_git_arg(self) -> &'static str {
        match self {
            Self::No => "--untracked-files=no",
            Self::Normal => "--untracked-files=normal",
            Self::All => "--untracked-files=all",
        }
    }
}

#[derive(Debug, Clone)]
pub struct StatusDiffOptions {
    pub path_filter: Option<Vec<String>>, // pathspecs to limit diff
    /// When false, skip untracked files. Freshly initialized Windows folders
    /// can contain thousands of untracked paths; enumerating them with
    /// `--untracked-files=all` takes minutes and blocks conversation send.
    pub include_untracked: bool,
}

impl Default for StatusDiffOptions {
    fn default() -> Self {
        Self {
            path_filter: None,
            include_untracked: true,
        }
    }
}

impl GitCli {
    const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
    const CLONE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
    const CHECKOUT_TIMEOUT: Duration = Duration::from_secs(15 * 60);

    pub fn new() -> Self {
        Self {}
    }
    /// Peel a revision spec to a commit OID without touching the working tree.
    pub fn resolve_commit(&self, repo_path: &Path, spec: &str) -> Result<String, GitCliError> {
        self.ensure_available()?;
        let peeled = format!("{spec}^{{commit}}");
        let out = self.git(
            repo_path,
            ["rev-parse", "--verify", "--end-of-options", &peeled],
        )?;
        let oid = out.trim();
        if oid.is_empty() {
            return Err(GitCliError::CommandFailed(format!(
                "fatal: invalid reference: {spec}"
            )));
        }
        Ok(oid.to_string())
    }

    fn local_branch_exists(&self, repo_path: &Path, branch: &str) -> Result<bool, GitCliError> {
        let ref_name = format!("refs/heads/{branch}");
        match self.git(
            repo_path,
            [
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &ref_name,
            ],
        ) {
            Ok(_) => Ok(true),
            Err(GitCliError::CommandFailed(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Run `git -C <repo> worktree add <path> <branch>` (optionally creating the branch with -b)
    pub fn worktree_add(
        &self,
        repo_path: &Path,
        worktree_path: &Path,
        branch: &str,
        create_branch: bool,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let branch = crate::validation::validate_branch_name(branch)?;
        let branch_existed_before = if create_branch {
            self.local_branch_exists(repo_path, branch)?
        } else {
            false
        };

        let mut args: Vec<OsString> = vec!["worktree".into(), "add".into()];
        if create_branch {
            args.push("-b".into());
            args.push(OsString::from(branch));
            args.push("--".into());
            args.push(worktree_path.as_os_str().into());
            args.push("HEAD".into());
        } else {
            args.push("--".into());
            args.push(worktree_path.as_os_str().into());
            args.push(OsString::from(branch));
        }
        if let Err(error) = self.git(repo_path, args) {
            self.cleanup_failed_worktree(repo_path, worktree_path);
            if create_branch
                && !branch_existed_before
                && !worktree_add_error_is_fatal_without_retry(&error)
            {
                let _ = self.delete_branch(repo_path, branch);
            }
            return Err(error);
        }

        // Good practice: reapply sparse-checkout in the new worktree to ensure materialization matches
        // Non-fatal if it fails or not configured.
        let _ = self.git(worktree_path, ["sparse-checkout", "reapply"]);

        Ok(())
    }

    /// Create a worktree for a new branch from a start point's commit OID.
    ///
    /// The source working tree is never checked out or stashed. Files are
    /// materialized from the peeled commit, so uncommitted changes in the
    /// originating checkout stay where they are.
    pub fn worktree_add_from_ref(
        &self,
        repo_path: &Path,
        worktree_path: &Path,
        branch: &str,
        start_point: &str,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let branch = crate::validation::validate_branch_name(branch)?;
        let start_point = crate::validation::validate_ref_or_sha(start_point, "start point")?;
        let oid = self.resolve_commit(repo_path, start_point)?;
        let branch_existed_before = self.local_branch_exists(repo_path, branch)?;

        let add_with_branch = self.git(
            repo_path,
            [
                OsString::from("worktree"),
                OsString::from("add"),
                OsString::from("-b"),
                OsString::from(branch),
                OsString::from("--"),
                worktree_path.as_os_str().into(),
                OsString::from(&oid),
            ],
        );

        if let Err(error) = add_with_branch {
            self.cleanup_failed_worktree(repo_path, worktree_path);
            if branch_existed_before || worktree_add_error_is_fatal_without_retry(&error) {
                return Err(error);
            }
            let _ = self.delete_branch(repo_path, branch);
            self.add_detached_worktree_then_branch(repo_path, worktree_path, branch, &oid)?;
        }

        let _ = self.git(worktree_path, ["sparse-checkout", "reapply"]);
        Ok(())
    }

    fn add_detached_worktree_then_branch(
        &self,
        repo_path: &Path,
        worktree_path: &Path,
        branch: &str,
        oid: &str,
    ) -> Result<(), GitCliError> {
        if let Err(error) = self.git(
            repo_path,
            [
                OsString::from("worktree"),
                OsString::from("add"),
                OsString::from("--detach"),
                worktree_path.as_os_str().into(),
                OsString::from(oid),
            ],
        ) {
            self.cleanup_failed_worktree(repo_path, worktree_path);
            return Err(error);
        }

        if let Err(error) = self.git(worktree_path, ["checkout", "-b", branch]) {
            self.cleanup_failed_worktree(repo_path, worktree_path);
            return Err(error);
        }

        Ok(())
    }

    fn cleanup_failed_worktree(&self, repo_path: &Path, worktree_path: &Path) {
        let _ = self.worktree_remove(repo_path, worktree_path, true);
        if worktree_path.exists() {
            let _ = std::fs::remove_dir_all(worktree_path);
        }
        let _ = self.worktree_prune(repo_path);
    }

    /// Working-tree diff vs HEAD as raw bytes so binary patches stay intact.
    pub fn diff_binary_vs_head(&self, worktree_path: &Path) -> Result<Vec<u8>, GitCliError> {
        self.ensure_available()?;
        self.git_impl(worktree_path, ["diff", "--binary", "HEAD"], None, None)
    }

    /// Apply a binary diff produced by [`Self::diff_binary_vs_head`].
    pub fn apply_binary_diff(&self, worktree_path: &Path, diff: &[u8]) -> Result<(), GitCliError> {
        self.ensure_available()?;
        if diff.is_empty() {
            return Ok(());
        }
        self.git_with_stdin(
            worktree_path,
            ["apply", "--binary", "--whitespace=nowarn"],
            None,
            diff,
        )?;
        Ok(())
    }

    /// NUL-separated untracked paths (`git ls-files --others --exclude-standard -z`).
    pub fn list_untracked_z(&self, worktree_path: &Path) -> Result<Vec<u8>, GitCliError> {
        self.ensure_available()?;
        self.git_impl(
            worktree_path,
            [
                "-c",
                "core.quotePath=false",
                "ls-files",
                "--others",
                "--exclude-standard",
                "-z",
            ],
            None,
            None,
        )
    }

    /// Run `git -C <repo> worktree remove <path>`
    pub fn worktree_remove(
        &self,
        repo_path: &Path,
        worktree_path: &Path,
        force: bool,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let mut args: Vec<OsString> = vec!["worktree".into(), "remove".into()];
        if force {
            args.push("--force".into());
        }
        args.push(worktree_path.as_os_str().into());
        self.git(repo_path, args)?;
        Ok(())
    }

    /// Run `git -C <repo> worktree move <old_path> <new_path>`
    pub fn worktree_move(
        &self,
        repo_path: &Path,
        old_path: &Path,
        new_path: &Path,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        self.git(
            repo_path,
            [
                "worktree",
                "move",
                old_path.to_str().ok_or_else(|| {
                    GitCliError::CommandFailed("Invalid old worktree path".to_string())
                })?,
                new_path.to_str().ok_or_else(|| {
                    GitCliError::CommandFailed("Invalid new worktree path".to_string())
                })?,
            ],
        )?;
        Ok(())
    }

    /// Prune stale worktree metadata
    pub fn worktree_prune(&self, repo_path: &Path) -> Result<(), GitCliError> {
        self.git(repo_path, ["worktree", "prune"])?;
        Ok(())
    }

    /// Return true if there are any changes in the working tree (staged or unstaged).
    pub fn has_changes(&self, worktree_path: &Path) -> Result<bool, GitCliError> {
        let out = self.git(
            worktree_path,
            ["--no-optional-locks", "status", "--porcelain"],
        )?;
        Ok(!out.is_empty())
    }

    /// Return `git status --porcelain` parsed into a structured summary
    pub fn get_worktree_status(&self, worktree_path: &Path) -> Result<WorktreeStatus, GitCliError> {
        self.get_worktree_status_with(worktree_path, UntrackedFiles::Normal)
    }

    pub fn get_worktree_status_with(
        &self,
        worktree_path: &Path,
        untracked: UntrackedFiles,
    ) -> Result<WorktreeStatus, GitCliError> {
        // Using -z for NUL-separated output which correctly handles paths with special chars.
        // Format: XY<space>PATH<NUL>[ORIGPATH<NUL>] where ORIGPATH only present for R/C.
        // `normal` lists untracked dirs as a single entry instead of walking every
        // file (`all`), which is the Windows-visible multi-minute hang after git init.
        let args = Self::apply_default_excludes(vec![
            "--no-optional-locks",
            "status",
            "--porcelain",
            "-z",
            untracked.as_git_arg(),
        ]);
        let out = self.git_impl(worktree_path, args, None, None)?;
        let mut entries = Vec::new();
        let mut uncommitted_tracked = 0usize;
        let mut untracked = 0usize;
        let mut parts = out.split(|b| *b == 0);
        while let Some(part) = parts.next() {
            if part.is_empty() || part.len() < 4 {
                continue;
            }
            let staged = part[0] as char;
            let unstaged = part[1] as char;
            let path = part[3..].to_vec();

            let mut orig_path = None;
            if (staged == 'R' || unstaged == 'R' || staged == 'C' || unstaged == 'C')
                && let Some(old_path) = parts.next()
                && !old_path.is_empty()
            {
                orig_path = Some(old_path.to_vec());
            }
            if staged == '?' && unstaged == '?' {
                untracked += 1;
                entries.push(StatusEntry {
                    staged,
                    unstaged,
                    path,
                    orig_path,
                    is_untracked: true,
                });
            } else {
                if staged != ' ' || unstaged != ' ' {
                    uncommitted_tracked += 1;
                }
                entries.push(StatusEntry {
                    staged,
                    unstaged,
                    path,
                    orig_path,
                    is_untracked: false,
                });
            }
        }
        Ok(WorktreeStatus {
            uncommitted_tracked,
            untracked,
            entries,
        })
    }

    /// Stage all changes in the working tree (respects sparse-checkout semantics).
    pub fn add_all(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        self.git(
            worktree_path,
            Self::apply_default_excludes(vec!["add", "-A"]),
        )?;
        Ok(())
    }

    pub fn list_worktrees(&self, repo_path: &Path) -> Result<Vec<WorktreeEntry>, GitCliError> {
        let out = self.git(
            repo_path,
            ["--no-optional-locks", "worktree", "list", "--porcelain"],
        )?;
        let mut entries = Vec::new();
        let mut current_path: Option<String> = None;
        let mut current_head: Option<String> = None;
        let mut current_branch: Option<String> = None;
        let mut current_detached = false;
        let mut current_bare = false;

        for line in out.lines() {
            let line = line.trim();

            if line.is_empty() {
                if let Some(path) = current_path.take() {
                    let head = current_head.take();
                    if head.is_some() || current_bare {
                        entries.push(WorktreeEntry {
                            path,
                            branch: current_branch.take(),
                            head_sha: head,
                            is_detached: current_detached,
                            is_bare: current_bare,
                        });
                    }
                }
                current_branch = None;
                current_detached = false;
                current_bare = false;
            } else if let Some(path) = line.strip_prefix("worktree ") {
                current_path = Some(path.to_string());
            } else if let Some(head) = line.strip_prefix("HEAD ") {
                current_head = Some(head.to_string());
            } else if let Some(branch_ref) = line.strip_prefix("branch ") {
                // Extract branch name from refs/heads/branch-name
                current_branch = branch_ref
                    .strip_prefix("refs/heads/")
                    .map(|name| name.to_string());
            } else if line == "detached" {
                current_detached = true;
            } else if line == "bare" {
                current_bare = true;
            }
        }

        // Handle the last entry if no trailing empty line
        if let Some(path) = current_path
            && (current_head.is_some() || current_bare)
        {
            entries.push(WorktreeEntry {
                path,
                branch: current_branch,
                head_sha: current_head,
                is_detached: current_detached,
                is_bare: current_bare,
            });
        }

        Ok(entries)
    }

    /// Commit staged changes with the given message.
    pub fn commit(&self, worktree_path: &Path, message: &str) -> Result<(), GitCliError> {
        self.git(worktree_path, ["commit", "-m", message])?;
        Ok(())
    }
    /// Fetch a branch to the given remote using native git authentication.
    pub fn fetch_with_refspec(
        &self,
        repo_path: &Path,
        remote_url: &str,
        refspec: &str,
    ) -> Result<(), GitCliError> {
        let remote_url = crate::validation::validate_remote_url(remote_url)?;
        let refspec = crate::validation::validate_ref_or_sha(refspec, "refspec")?;
        let envs = vec![(OsString::from("GIT_TERMINAL_PROMPT"), OsString::from("0"))];

        let args = [
            OsString::from("fetch"),
            OsString::from("--"),
            OsString::from(remote_url),
            OsString::from(refspec),
        ];

        match self.git_with_env(repo_path, args, &envs) {
            Ok(_) => Ok(()),
            Err(GitCliError::CommandFailed(msg)) => Err(self.classify_cli_error(msg)),
            Err(err) => Err(err),
        }
    }

    /// Push a branch to the given remote using native git authentication.
    pub fn push(
        &self,
        repo_path: &Path,
        remote_url: &str,
        branch: &str,
        force: bool,
    ) -> Result<(), GitCliError> {
        let remote_url = crate::validation::validate_remote_url(remote_url)?;
        let branch = crate::validation::validate_branch_name(branch)?;
        let refspec = if force {
            format!("+refs/heads/{branch}:refs/heads/{branch}")
        } else {
            format!("refs/heads/{branch}:refs/heads/{branch}")
        };
        let envs = vec![(OsString::from("GIT_TERMINAL_PROMPT"), OsString::from("0"))];

        let args = [
            OsString::from("push"),
            OsString::from("--"),
            OsString::from(remote_url),
            OsString::from(refspec),
        ];

        match self.git_with_env(repo_path, args, &envs) {
            Ok(_) => Ok(()),
            Err(GitCliError::CommandFailed(msg)) => Err(self.classify_cli_error(msg)),
            Err(err) => Err(err),
        }
    }

    /// This directly queries the remote without fetching.
    pub fn check_remote_branch_exists(
        &self,
        repo_path: &Path,
        remote_url: &str,
        branch_name: &str,
    ) -> Result<bool, GitCliError> {
        let remote_url = crate::validation::validate_remote_url(remote_url)?;
        let branch_name = crate::validation::validate_branch_name(branch_name)?;
        let envs = vec![(OsString::from("GIT_TERMINAL_PROMPT"), OsString::from("0"))];

        let args = [
            OsString::from("ls-remote"),
            OsString::from("--heads"),
            OsString::from("--"),
            OsString::from(remote_url),
            OsString::from(format!("refs/heads/{branch_name}")),
        ];

        match self.git_with_env(repo_path, args, &envs) {
            Ok(output) => Ok(!output.trim().is_empty()),
            Err(GitCliError::CommandFailed(msg)) => Err(self.classify_cli_error(msg)),
            Err(err) => Err(err),
        }
    }

    /// Delete a local branch from the repository (force delete).
    pub fn delete_branch(&self, repo_path: &Path, branch_name: &str) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let branch_name = crate::validation::validate_branch_name(branch_name)?;
        self.git(repo_path, ["branch", "-D", "--", branch_name])?;
        Ok(())
    }

    pub fn get_remote_url(
        &self,
        repo_path: &Path,
        remote_name: &str,
    ) -> Result<String, GitCliError> {
        let remote_name = crate::validation::validate_remote_name(remote_name)?;
        let output = self.git(repo_path, ["remote", "get-url", "--", remote_name])?;
        Ok(output.trim().to_string())
    }

    pub fn add_remote(
        &self,
        repo_path: &Path,
        remote_name: &str,
        remote_url: &str,
    ) -> Result<(), GitCliError> {
        let remote_name = crate::validation::validate_remote_name(remote_name)?;
        let remote_url = crate::validation::validate_remote_url(remote_url)?;
        self.git(repo_path, ["remote", "add", "--", remote_name, remote_url])?;
        Ok(())
    }

    pub fn remove_remote(&self, repo_path: &Path, remote_name: &str) -> Result<(), GitCliError> {
        let remote_name = crate::validation::validate_remote_name(remote_name)?;
        self.git(repo_path, ["remote", "remove", "--", remote_name])?;
        Ok(())
    }

    pub fn set_remote_url(
        &self,
        repo_path: &Path,
        remote_name: &str,
        remote_url: &str,
    ) -> Result<(), GitCliError> {
        let remote_name = crate::validation::validate_remote_name(remote_name)?;
        let remote_url = crate::validation::validate_remote_url(remote_url)?;
        self.git(
            repo_path,
            ["remote", "set-url", "--", remote_name, remote_url],
        )?;
        Ok(())
    }

    /// List all remotes with their URLs using `git remote -v`.
    /// Returns a Vec of (name, url) tuples, deduplicated (fetch/push show the same URL).
    pub fn list_remotes(&self, repo_path: &Path) -> Result<Vec<(String, String)>, GitCliError> {
        let output = self.git(repo_path, ["remote", "-v"])?;
        let mut seen = std::collections::HashSet::new();
        let mut remotes = Vec::new();

        for line in output.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            // Format: "name\turl (fetch)" or "name\turl (push)"
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 2 {
                let name = parts[0].to_string();
                // Remove the " (fetch)" or " (push)" suffix from URL
                let url = parts[1]
                    .strip_suffix(" (fetch)")
                    .or_else(|| parts[1].strip_suffix(" (push)"))
                    .unwrap_or(parts[1])
                    .to_string();

                if seen.insert(name.clone()) {
                    remotes.push((name, url));
                }
            }
        }

        Ok(remotes)
    }

    /// Return the merge base commit sha of two refs in the given worktree.
    /// If `git merge-base --fork-point` fails, falls back to regular `merge-base`.
    pub fn merge_base(
        &self,
        worktree_path: &Path,
        a: &str,
        b: &str,
    ) -> Result<String, GitCliError> {
        // `--fork-point` is not always available; fall back to a plain merge-base.
        // Use a match (not `unwrap_or`, which eagerly runs the fallback even on
        // success and would mask the fork-point error).
        let out = match self.git(worktree_path, ["merge-base", "--fork-point", a, b]) {
            Ok(out) => out,
            Err(_) => self.git(worktree_path, ["merge-base", a, b])?,
        };
        Ok(out.trim().to_string())
    }

    /// Perform `git rebase --onto <new_base> <old_base>` on <task_branch> in `worktree_path`.
    pub fn rebase_onto(
        &self,
        worktree_path: &Path,
        new_base: &str,
        old_base: &str,
        task_branch: &str,
    ) -> Result<(), GitCliError> {
        // If a rebase is in progress, refuse to proceed. The caller can
        // choose to abort or continue; we avoid destructive actions here.
        if self.is_rebase_in_progress(worktree_path).unwrap_or(false) {
            return Err(GitCliError::RebaseInProgress);
        }
        // Compute the merge base of task_branch from old_base. If this fails we
        // must abort: silently using `old_base` as the cut point can replay the
        // wrong commit range (lost/duplicated commits) in `rebase --onto`.
        let merge_base = self.merge_base(worktree_path, old_base, task_branch)?;

        self.git(
            worktree_path,
            ["rebase", "--onto", new_base, &merge_base, task_branch],
        )?;
        Ok(())
    }

    /// Return true if there is a rebase in progress in this worktree.
    /// We treat this as true when either of Git's rebase state directories exists:
    /// - rebase-merge (interactive rebase)
    /// - rebase-apply (am-based rebase)
    pub fn is_rebase_in_progress(&self, worktree_path: &Path) -> Result<bool, GitCliError> {
        let rebase_merge = self.git(worktree_path, ["rev-parse", "--git-path", "rebase-merge"])?;
        let rebase_apply = self.git(worktree_path, ["rev-parse", "--git-path", "rebase-apply"])?;
        let rm_exists = !rebase_merge.trim().is_empty()
            && resolve_git_path(worktree_path, &rebase_merge).exists();
        let ra_exists = !rebase_apply.trim().is_empty()
            && resolve_git_path(worktree_path, &rebase_apply).exists();
        Ok(rm_exists || ra_exists)
    }

    /// Return true if a merge is in progress (MERGE_HEAD exists).
    pub fn is_merge_in_progress(&self, worktree_path: &Path) -> Result<bool, GitCliError> {
        match self.git(worktree_path, ["rev-parse", "--verify", "MERGE_HEAD"]) {
            Ok(_) => Ok(true),
            Err(GitCliError::CommandFailed(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Return true if a cherry-pick is in progress (CHERRY_PICK_HEAD exists).
    pub fn is_cherry_pick_in_progress(&self, worktree_path: &Path) -> Result<bool, GitCliError> {
        match self.git(worktree_path, ["rev-parse", "--verify", "CHERRY_PICK_HEAD"]) {
            Ok(_) => Ok(true),
            Err(GitCliError::CommandFailed(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Return true if a revert is in progress (REVERT_HEAD exists).
    pub fn is_revert_in_progress(&self, worktree_path: &Path) -> Result<bool, GitCliError> {
        match self.git(worktree_path, ["rev-parse", "--verify", "REVERT_HEAD"]) {
            Ok(_) => Ok(true),
            Err(GitCliError::CommandFailed(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Abort an in-progress rebase in this worktree. If no rebase is in progress,
    /// this is a no-op and returns Ok(()).
    pub fn abort_rebase(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        // If nothing to abort, return success
        if !self.is_rebase_in_progress(worktree_path)? {
            return Ok(());
        }
        // Best-effort: if `git rebase --abort` fails, surface the error message
        self.git(worktree_path, ["rebase", "--abort"]).map(|_| ())
    }

    /// Quit an in-progress rebase (cleanup metadata without modifying commits).
    /// If no rebase is in progress, it's a no-op.
    pub fn quit_rebase(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        if !self.is_rebase_in_progress(worktree_path)? {
            return Ok(());
        }
        self.git(worktree_path, ["rebase", "--quit"]).map(|_| ())
    }

    /// Continue an in-progress rebase. Returns error if no rebase is in progress
    /// or if there are unresolved conflicts.
    pub fn continue_rebase(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        if !self.is_rebase_in_progress(worktree_path)? {
            return Err(GitCliError::CommandFailed(
                "No rebase in progress".to_string(),
            ));
        }
        self.continue_with_existing_message(worktree_path, ["rebase", "--continue"])
    }

    /// Return true if there are staged changes (index differs from HEAD)
    pub fn has_staged_changes(&self, repo_path: &Path) -> Result<bool, GitCliError> {
        let out = self.git(repo_path, ["diff", "--cached", "--name-only"])?;
        Ok(!out.trim().is_empty())
    }

    /// Checkout base branch, squash-merge from_branch, and commit with message. Returns new HEAD sha.
    pub fn merge_squash_commit(
        &self,
        repo_path: &Path,
        base_branch: &str,
        from_branch: &str,
        message: &str,
    ) -> Result<String, GitCliError> {
        self.git(repo_path, ["checkout", base_branch]).map(|_| ())?;
        self.git(repo_path, ["merge", "--squash", "--no-commit", from_branch])
            .map(|_| ())?;
        self.git(repo_path, ["commit", "-m", message]).map(|_| ())?;
        let sha = self
            .git(repo_path, ["rev-parse", "HEAD"])?
            .trim()
            .to_string();
        Ok(sha)
    }

    /// Fast-forward merge the source branch into the currently checked-out branch.
    /// Returns the new HEAD sha.
    pub fn merge_ff_only(
        &self,
        repo_path: &Path,
        source_branch: &str,
    ) -> Result<String, GitCliError> {
        self.git(repo_path, ["merge", "--ff-only", source_branch])?;
        let sha = self
            .git(repo_path, ["rev-parse", "HEAD"])?
            .trim()
            .to_string();
        Ok(sha)
    }

    /// Update a ref to a specific sha in the repo.
    pub fn update_ref(
        &self,
        repo_path: &Path,
        refname: &str,
        sha: &str,
    ) -> Result<(), GitCliError> {
        self.git(repo_path, ["update-ref", refname, sha])
            .map(|_| ())
    }

    pub fn abort_merge(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        if !self.is_merge_in_progress(worktree_path)? {
            return Ok(());
        }
        self.git(worktree_path, ["merge", "--abort"]).map(|_| ())
    }

    pub fn abort_cherry_pick(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        if !self.is_cherry_pick_in_progress(worktree_path)? {
            return Ok(());
        }
        self.git(worktree_path, ["cherry-pick", "--abort"])
            .map(|_| ())
    }

    pub fn abort_revert(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        if !self.is_revert_in_progress(worktree_path)? {
            return Ok(());
        }
        self.git(worktree_path, ["revert", "--abort"]).map(|_| ())
    }

    pub fn continue_merge(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        self.continue_with_existing_message(worktree_path, ["merge", "--continue"])
    }

    pub fn continue_cherry_pick(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        self.continue_with_existing_message(worktree_path, ["cherry-pick", "--continue"])
    }

    pub fn continue_revert(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        self.continue_with_existing_message(worktree_path, ["revert", "--continue"])
    }

    fn continue_with_existing_message(
        &self,
        worktree_path: &Path,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> Result<(), GitCliError> {
        self.git_with_env(
            worktree_path,
            args,
            &[(OsString::from("GIT_EDITOR"), OsString::from("true"))],
        )
        .map(|_| ())
    }

    /// Read an index stage (`:1:`, `:2:`, `:3:`). Missing stages return `None`
    /// instead of an empty string so add/delete conflicts stay honest.
    pub fn show_index_stage(
        &self,
        worktree_path: &Path,
        file_path: &str,
        stage: u8,
    ) -> Result<Option<String>, GitCliError> {
        let spec = format!(":{stage}:{file_path}");
        match self.git(worktree_path, ["show", &spec]) {
            Ok(out) => Ok(Some(out)),
            Err(GitCliError::CommandFailed(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Checkout either `--ours` or `--theirs` for a conflicted file directly from the index.
    pub fn checkout_conflict_side(
        &self,
        worktree_path: &Path,
        file_path: &str,
        side_flag: &str,
    ) -> Result<(), GitCliError> {
        self.git(worktree_path, ["checkout", side_flag, "--", file_path])?;
        Ok(())
    }

    /// List files currently in a conflicted (unmerged) state in the worktree.
    pub fn get_conflicted_files(&self, worktree_path: &Path) -> Result<Vec<String>, GitCliError> {
        // `--diff-filter=U` lists paths with unresolved conflicts
        let out = self.git(worktree_path, ["diff", "--name-only", "--diff-filter=U"])?;
        let mut files = Vec::new();
        for line in out.lines() {
            let p = line.trim();
            if !p.is_empty() {
                files.push(p.to_string());
            }
        }
        Ok(files)
    }

    /// Stage a single file by path.
    pub fn stage_file(&self, worktree_path: &Path, file_path: &str) -> Result<(), GitCliError> {
        self.git(worktree_path, ["add", "--", file_path])?;
        Ok(())
    }

    /// Unstage a single file (move from index back to working tree).
    pub fn unstage_file(&self, worktree_path: &Path, file_path: &str) -> Result<(), GitCliError> {
        self.git(worktree_path, ["restore", "--staged", "--", file_path])?;
        Ok(())
    }

    /// Restore (revert) a single unstaged file to its HEAD state.
    pub fn restore_file(&self, worktree_path: &Path, file_path: &str) -> Result<(), GitCliError> {
        // For untracked files, `git restore` won't work — use `git clean` instead.
        let status = self.get_worktree_status(worktree_path)?;
        let path_bytes = file_path.as_bytes();
        let is_untracked = status
            .entries
            .iter()
            .any(|e| e.path == path_bytes && e.is_untracked);

        if is_untracked {
            self.git(worktree_path, ["clean", "-fd", "--", file_path])?;
        } else {
            self.git(worktree_path, ["checkout", "HEAD", "--", file_path])?;
        }
        Ok(())
    }

    /// Restore all modified files to HEAD state and clean untracked files.
    pub fn restore_all(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        self.git(worktree_path, ["checkout", "HEAD", "--", "."])?;
        self.git(
            worktree_path,
            Self::apply_default_excludes(vec!["clean", "-fd"]),
        )?;
        Ok(())
    }

    /// Stash the working tree. Returns false when there was nothing to stash.
    pub fn stash_push(
        &self,
        worktree_path: &Path,
        message: Option<&str>,
        include_untracked: bool,
    ) -> Result<bool, GitCliError> {
        let mut args: Vec<String> = vec!["stash".into(), "push".into()];
        if include_untracked {
            args.push("--include-untracked".into());
        }
        if let Some(message) = message.map(str::trim).filter(|m| !m.is_empty()) {
            args.push("--message".into());
            args.push(message.to_string());
        }
        let out = self.git(worktree_path, args)?;
        Ok(!out.contains("No local changes to save"))
    }

    /// List the stash stack as raw `stash@{N}<0x1f>subject` lines.
    pub fn stash_list_raw(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.git(worktree_path, ["stash", "list", "--format=%gd%x1f%gs"])
    }

    /// Apply a stash (keeps it in the stack).
    pub fn stash_apply(&self, worktree_path: &Path, index: usize) -> Result<(), GitCliError> {
        self.git(
            worktree_path,
            ["stash", "apply", &format!("stash@{{{index}}}")],
        )
        .map(|_| ())
    }

    /// Apply a stash and drop it from the stack.
    pub fn stash_pop(&self, worktree_path: &Path, index: usize) -> Result<(), GitCliError> {
        self.git(
            worktree_path,
            ["stash", "pop", &format!("stash@{{{index}}}")],
        )
        .map(|_| ())
    }

    /// Discard a stash without applying it.
    pub fn stash_drop(&self, worktree_path: &Path, index: usize) -> Result<(), GitCliError> {
        self.git(
            worktree_path,
            ["stash", "drop", &format!("stash@{{{index}}}")],
        )
        .map(|_| ())
    }

    /// Return the patch for a stash entry (`git stash show -p`).
    pub fn stash_show(&self, worktree_path: &Path, index: usize) -> Result<String, GitCliError> {
        self.git(
            worktree_path,
            ["stash", "show", "-p", &format!("stash@{{{index}}}")],
        )
    }

    /// Get unified diff content for all changed files (both staged and unstaged vs HEAD).
    /// Returns raw diff output as a string.
    pub fn get_diff_all(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.git(worktree_path, ["diff", "HEAD"])
    }

    /// Get unified diff content for a single file (vs HEAD).
    pub fn get_diff_file(
        &self,
        worktree_path: &Path,
        file_path: &str,
    ) -> Result<String, GitCliError> {
        self.git(worktree_path, ["diff", "HEAD", "--", file_path])
    }

    /// Get git log entries with format: hash, parents, summary, author, timestamp, refs.
    pub fn get_log(&self, worktree_path: &Path, max_count: usize) -> Result<String, GitCliError> {
        self.get_log_for_refs(worktree_path, &[], max_count)
    }

    /// Get topological git log entries across one or more refs (or HEAD when `refs` is empty).
    /// Format per line: `<sha>\0<space-separated parents>\0<summary>\0<author>\0<timestamp>\0<refs>`.
    pub fn get_log_for_refs(
        &self,
        worktree_path: &Path,
        refs: &[String],
        max_count: usize,
    ) -> Result<String, GitCliError> {
        let max_arg = format!("--max-count={max_count}");
        let mut args: Vec<String> = vec![
            "log".to_string(),
            "--topo-order".to_string(),
            max_arg,
            "--format=%H%x00%P%x00%s%x00%aN%x00%ct%x00%D".to_string(),
        ];
        if !refs.is_empty() {
            for r in refs {
                let valid = crate::validation::validate_ref_or_sha(r, "log ref")?;
                args.push(valid.to_string());
            }
            args.push("--".to_string());
        }
        self.git(worktree_path, args)
    }

    /// Get the number of commits ahead and behind between two refs.
    /// Returns (ahead, behind).
    pub fn get_rev_list_count(
        &self,
        worktree_path: &Path,
        upstream: &str,
        head: &str,
    ) -> Result<(usize, usize), GitCliError> {
        let out = self.git(
            worktree_path,
            [
                "rev-list",
                "--left-right",
                "--count",
                &format!("{upstream}...{head}"),
            ],
        )?;
        let parts: Vec<&str> = out.trim().split('\t').collect();
        if parts.len() == 2 {
            let behind = parts[0].parse::<usize>().unwrap_or(0);
            let ahead = parts[1].parse::<usize>().unwrap_or(0);
            Ok((ahead, behind))
        } else {
            Ok((0, 0))
        }
    }

    /// Get the current branch name.
    pub fn get_current_branch(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        let out = self.git(worktree_path, ["rev-parse", "--abbrev-ref", "HEAD"])?;
        Ok(out.trim().to_string())
    }

    /// Get the upstream tracking branch for the current branch, if any.
    pub fn get_upstream_branch(&self, worktree_path: &Path) -> Result<Option<String>, GitCliError> {
        match self.git(
            worktree_path,
            [
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        ) {
            Ok(out) => {
                let trimmed = out.trim();
                if trimmed.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(trimmed.to_string()))
                }
            }
            Err(GitCliError::CommandFailed(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Get numstat (additions/deletions) for all files vs HEAD.
    pub fn get_numstat(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.git(worktree_path, ["diff", "HEAD", "--numstat"])
    }

    /// Get numstat for staged files only.
    pub fn get_numstat_staged(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.git(worktree_path, ["diff", "--cached", "--numstat"])
    }

    /// Pull (fetch + fast-forward merge) from remote for the current branch.
    pub fn pull(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.ensure_available()?;
        let envs = vec![(OsString::from("GIT_TERMINAL_PROMPT"), OsString::from("0"))];
        match self.git_with_env(worktree_path, ["pull", "--ff-only"], &envs) {
            Ok(output) => Ok(output),
            Err(GitCliError::CommandFailed(msg)) => Err(self.classify_cli_error(msg)),
            Err(err) => Err(err),
        }
    }

    /// Fetch all remotes.
    pub fn fetch_all(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.ensure_available()?;
        let envs = vec![(OsString::from("GIT_TERMINAL_PROMPT"), OsString::from("0"))];
        match self.git_with_env(worktree_path, ["fetch", "--all", "--prune"], &envs) {
            Ok(output) => Ok(output),
            Err(GitCliError::CommandFailed(msg)) => Err(self.classify_cli_error(msg)),
            Err(err) => Err(err),
        }
    }

    /// Checkout an existing branch.
    pub fn checkout_branch(
        &self,
        worktree_path: &Path,
        branch_name: &str,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let branch_name = crate::validation::validate_branch_name(branch_name)?;
        self.git(worktree_path, ["checkout", branch_name])?;
        Ok(())
    }

    /// Create a new branch from the current HEAD (or optional base ref) and switch to it.
    pub fn create_and_checkout_branch(
        &self,
        worktree_path: &Path,
        branch_name: &str,
        from_ref: Option<&str>,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let branch_name = crate::validation::validate_branch_name(branch_name)?;
        match from_ref {
            Some(base) => {
                let base = crate::validation::validate_ref_or_sha(base, "base ref")?;
                self.git(worktree_path, ["checkout", "-b", branch_name, base])?;
            }
            None => {
                self.git(worktree_path, ["checkout", "-b", branch_name])?;
            }
        }
        Ok(())
    }

    /// Get detailed information about a single commit (message body, author email, files changed).
    pub fn show_commit(
        &self,
        worktree_path: &Path,
        sha: &str,
    ) -> Result<(String, String, String, String, i64), GitCliError> {
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        // Format: summary\0body\0author\0email\0timestamp
        let out = self.git(
            worktree_path,
            [
                "show",
                "--no-patch",
                "--format=%s%x00%b%x00%aN%x00%aE%x00%ct",
                sha,
                "--",
            ],
        )?;
        let trimmed = out.trim();
        let parts: Vec<&str> = trimmed.splitn(5, '\0').collect();
        if parts.len() < 5 {
            return Err(GitCliError::CommandFailed(format!(
                "unexpected show output for {sha}"
            )));
        }
        let timestamp = parts[4].trim().parse::<i64>().unwrap_or(0);
        Ok((
            parts[0].to_string(),        // summary
            parts[1].trim().to_string(), // body
            parts[2].to_string(),        // author
            parts[3].to_string(),        // author_email
            timestamp,
        ))
    }

    /// Get the list of files changed in a commit with numstat.
    pub fn show_commit_files(
        &self,
        worktree_path: &Path,
        sha: &str,
    ) -> Result<Vec<(String, String, u32, u32)>, GitCliError> {
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        // --diff-filter to get status, --numstat for additions/deletions
        let name_status = self.git(
            worktree_path,
            [
                "diff-tree",
                "--no-commit-id",
                "-r",
                "--name-status",
                sha,
                "--",
            ],
        )?;
        let numstat = self.git(
            worktree_path,
            ["diff-tree", "--no-commit-id", "-r", "--numstat", sha, "--"],
        )?;

        let mut stat_map: std::collections::HashMap<String, (u32, u32)> =
            std::collections::HashMap::new();
        for line in numstat.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 {
                let adds = parts[0].parse::<u32>().unwrap_or(0);
                let dels = parts[1].parse::<u32>().unwrap_or(0);
                stat_map.insert(parts[2].to_string(), (adds, dels));
            }
        }

        let mut result = Vec::new();
        for line in name_status.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.splitn(2, '\t').collect();
            if parts.len() < 2 {
                continue;
            }
            let status = parts[0].to_string();
            let path = parts[1].to_string();
            let (adds, dels) = stat_map.get(&path).copied().unwrap_or((0, 0));
            result.push((path, status, adds, dels));
        }
        Ok(result)
    }

    /// Cherry-pick a commit.
    pub fn cherry_pick(&self, worktree_path: &Path, sha: &str) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        self.git(worktree_path, ["cherry-pick", sha])?;
        Ok(())
    }

    /// Revert a commit (creates a new commit undoing the changes).
    pub fn revert_commit(&self, worktree_path: &Path, sha: &str) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        self.git(worktree_path, ["revert", "--no-edit", sha])?;
        Ok(())
    }

    /// Reset current branch to a specific commit.
    pub fn reset_to(&self, worktree_path: &Path, sha: &str, mode: &str) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        let mode = crate::validation::validate_reset_mode(mode)?;
        let mode_flag = format!("--{mode}");
        self.git(worktree_path, ["reset", &mode_flag, sha])?;
        Ok(())
    }

    /// Create a new branch at a specific commit (without switching to it).
    pub fn create_branch_at(
        &self,
        worktree_path: &Path,
        branch_name: &str,
        sha: &str,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let branch_name = crate::validation::validate_branch_name(branch_name)?;
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        self.git(worktree_path, ["branch", "--", branch_name, sha])?;
        Ok(())
    }

    /// Clone into `target_path` with the system Git TLS stack.
    pub fn clone_repository(
        &self,
        clone_url: &str,
        target_path: &Path,
        token: Option<&str>,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let clone_url = crate::validation::validate_remote_url(clone_url)?;
        let url = authenticated_https_url(clone_url, token);
        let parent = target_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        self.git_impl_timed(
            parent,
            [
                OsString::from("clone"),
                OsString::from("--"),
                OsString::from(url),
                target_path.as_os_str().to_os_string(),
            ],
            None,
            None,
            Self::CLONE_TIMEOUT,
        )?;
        Ok(())
    }
}

// Private methods
impl GitCli {
    fn classify_cli_error(&self, msg: String) -> GitCliError {
        let lower = msg.to_ascii_lowercase();
        if lower.contains("authentication failed")
            || lower.contains("could not read username")
            || lower.contains("invalid username or password")
        {
            GitCliError::AuthFailed(msg)
        } else if lower.contains("non-fast-forward")
            || lower.contains("failed to push some refs")
            || lower.contains("fetch first")
            || lower.contains("updates were rejected because the tip")
        {
            GitCliError::PushRejected(msg)
        } else {
            GitCliError::CommandFailed(msg)
        }
    }

    /// Resolve `git` once per process. Subsequent calls reuse the cached path
    /// and do not spawn `git --version`.
    fn git_executable(&self) -> Result<&'static Path, GitCliError> {
        if let Some(path) = GIT_EXECUTABLE.get() {
            return Ok(path.as_path());
        }
        let git = resolve_executable_path_blocking("git").ok_or(GitCliError::NotAvailable)?;
        let out = new_hidden_std_command(&git, ["--version"])
            .output()
            .map_err(|_| GitCliError::NotAvailable)?;
        if !out.status.success() {
            return Err(GitCliError::NotAvailable);
        }
        Ok(GIT_EXECUTABLE.get_or_init(|| git).as_path())
    }

    fn ensure_available(&self) -> Result<(), GitCliError> {
        self.git_executable().map(|_| ())
    }

    /// Run `git -C <repo_path> <args...>` and return stdout bytes on success.
    /// Prefer adding specific helpers (e.g. `get_worktree_status`, `diff_status`)
    /// instead of calling this directly, so all parsing and command choices are
    /// centralized here. This makes it easier to change the underlying commands
    /// without adjusting callers. Use this low-level method directly only in
    /// tests or when no dedicated helper exists yet.
    ///
    /// About `OsStr`/`OsString` usage:
    /// - `Command` and `Path` operate on `OsStr` to support non‑UTF‑8 paths and
    ///   arguments across platforms. Using `String` would force lossy conversion
    ///   or partial failures. This API accepts anything that implements
    ///   `AsRef<OsStr>` so typical call sites can still pass `&str` literals or
    ///   owned `String`s without friction.
    pub(crate) fn git_impl<I, S>(
        &self,
        repo_path: &Path,
        args: I,
        envs: Option<&[(OsString, OsString)]>,
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<OsString> = args
            .into_iter()
            .map(|s| s.as_ref().to_os_string())
            .collect();
        let timeout = timeout_for_git_args(&args);
        self.git_impl_timed(repo_path, args, envs, stdin, timeout)
    }

    fn git_impl_timed<I, S>(
        &self,
        repo_path: &Path,
        args: I,
        envs: Option<&[(OsString, OsString)]>,
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<Vec<u8>, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args_vec: Vec<OsString> = args
            .into_iter()
            .map(|s| s.as_ref().to_os_string())
            .collect();
        let run = || {
            let deadline = Instant::now() + timeout;
            for attempt in 0..=LOCK_RETRY_DELAYS_MS.len() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(GitCliError::TimedOut(timeout.as_secs()));
                }
                match self.run_git_once(
                    repo_path,
                    &args_vec,
                    envs,
                    stdin,
                    remaining,
                    MAX_GIT_STDOUT_BYTES,
                ) {
                    Ok(out) => return Ok(out),
                    Err(GitCliError::CommandFailed(ref msg))
                        if attempt < LOCK_RETRY_DELAYS_MS.len()
                            && is_transient_git_lock_error(msg) =>
                    {
                        let delay = retry_backoff_duration(attempt);
                        if Instant::now() + delay >= deadline {
                            return Err(GitCliError::CommandFailed(msg.clone()));
                        }
                        tracing::debug!(
                            repo = %repo_path.display(),
                            attempt = attempt + 1,
                            delay_ms = delay.as_millis() as u64,
                            "Transient git lock contention detected; retrying with backoff"
                        );
                        thread::sleep(delay);
                    }
                    Err(err) => return Err(err),
                }
            }
            Err(GitCliError::CommandFailed(
                "git command exhausted transient lock retries".to_string(),
            ))
        };

        if is_mutating_git_command(&args_vec) {
            with_repo_mutation_lock(repo_path, run)
        } else {
            run()
        }
    }

    fn run_git_once(
        &self,
        repo_path: &Path,
        args: &[OsString],
        envs: Option<&[(OsString, OsString)]>,
        stdin: Option<&[u8]>,
        timeout: Duration,
        max_stdout_bytes: usize,
    ) -> Result<Vec<u8>, GitCliError> {
        let git = self.git_executable()?;
        let mut cmd = new_hidden_std_command(git, std::iter::empty::<&OsStr>());
        strip_inherited_git_environment(&mut cmd);
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        cmd.env("GCM_INTERACTIVE", "Never");
        cmd.env("GIT_PAGER", "cat");
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
        cmd.arg("-c")
            .arg(format!("safe.directory={}", repo_path.display()));
        cmd.arg("-c")
            .arg(format!("core.hooksPath={}", empty_hooks_dir().display()));
        cmd.arg("-c").arg("core.fsmonitor=");
        cmd.arg("-c").arg("core.useBuiltinFSMonitor=false");
        cmd.arg("-c").arg("core.longpaths=true");
        cmd.arg("-c").arg("core.quotePath=false");
        cmd.arg("-c").arg("submodule.recurse=false");
        cmd.arg("-c").arg("gc.auto=0");
        cmd.arg("-C").arg(repo_path);
        cmd.arg("--no-pager");
        isolate_std_process_group(&mut cmd);

        if let Some(envs) = envs {
            for (k, v) in envs {
                cmd.env(k, v);
            }
        }

        for a in args {
            cmd.arg(a);
        }

        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }

        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        tracing::trace!(
            stdin = ?stdin.as_ref().map(|s| String::from_utf8_lossy(s)),
            repo = ?repo_path,
            "Running git command: {:?}",
            cmd
        );

        let mut child = cmd
            .spawn()
            .map_err(|e| GitCliError::CommandFailed(e.to_string()))?;
        let process_tree_job = ProcessTreeJob::create_and_assign(child.id());

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| GitCliError::CommandFailed("git stdout pipe missing".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| GitCliError::CommandFailed("git stderr pipe missing".to_string()))?;
        let child_stdin = child.stdin.take();

        let (status_res, stdout_res, stderr_res, stdin_write_result) = thread::scope(|scope| {
            let stdout_reader = scope.spawn(move || read_pipe_bounded(stdout, max_stdout_bytes));
            let stderr_reader =
                scope.spawn(move || read_pipe_bounded(stderr, MAX_GIT_STDERR_BYTES));
            let stdin_writer = match (stdin, child_stdin) {
                (Some(input), Some(mut pipe)) => Some(scope.spawn(move || {
                    let write_res = pipe.write_all(input);
                    drop(pipe);
                    write_res
                })),
                _ => None,
            };

            let waited = child.wait_timeout(timeout);
            let timed_out = matches!(waited, Ok(None));
            if timed_out {
                #[cfg(windows)]
                let _ = process_tree_job.terminate();
                terminate_std_child_group(&mut child);
                #[cfg(not(windows))]
                let _ = process_tree_job.terminate();
            }

            let stdout_res = stdout_reader
                .join()
                .map_err(|_| GitCliError::CommandFailed("git stdout reader panicked".to_string()));
            let stderr_res = stderr_reader
                .join()
                .map_err(|_| GitCliError::CommandFailed("git stderr reader panicked".to_string()));
            let stdin_res = stdin_writer.map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err(std::io::Error::other("git stdin writer panicked")))
            });

            (waited, stdout_res, stderr_res, stdin_res)
        });

        process_tree_job.close();

        let status = match status_res.map_err(|e| GitCliError::CommandFailed(e.to_string()))? {
            Some(status) => status,
            None => return Err(GitCliError::TimedOut(timeout.as_secs())),
        };

        let (stdout_bytes, stdout_truncated) =
            stdout_res?.map_err(|e| GitCliError::CommandFailed(e.to_string()))?;
        let (stderr_bytes, _stderr_truncated) =
            stderr_res?.map_err(|e| GitCliError::CommandFailed(e.to_string()))?;

        if !status.success() {
            return Err(GitCliError::CommandFailed(Self::format_command_output(
                &stdout_bytes,
                &stderr_bytes,
            )));
        }
        if stdout_truncated {
            return Err(GitCliError::CommandFailed(format!(
                "git stdout exceeded {max_stdout_bytes} byte limit"
            )));
        }
        if let Some(Err(e)) = stdin_write_result {
            return Err(GitCliError::CommandFailed(format!(
                "failed to write to git stdin: {e}"
            )));
        }
        Ok(stdout_bytes)
    }

    pub fn git<I, S>(&self, repo_path: &Path, args: I) -> Result<String, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let out = self.git_impl(repo_path, args, None, None)?;
        Ok(String::from_utf8_lossy(&out).to_string())
    }

    fn git_with_env<I, S>(
        &self,
        repo_path: &Path,
        args: I,
        envs: &[(OsString, OsString)],
    ) -> Result<String, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let out = self.git_impl(repo_path, args, Some(envs), None)?;
        Ok(String::from_utf8_lossy(&out).to_string())
    }

    fn git_with_stdin<I, S>(
        &self,
        repo_path: &Path,
        args: I,
        envs: Option<&[(OsString, OsString)]>,
        stdin: &[u8],
    ) -> Result<String, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let out = self.git_impl(repo_path, args, envs, Some(stdin))?;
        Ok(String::from_utf8_lossy(&out).to_string())
    }

    fn format_command_output(stdout: &[u8], stderr: &[u8]) -> String {
        let stderr = String::from_utf8_lossy(stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(stdout).trim().to_string();
        match (stdout.is_empty(), stderr.is_empty()) {
            (true, true) => "Command failed with no output".to_string(),
            (false, false) => format!("--- stderr\n{stderr}\n--- stdout\n{stdout}"),
            (false, true) => format!("--- stdout\n{stdout}"),
            (true, false) => format!("--- stderr\n{stderr}"),
        }
    }

    fn apply_default_excludes<I, S>(args: I) -> Vec<OsString>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Self::apply_pathspec_filter(args, None)
    }

    pub(crate) fn apply_pathspec_filter<I, S>(
        args: I,
        pathspecs: Option<&Vec<String>>,
    ) -> Vec<OsString>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let filters = Self::build_pathspec_filter(pathspecs);
        let mut args = args
            .into_iter()
            .map(|s| s.as_ref().to_os_string())
            .collect::<Vec<_>>();
        if !filters.is_empty() {
            args.push("--".into());
            args.extend(filters);
        }
        args
    }

    fn build_pathspec_filter(pathspecs: Option<&Vec<String>>) -> Vec<OsString> {
        let mut filters = Vec::new();
        filters.extend(Self::get_default_pathspec_excludes());
        if let Some(pathspecs) = pathspecs {
            for p in pathspecs {
                if p.trim().is_empty() {
                    continue;
                }
                if p.starts_with(":(") {
                    filters.push(OsString::from(p));
                } else {
                    filters.push(OsString::from(format!(":(literal){p}")));
                }
            }
        }
        filters
    }

    fn get_default_pathspec_excludes() -> Vec<OsString> {
        ALWAYS_SKIP_DIRS
            .iter()
            .map(|d| OsString::from(format!(":(glob,exclude)**/{d}/")))
            .collect()
    }
}

fn resolve_git_path(worktree_path: &Path, raw: &str) -> PathBuf {
    let trimmed = Path::new(raw.trim());
    if trimmed.is_absolute() {
        trimmed.to_path_buf()
    } else {
        worktree_path.join(trimmed)
    }
}

fn authenticated_https_url(clone_url: &str, token: Option<&str>) -> String {
    let Some(token) = token.map(str::trim).filter(|value| !value.is_empty()) else {
        return clone_url.to_string();
    };
    let Some(rest) = clone_url.strip_prefix("https://") else {
        return clone_url.to_string();
    };
    if rest.contains('@') {
        return clone_url.to_string();
    }
    format!("https://x-access-token:{token}@{rest}")
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::Mutex, time::Instant};

    use super::*;

    static GIT_ENV_LOCK: Mutex<()> = Mutex::new(());

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn init_temp_repo() -> tempfile::TempDir {
        let td = tempfile::TempDir::new().unwrap();
        let git = GitCli::new();
        git.git(td.path(), ["init"]).unwrap();
        git.git(td.path(), ["config", "user.email", "test@example.com"])
            .unwrap();
        git.git(td.path(), ["config", "user.name", "Test"]).unwrap();
        fs::write(td.path().join("README"), "seed\n").unwrap();
        git.git(td.path(), ["add", "README"]).unwrap();
        git.git(td.path(), ["commit", "-m", "seed"]).unwrap();
        td
    }

    #[test]
    fn https_clone_url_embeds_a_token() {
        assert_eq!(
            authenticated_https_url("https://github.com/org/repo.git", Some(" secret ")),
            "https://x-access-token:secret@github.com/org/repo.git"
        );
        assert_eq!(
            authenticated_https_url("https://user@github.com/org/repo.git", Some("secret")),
            "https://user@github.com/org/repo.git"
        );
        assert_eq!(
            authenticated_https_url("git@github.com:org/repo.git", Some("secret")),
            "git@github.com:org/repo.git"
        );
    }

    #[test]
    fn worktree_add_uses_a_checkout_timeout() {
        assert_eq!(
            timeout_for_git_args(&os(&["worktree", "add", "-b", "vx/1", "/tmp/wt", "HEAD"])),
            GitCli::CHECKOUT_TIMEOUT
        );
        assert_eq!(
            timeout_for_git_args(&os(&["worktree", "list", "--porcelain"])),
            GitCli::DEFAULT_COMMAND_TIMEOUT
        );
        assert_eq!(
            timeout_for_git_args(&os(&["rev-parse", "--verify", "HEAD"])),
            GitCli::DEFAULT_COMMAND_TIMEOUT
        );
        assert_eq!(
            timeout_for_git_args(&os(&[
                "clone",
                "--",
                "https://example.com/repo.git",
                "dest"
            ])),
            GitCli::CLONE_TIMEOUT
        );
    }

    #[test]
    fn worktree_add_timeout_is_not_retried() {
        assert!(worktree_add_error_is_fatal_without_retry(
            &GitCliError::TimedOut(60)
        ));
        assert!(!worktree_add_error_is_fatal_without_retry(
            &GitCliError::CommandFailed("fatal: could not create worktree".into())
        ));
    }

    #[test]
    fn large_git_stdout_does_not_deadlock() {
        let repo = init_temp_repo();
        let blob = vec![b'x'; 256 * 1024];
        fs::write(repo.path().join("big.bin"), &blob).unwrap();
        let git = GitCli::new();
        git.git(repo.path(), ["add", "big.bin"]).unwrap();
        git.git(repo.path(), ["commit", "-m", "big"]).unwrap();

        let started = Instant::now();
        let out = git.git(repo.path(), ["show", "HEAD:big.bin"]).unwrap();
        assert_eq!(out.as_bytes(), blob.as_slice());
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "git show of a 256KiB blob should not wait for the 60s command timeout"
        );
    }

    #[test]
    fn inherited_git_dir_does_not_override_minus_c() {
        let _guard = GIT_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let repo_a = init_temp_repo();
        let repo_b = init_temp_repo();
        fs::write(repo_b.path().join("from-b"), "b\n").unwrap();
        let git = GitCli::new();
        git.git(repo_b.path(), ["add", "from-b"]).unwrap();
        git.git(repo_b.path(), ["commit", "-m", "b"]).unwrap();

        // SAFETY: serialized by GIT_ENV_LOCK for the duration of this test.
        unsafe {
            std::env::set_var("GIT_DIR", repo_a.path().join(".git"));
        }
        let listed = git.list_worktrees(repo_b.path());
        unsafe {
            std::env::remove_var("GIT_DIR");
        }
        let entries = listed.expect("list worktrees of repo B");
        let repo_b_canon =
            fs::canonicalize(repo_b.path()).unwrap_or_else(|_| repo_b.path().to_path_buf());
        assert!(
            entries.iter().any(|entry| {
                let path = PathBuf::from(&entry.path);
                fs::canonicalize(&path).unwrap_or(path) == repo_b_canon
            }),
            "GIT_DIR pointed at repo A, but -C must still list repo B; got {entries:?}"
        );
    }

    #[test]
    fn worktree_add_supports_long_filenames() {
        let repo = init_temp_repo();
        let git = GitCli::new();
        let nested_dir = repo.path().join("dist").join("assets");
        fs::create_dir_all(&nested_dir).unwrap();
        let long_name = format!(
            "_virtual_mf___mfe_internal__dimo_computer_use__mf_owner__57630545953823__loadShare__react_mf_1_jsx_mf_2_runtime__loadShare__{}.js",
            "x".repeat(80)
        );
        let relative_path = format!("dist/assets/{long_name}");
        fs::write(
            nested_dir.join(&long_name),
            "export default 1;
",
        )
        .unwrap();
        git.git(repo.path(), ["add", &relative_path]).unwrap();
        git.git(repo.path(), ["commit", "-m", "long filename"])
            .unwrap();

        let wt_parent = tempfile::TempDir::new().unwrap();
        let wt_path = wt_parent
            .path()
            .join("worktrees")
            .join("f103-member-session-2")
            .join("dimo-plugin-computer-use");
        fs::create_dir_all(wt_path.parent().unwrap()).unwrap();

        git.worktree_add_from_ref(
            repo.path(),
            &wt_path,
            "member/c6820fd2-93aa-5a16-a2b6-aef5e8c1814a/2380a641-c09a-5c99-9216-e25b2e256ce5",
            "HEAD",
        )
        .expect("worktree_add_from_ref should succeed with long paths");
        assert!(
            wt_path
                .join("dist")
                .join("assets")
                .join(&long_name)
                .is_file()
        );
    }

    #[test]
    fn cli_helpers_reject_flag_injection_and_unsafe_transports() {
        let repo = init_temp_repo();
        let git = GitCli::new();

        assert!(
            git.add_remote(
                repo.path(),
                "--upload-pack=evil",
                "https://example.com/r.git"
            )
            .is_err()
        );
        assert!(
            git.add_remote(repo.path(), "origin", "ext::sh -c evil")
                .is_err()
        );
        assert!(
            git.add_remote(repo.path(), "origin", "--upload-pack=evil")
                .is_err()
        );
        assert!(git.checkout_branch(repo.path(), "--orphan=evil").is_err());
        assert!(git.delete_branch(repo.path(), "--force").is_err());
        assert!(git.reset_to(repo.path(), "HEAD", "hard --merge").is_err());
        assert!(git.cherry_pick(repo.path(), "--strategy=evil").is_err());

        git.add_remote(repo.path(), "origin", "https://example.com/repo.git")
            .expect("valid remote should be added");
        assert_eq!(
            git.get_remote_url(repo.path(), "origin").unwrap(),
            "https://example.com/repo.git"
        );
        git.set_remote_url(repo.path(), "origin", "https://example.com/next.git")
            .expect("valid remote url update");
        assert_eq!(
            git.get_remote_url(repo.path(), "origin").unwrap(),
            "https://example.com/next.git"
        );
        git.remove_remote(repo.path(), "origin")
            .expect("valid remote removal");
    }

    #[test]
    fn is_rebase_in_progress_resolves_relative_git_path_against_worktree() {
        let repo = init_temp_repo();
        let git = GitCli::new();
        assert!(
            !git.is_rebase_in_progress(repo.path()).unwrap(),
            "fresh repo should not report rebase in progress"
        );

        let rebase_merge = repo.path().join(".git").join("rebase-merge");
        fs::create_dir_all(&rebase_merge).unwrap();
        assert!(
            git.is_rebase_in_progress(repo.path()).unwrap(),
            "relative .git/rebase-merge must be resolved against worktree_path, not process CWD"
        );
        fs::remove_dir_all(&rebase_merge).unwrap();

        let rebase_apply = repo.path().join(".git").join("rebase-apply");
        fs::create_dir_all(&rebase_apply).unwrap();
        assert!(
            git.is_rebase_in_progress(repo.path()).unwrap(),
            "relative .git/rebase-apply must be resolved against worktree_path, not process CWD"
        );
        fs::remove_dir_all(&rebase_apply).unwrap();

        let abs = repo.path().join(".git").join("rebase-merge");
        assert_eq!(
            resolve_git_path(repo.path(), ".git/rebase-merge\n"),
            repo.path().join(".git/rebase-merge")
        );
        assert_eq!(resolve_git_path(repo.path(), &abs.to_string_lossy()), abs);
    }

    #[test]
    fn worktree_add_create_branch_succeeds_and_preserves_existing_branch_on_failure() {
        let repo = init_temp_repo();
        let git = GitCli::new();

        let wt_parent = tempfile::TempDir::new().unwrap();
        let wt_new = wt_parent.path().join("wt-new");
        git.worktree_add(repo.path(), &wt_new, "feature/new-branch", true)
            .expect("worktree_add(create_branch = true) should create new branch from HEAD");
        assert!(wt_new.join("README").is_file());
        assert!(
            git.local_branch_exists(repo.path(), "feature/new-branch")
                .unwrap()
        );

        // Attempting to create a worktree with create_branch=true for an already-existing
        // branch must fail AND must NOT delete the pre-existing branch.
        git.git(repo.path(), ["branch", "existing-keep"]).unwrap();
        let existing_oid_before = git.resolve_commit(repo.path(), "existing-keep").unwrap();
        let wt_dup = wt_parent.path().join("wt-dup");
        assert!(
            git.worktree_add(repo.path(), &wt_dup, "existing-keep", true)
                .is_err(),
            "worktree_add(create_branch = true) must fail when branch already exists"
        );
        assert!(
            git.local_branch_exists(repo.path(), "existing-keep")
                .unwrap(),
            "failed worktree_add must never delete a pre-existing branch"
        );
        assert_eq!(
            git.resolve_commit(repo.path(), "existing-keep").unwrap(),
            existing_oid_before
        );

        // worktree_add_from_ref must also never delete a pre-existing branch on failure.
        let wt_dup_ref = wt_parent.path().join("wt-dup-ref");
        assert!(
            git.worktree_add_from_ref(repo.path(), &wt_dup_ref, "existing-keep", "HEAD")
                .is_err()
        );
        assert!(
            git.local_branch_exists(repo.path(), "existing-keep")
                .unwrap(),
            "failed worktree_add_from_ref must never delete a pre-existing branch"
        );
    }

    #[test]
    fn eight_concurrent_git_mutations_produce_zero_index_lock_failures() {
        let repo = init_temp_repo();
        let repo_path = repo.path().to_path_buf();

        // Pre-create 8 distinct files to stage concurrently on the same repository.
        for i in 0..8 {
            fs::write(repo_path.join(format!("worker_{i}.txt")), format!("content {i}\n"))
                .expect("write worker file");
        }

        let results: Vec<Result<(), GitCliError>> = thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|i| {
                    let path = repo_path.clone();
                    scope.spawn(move || {
                        let cli = GitCli::new();
                        let file = format!("worker_{i}.txt");
                        cli.stage_file(&path, &file)?;
                        cli.create_branch_at(&path, &format!("concurrent/branch-{i}"), "HEAD")?;
                        Ok(())
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("worker thread"))
                .collect()
        });

        for (i, res) in results.into_iter().enumerate() {
            assert!(
                res.is_ok(),
                "concurrent worker {i} failed with error (possible index.lock race): {res:?}"
            );
        }

        let cli = GitCli::new();
        cli.commit(&repo_path, "all 8 staged files")
            .expect("commit after concurrent staging");
    }

    #[test]
    fn transient_external_index_lock_is_retried_and_succeeds() {
        let repo = init_temp_repo();
        let repo_path = repo.path().to_path_buf();
        fs::write(repo_path.join("retry_me.txt"), "hello\n").expect("write file");

        // Simulate an external git process holding `.git/index.lock` briefly (~120ms).
        let lock_path = repo_path.join(".git").join("index.lock");
        fs::write(&lock_path, b"external lock").expect("create index.lock");
        let lock_to_release = lock_path.clone();
        let releaser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(120));
            let _ = fs::remove_file(lock_to_release);
        });

        let cli = GitCli::new();
        cli.stage_file(&repo_path, "retry_me.txt")
            .expect("stage_file should retry transient index.lock and succeed");
        releaser.join().expect("releaser joined");
    }

    #[test]
    fn large_concurrent_stdin_and_stdout_does_not_deadlock_and_respects_output_cap() {
        let repo = init_temp_repo();
        let cli = GitCli::new();

        // Feed >128 KiB to stdin (`hash-object --stdin` without `-w` — zero object pollution!).
        let payload = vec![b'a'; 256 * 1024];
        let started = Instant::now();
        let oid = cli
            .git_with_stdin(repo.path(), ["hash-object", "--stdin"], None, &payload)
            .expect("hash-object --stdin on 256KiB payload");
        assert_eq!(oid.trim().len(), 40);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "256KiB stdin must not deadlock"
        );

        // Verify bounded output enforcement rejects output exceeding limit cleanly without hanging.
        let blob = vec![b'z'; 64 * 1024];
        fs::write(repo.path().join("capped.bin"), &blob).expect("write capped.bin");
        cli.git(repo.path(), ["add", "capped.bin"]).expect("add");
        cli.git(repo.path(), ["commit", "-m", "capped"])
            .expect("commit");
        let args = os(&["show", "HEAD:capped.bin"]);
        let err = cli
            .run_git_once(
                repo.path(),
                &args,
                None,
                None,
                Duration::from_secs(10),
                1024,
            )
            .expect_err("stdout exceeding 1024-byte cap must return an error");
        assert!(
            err.to_string().contains("exceeded 1024 byte limit"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn build_pathspec_filter_prefixes_literal_for_nextjs_bracket_routes() {
        let repo = init_temp_repo();
        let cli = GitCli::new();
        let route_dir = repo.path().join("app").join("users").join("[id]");
        fs::create_dir_all(&route_dir).expect("mkdir route dir");
        fs::write(
            route_dir.join("page.tsx"),
            "export default function Page() { return null; }\n",
        )
        .expect("write page.tsx");

        let rel = "app/users/[id]/page.tsx".to_string();
        let filters = GitCli::build_pathspec_filter(Some(&vec![rel.clone()]));
        assert!(
            filters
                .iter()
                .any(|f| f == &OsString::from(":(literal)app/users/[id]/page.tsx")),
            "expected :(literal) prefix for bracket route pathspec: {filters:?}"
        );

        let args = GitCli::apply_pathspec_filter(
            ["ls-files", "--others", "--exclude-standard"],
            Some(&vec![rel]),
        );
        let out = cli.git(repo.path(), args).expect("git ls-files");
        assert_eq!(out.trim(), "app/users/[id]/page.tsx");
    }
}

/// Parsed entry from `git status --porcelain`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    /// Single-letter staged status (column X) or '?' for untracked
    pub staged: char,
    /// Single-letter unstaged status (column Y) or '?' for untracked
    pub unstaged: char,
    /// Current path (raw bytes to avoid lossy UTF-8 conversion)
    pub path: Vec<u8>,
    /// Original path (for renames), raw bytes
    pub orig_path: Option<Vec<u8>>,
    /// True if this entry is untracked ("??")
    pub is_untracked: bool,
}

/// Summary + entries for a working tree status
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeStatus {
    pub uncommitted_tracked: usize,
    pub untracked: usize,
    pub entries: Vec<StatusEntry>,
}
