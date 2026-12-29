use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Bounded exponential backoff schedule (ms) for transient `.git/index.lock`
/// and ref-lock contention with external git processes.
pub(crate) const LOCK_RETRY_DELAYS_MS: [u64; 5] = [50, 100, 200, 400, 800];

const REPO_LOCK_EVICT_THRESHOLD: usize = 64;

static REPO_LOCKS: LazyLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Resolve the canonical git common directory (or canonicalized path if not yet a repo)
/// so all worktrees and spellings of the same repository share a single mutation lock.
pub(crate) fn canonical_repo_lock_key(repo_path: &Path) -> String {
    let target = resolve_git_common_dir(repo_path).unwrap_or_else(|| repo_path.to_path_buf());
    let normalized = utils::path::normalize_macos_private_alias(&target);
    let canonical = canonicalize_best_effort(&normalized);
    let cleaned = utils::path::normalize_windows_extended_path_prefix(canonical);
    let raw = cleaned.to_string_lossy();

    #[cfg(windows)]
    {
        raw.replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw.trim_end_matches('/').to_string()
    }
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    // Walk up until we find an existing ancestor so non-existent targets (e.g. `git init` / `clone`)
    // still canonicalize their existing parent consistently.
    let mut missing = Vec::new();
    let mut cursor = path;
    while !cursor.exists() {
        let Some(name) = cursor.file_name() else {
            break;
        };
        missing.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            break;
        };
        cursor = parent;
    }
    let mut resolved = fs::canonicalize(cursor).unwrap_or_else(|_| cursor.to_path_buf());
    for part in missing.into_iter().rev() {
        resolved.push(part);
    }
    resolved
}

fn resolve_git_common_dir(repo_path: &Path) -> Option<PathBuf> {
    let dot_git = repo_path.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file() {
        let content = fs::read_to_string(&dot_git).ok()?;
        let gitdir_raw = content
            .lines()
            .find_map(|line| line.trim().strip_prefix("gitdir:"))?
            .trim();
        let gitdir = {
            let p = Path::new(gitdir_raw);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                repo_path.join(p)
            }
        };
        let commondir_file = gitdir.join("commondir");
        if commondir_file.is_file()
            && let Ok(common_raw) = fs::read_to_string(&commondir_file)
        {
            let trimmed = common_raw.trim();
            if !trimmed.is_empty() {
                let p = Path::new(trimmed);
                return Some(if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    gitdir.join(p)
                });
            }
        }
        return Some(gitdir);
    }
    // Bare repository fallback: HEAD + objects dir directly in repo_path.
    if repo_path.join("HEAD").is_file() && repo_path.join("objects").is_dir() {
        return Some(repo_path.to_path_buf());
    }
    None
}

fn acquire_repo_lock(repo_path: &Path) -> Arc<Mutex<()>> {
    let key = canonical_repo_lock_key(repo_path);
    let mut locks = REPO_LOCKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if locks.len() >= REPO_LOCK_EVICT_THRESHOLD {
        locks.retain(|existing_key, lock| existing_key == &key || Arc::strong_count(lock) > 1);
    }
    locks
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Serialize a mutating Git operation for the canonical repository containing `repo_path`.
/// Uses poison-safe locking and automatically evicts uncontended entries when the table grows.
pub(crate) fn with_repo_mutation_lock<T>(repo_path: &Path, f: impl FnOnce() -> T) -> T {
    let lock = acquire_repo_lock(repo_path);
    let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f()
}

/// Classify whether a `git` CLI invocation mutates repository state (index, refs,
/// worktrees, config, or working tree) and therefore must be serialized per repo.
pub(crate) fn is_mutating_git_command(args: &[OsString]) -> bool {
    let mut verbs: Vec<&str> = Vec::with_capacity(2);
    let mut rest_flags: Vec<&str> = Vec::new();
    let mut skip_next = false;

    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        let Some(text) = arg.to_str() else {
            continue;
        };
        if text == "--" {
            break;
        }
        if verbs.is_empty() && matches!(text, "-c" | "-C" | "--git-dir" | "--work-tree") {
            skip_next = true;
            continue;
        }
        if text.starts_with('-') {
            if !verbs.is_empty() {
                rest_flags.push(text);
            }
            continue;
        }
        if verbs.len() < 2 {
            verbs.push(text);
        }
    }

    match verbs.as_slice() {
        [
            "add" | "commit" | "checkout" | "switch" | "reset" | "merge" | "rebase" | "cherry-pick"
            | "revert" | "restore" | "clean" | "apply" | "init" | "clone" | "fetch" | "pull"
            | "push" | "update-ref" | "sparse-checkout" | "gc" | "prune" | "rm" | "mv" | "am"
            | "read-tree" | "update-index" | "write-tree",
            ..,
        ] => true,
        ["worktree", sub] => !matches!(*sub, "list"),
        ["worktree"] => false,
        ["stash", sub] => !matches!(*sub, "list" | "show"),
        ["stash"] => true,
        ["remote", sub] => !matches!(*sub, "get-url" | "show"),
        ["remote"] => false,
        ["branch", ..] => !rest_flags.iter().any(|flag| {
            matches!(
                *flag,
                "-l" | "--list" | "--show-current" | "-a" | "--all" | "-r" | "--remotes"
            )
        }),
        ["tag", ..] => !rest_flags
            .iter()
            .any(|flag| matches!(*flag, "-l" | "--list" | "-v" | "--verify")),
        ["config", ..] => !rest_flags.iter().any(|flag| {
            matches!(
                *flag,
                "--get" | "--get-all" | "--get-regexp" | "--list" | "-l"
            )
        }),
        _ => false,
    }
}

/// Detect transient Git lock-file contention errors (e.g., `.git/index.lock` or ref lock
/// temporarily held by another git process or antivirus scanner).
pub(crate) fn is_transient_git_lock_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("index.lock")
        || lower.contains("another git process seems to be running")
        || lower.contains("packed-refs.lock")
        || lower.contains("head.lock")
        || lower.contains("shallow.lock")
        || lower.contains("config.lock")
        || ((lower.contains("unable to create '") || lower.contains("unable to create \""))
            && lower.contains(".lock"))
        || (lower.contains("cannot lock ref")
            && (lower.contains("unable to create")
                || lower.contains("file exists")
                || lower.contains(".lock")))
}

/// Compute bounded jittered exponential backoff delay for retry attempt `attempt` (0-indexed).
pub(crate) fn retry_backoff_duration(attempt: usize) -> Duration {
    let base_ms = LOCK_RETRY_DELAYS_MS
        .get(attempt)
        .copied()
        .unwrap_or(*LOCK_RETRY_DELAYS_MS.last().unwrap_or(&800));
    let max_jitter = (base_ms / 4).max(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(attempt as u64);
    let jitter_ms = (nanos.wrapping_add((attempt as u64).wrapping_mul(31))) % (max_jitter + 1);
    Duration::from_millis(base_ms + jitter_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn classifies_mutating_vs_readonly_git_commands() {
        assert!(is_mutating_git_command(&os(&["add", "-A"])));
        assert!(is_mutating_git_command(&os(&["commit", "-m", "msg"])));
        assert!(is_mutating_git_command(&os(&["checkout", "main"])));
        assert!(is_mutating_git_command(&os(&[
            "worktree", "add", "/tmp/wt", "HEAD"
        ])));
        assert!(is_mutating_git_command(&os(&["reset", "--hard", "HEAD"])));
        assert!(is_mutating_git_command(&os(&["branch", "-D", "old"])));
        assert!(is_mutating_git_command(&os(&["stash", "push"])));
        assert!(is_mutating_git_command(&os(&["remote", "add", "o", "u"])));

        assert!(!is_mutating_git_command(&os(&[
            "--no-optional-locks",
            "status",
            "--porcelain"
        ])));
        assert!(!is_mutating_git_command(&os(&["diff", "-M", "HEAD"])));
        assert!(!is_mutating_git_command(&os(&["log", "--max-count=10"])));
        assert!(!is_mutating_git_command(&os(&[
            "worktree",
            "list",
            "--porcelain"
        ])));
        assert!(!is_mutating_git_command(&os(&["stash", "list"])));
        assert!(!is_mutating_git_command(&os(&["remote", "-v"])));
        assert!(!is_mutating_git_command(&os(&[
            "remote", "get-url", "origin"
        ])));
        assert!(!is_mutating_git_command(&os(&["branch", "--list"])));
    }

    #[test]
    fn detects_transient_git_lock_errors() {
        assert!(is_transient_git_lock_error(
            "fatal: Unable to create '/repo/.git/index.lock': File exists."
        ));
        assert!(is_transient_git_lock_error(
            "Another git process seems to be running in this repository"
        ));
        assert!(is_transient_git_lock_error(
            "error: cannot lock ref 'refs/heads/main': Unable to create '/repo/.git/refs/heads/main.lock': File exists."
        ));
        assert!(!is_transient_git_lock_error(
            "fatal: not a git repository (or any of the parent directories): .git"
        ));
        assert!(!is_transient_git_lock_error(
            "fatal: invalid reference: nonexistent"
        ));
    }

    #[test]
    fn backoff_durations_grow_bounded_with_jitter() {
        for (attempt, base) in LOCK_RETRY_DELAYS_MS.iter().enumerate() {
            let delay = retry_backoff_duration(attempt);
            assert!(delay >= Duration::from_millis(*base));
            assert!(delay <= Duration::from_millis(*base + (*base / 4).max(1)));
        }
    }
}
