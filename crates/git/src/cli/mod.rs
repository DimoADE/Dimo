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
    /// Ignore CR-at-EOL (`\r\n` vs `\n`) differences when diffing against a base commit.
    /// Checkpoint commits store raw working-tree bytes (`core.autocrlf=false`), whereas
    /// `git diff <commit>` reuses `.git/index` LF blobs on Windows repos with `core.autocrlf=input|true`.
    pub ignore_cr_at_eol: bool,
}

impl Default for StatusDiffOptions {
    fn default() -> Self {
        Self {
            path_filter: None,
            include_untracked: true,
            ignore_cr_at_eol: false,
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

}

mod ops;
#[allow(unused_imports)]
use ops::*;

#[cfg(test)]
mod tests;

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
