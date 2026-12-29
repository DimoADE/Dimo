//! Low-level LFS-safe Git command execution, fast directory/HEAD resolution,
//! batch ref pruning (`git update-ref --stdin`), and quarantine diff helpers.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use tokio::io::AsyncWriteExt;
use uuid::Uuid;
use workspace_utils::process::{new_hidden_tokio_command, run_command_output_with_timeout};

use super::{
    CHECKPOINT_REF_PREFIX, CHECKPOINT_RESTORE_GIT_TIMEOUT, CheckpointRef, CheckpointRefError,
    CheckpointRefHandle, GitDiffSummary, quarantine::QuarantineDirGuard,
};

pub(crate) struct ResolvedGitDirs {
    pub(crate) git_dir: PathBuf,
    pub(crate) common_dir: PathBuf,
    pub(crate) objects_dir: PathBuf,
}

pub(crate) fn parse_ordinal_from_ref_tail(tail: &str, commit_subject: &str) -> Option<i32> {
    if let Ok(ord) = tail.parse::<i32>() {
        return Some(ord);
    }
    if let Some(rest) = tail.strip_prefix("turn-") {
        if let Ok(ord) = rest.parse::<i32>() {
            return Some(ord);
        }
        // For `turn-<turn_uuid>` refs, extract `turn-<ordinal>` from the checkpoint commit subject.
        if let Some(idx) = commit_subject.rfind("turn-")
            && let Ok(ord) = commit_subject[idx + 5..].trim().parse::<i32>()
        {
            return Some(ord);
        }
    }
    None
}

pub(crate) async fn batch_delete_refs(
    worktree: &Path,
    refs: &[String],
) -> Result<usize, CheckpointRefError> {
    if refs.is_empty() {
        return Ok(0);
    }
    let mut payload = String::with_capacity(refs.len() * 64);
    for r in refs {
        payload.push_str("delete ");
        payload.push_str(r);
        payload.push('\n');
    }
    run_git_with_stdin(
        worktree,
        None,
        &["update-ref", "--stdin"],
        &[],
        payload.as_bytes(),
        CHECKPOINT_RESTORE_GIT_TIMEOUT,
    )
    .await?;
    Ok(refs.len())
}

pub(crate) fn try_resolve_git_dirs_fast(worktree: &Path) -> Option<ResolvedGitDirs> {
    let dot_git = worktree.join(".git");
    if dot_git.is_dir() {
        let objects_dir = dot_git.join("objects");
        if objects_dir.is_dir() {
            return Some(ResolvedGitDirs {
                git_dir: dot_git.clone(),
                common_dir: dot_git,
                objects_dir,
            });
        }
    } else if dot_git.is_file() {
        let content = std::fs::read_to_string(&dot_git).ok()?;
        let raw_gitdir = content.trim().strip_prefix("gitdir:")?.trim();
        if raw_gitdir.is_empty() {
            return None;
        }
        let git_dir_candidate = PathBuf::from(raw_gitdir);
        let git_dir = if git_dir_candidate.is_absolute() {
            git_dir_candidate
        } else {
            worktree.join(git_dir_candidate)
        };
        if !git_dir.is_dir() {
            return None;
        }
        let commondir_file = git_dir.join("commondir");
        let common_dir = if commondir_file.is_file() {
            let raw_common = std::fs::read_to_string(&commondir_file).ok()?;
            let trimmed = raw_common.trim();
            let candidate = PathBuf::from(trimmed);
            if candidate.is_absolute() {
                candidate
            } else {
                git_dir.join(candidate)
            }
        } else {
            git_dir.clone()
        };
        let objects_dir = common_dir.join("objects");
        if objects_dir.is_dir() {
            return Some(ResolvedGitDirs {
                git_dir,
                common_dir,
                objects_dir,
            });
        }
    }
    None
}

pub(crate) fn should_check_retention_prune(
    worktree: &Path,
    conversation_id: Uuid,
    keep_recent: usize,
) -> bool {
    let Some(dirs) = try_resolve_git_dirs_fast(worktree) else {
        return true;
    };
    let hash_dir = dirs
        .common_dir
        .join("refs")
        .join("dimo")
        .join("checkpoints")
        .join(CheckpointRef::session_hash(conversation_id));
    let legacy_dir = dirs
        .common_dir
        .join("refs")
        .join("dimo")
        .join("checkpoints")
        .join(conversation_id.to_string());
    if legacy_dir.is_dir() {
        return true;
    }
    let packed_refs = dirs.common_dir.join("packed-refs");
    if packed_refs.is_file()
        && let Ok(text) = std::fs::read_to_string(&packed_refs)
        && text.contains(CHECKPOINT_REF_PREFIX)
    {
        return true;
    }
    let loose_count = std::fs::read_dir(&hash_dir)
        .ok()
        .map(|rd| rd.flatten().count())
        .unwrap_or(0);
    loose_count > keep_recent
}

pub(crate) async fn resolve_git_dirs(
    worktree: &Path,
    timeout: Duration,
) -> Result<ResolvedGitDirs, CheckpointRefError> {
    if !worktree.is_dir() {
        return Err(CheckpointRefError::NotAGitRepository(
            worktree.to_path_buf(),
        ));
    }

    if let Some(dirs) = try_resolve_git_dirs_fast(worktree) {
        return Ok(dirs);
    }

    let out = run_git(
        worktree,
        None,
        &["rev-parse", "--git-dir", "--git-common-dir"],
        &[],
        timeout,
    )
    .await
    .map_err(|_| CheckpointRefError::NotAGitRepository(worktree.to_path_buf()))?;

    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let raw_git_dir = lines
        .next()
        .ok_or_else(|| CheckpointRefError::NotAGitRepository(worktree.to_path_buf()))?;
    let raw_common_dir = lines.next().unwrap_or(raw_git_dir);

    let resolve_rel = |raw: &str| {
        let p = PathBuf::from(raw);
        if p.is_absolute() { p } else { worktree.join(p) }
    };

    let git_dir = resolve_rel(raw_git_dir);
    let common_dir = resolve_rel(raw_common_dir);
    if !git_dir.is_dir() || !common_dir.is_dir() {
        return Err(CheckpointRefError::NotAGitRepository(
            worktree.to_path_buf(),
        ));
    }
    let objects_dir = common_dir.join("objects");
    Ok(ResolvedGitDirs {
        git_dir,
        common_dir,
        objects_dir,
    })
}

pub(crate) async fn try_rev_parse_head_fast(
    worktree: &Path,
    dirs: &ResolvedGitDirs,
    timeout: Duration,
) -> Option<String> {
    if let Ok(head_raw) = std::fs::read_to_string(dirs.git_dir.join("HEAD")) {
        let trimmed = head_raw.trim();
        if let Some(ref_target) = trimmed.strip_prefix("ref:") {
            let ref_rel = ref_target.trim();
            if let Ok(oid_raw) = std::fs::read_to_string(dirs.common_dir.join(ref_rel)) {
                let oid = oid_raw.trim();
                if oid.len() >= 40 && oid.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Some(oid.to_string());
                }
            }
        } else if trimmed.len() >= 40 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(trimmed.to_string());
        }
    }
    try_rev_parse_head(worktree, timeout).await
}

pub(crate) async fn try_rev_parse_head(worktree: &Path, timeout: Duration) -> Option<String> {
    let out = run_git(
        worktree,
        None,
        &["rev-parse", "--verify", "HEAD"],
        &[],
        timeout,
    )
    .await
    .ok()?;
    let oid = String::from_utf8_lossy(&out).trim().to_string();
    (!oid.is_empty()).then_some(oid)
}

pub(crate) async fn resolve_ref_commit(
    worktree: &Path,
    ref_name: &str,
) -> Result<String, CheckpointRefError> {
    let spec = format!("{ref_name}^{{commit}}");
    let out = run_git(
        worktree,
        None,
        &["rev-parse", "--verify", &spec],
        &[],
        CHECKPOINT_RESTORE_GIT_TIMEOUT,
    )
    .await
    .map_err(|_| CheckpointRefError::CheckpointNotFound(ref_name.to_string()))?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

pub(crate) async fn verify_commit_oid(
    worktree: &Path,
    oid: &str,
    timeout: Duration,
) -> Result<String, CheckpointRefError> {
    let spec = format!("{}^{{commit}}", oid.trim());
    let out = run_git(
        worktree,
        None,
        &["rev-parse", "--verify", &spec],
        &[],
        timeout,
    )
    .await
    .map_err(|_| CheckpointRefError::CheckpointNotFound(oid.to_string()))?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

pub(crate) async fn resolve_tree_oid(
    worktree: &Path,
    commit_or_ref: &str,
    timeout: Duration,
) -> Result<String, CheckpointRefError> {
    let spec = format!("{}^{{tree}}", commit_or_ref.trim());
    let out = run_git(
        worktree,
        None,
        &["rev-parse", "--verify", &spec],
        &[],
        timeout,
    )
    .await
    .map_err(|_| CheckpointRefError::CheckpointNotFound(commit_or_ref.to_string()))?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

pub(crate) async fn verify_checkpoint_commit(
    worktree: &Path,
    handle: &CheckpointRefHandle,
) -> Result<String, CheckpointRefError> {
    if let Ok(oid) = resolve_ref_commit(worktree, &handle.ref_name).await {
        return Ok(oid);
    }
    for fallback_ref in [
        CheckpointRef::ref_name(handle.conversation_id, handle.turn_ordinal),
        CheckpointRef::turn_ordinal_ref_name(handle.conversation_id, handle.turn_ordinal),
        CheckpointRef::legacy_ref_name(handle.conversation_id, handle.turn_ordinal),
    ] {
        if fallback_ref != handle.ref_name
            && let Ok(oid) = resolve_ref_commit(worktree, &fallback_ref).await
        {
            return Ok(oid);
        }
    }
    if !handle.commit_oid.trim().is_empty()
        && let Ok(oid) =
            verify_commit_oid(worktree, &handle.commit_oid, CHECKPOINT_RESTORE_GIT_TIMEOUT).await
    {
        return Ok(oid);
    }
    Err(CheckpointRefError::CheckpointNotFound(
        handle.ref_name.clone(),
    ))
}

pub(crate) async fn compute_diff_against_tree(
    worktree: &Path,
    dirs: &ResolvedGitDirs,
    target_commit: &str,
) -> Result<GitDiffSummary, CheckpointRefError> {
    // Stage into a quarantine object dir so read-only diff_summary NEVER leaves orphan objects.
    let quarantine = QuarantineDirGuard::new(&dirs.common_dir)?;
    let idx = quarantine.index_path();
    let q_obj = quarantine.objects_dir().to_string_lossy().into_owned();
    let alt_obj = dirs.objects_dir.to_string_lossy().into_owned();
    let q_env = [
        ("GIT_OBJECT_DIRECTORY", q_obj.as_str()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", alt_obj.as_str()),
    ];

    if let Some(head) =
        try_rev_parse_head_fast(worktree, dirs, CHECKPOINT_RESTORE_GIT_TIMEOUT).await
    {
        run_git(
            worktree,
            Some(idx),
            &["read-tree", &head],
            &q_env,
            CHECKPOINT_RESTORE_GIT_TIMEOUT,
        )
        .await?;
    }
    run_git(
        worktree,
        Some(idx),
        &["add", "-A", "--", "."],
        &q_env,
        CHECKPOINT_RESTORE_GIT_TIMEOUT,
    )
    .await?;
    let current_tree_out = run_git(
        worktree,
        Some(idx),
        &["write-tree"],
        &q_env,
        CHECKPOINT_RESTORE_GIT_TIMEOUT,
    )
    .await?;
    let current_tree = String::from_utf8_lossy(&current_tree_out)
        .trim()
        .to_string();

    let diff_out = run_git(
        worktree,
        None,
        &["diff-tree", "--numstat", "-r", &current_tree, target_commit],
        &q_env,
        CHECKPOINT_RESTORE_GIT_TIMEOUT,
    )
    .await?;

    let mut files_changed = 0usize;
    let mut insertions = 0usize;
    let mut deletions = 0usize;
    for line in String::from_utf8_lossy(&diff_out).lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3 {
            files_changed += 1;
            insertions += parts[0].parse::<usize>().unwrap_or(0);
            deletions += parts[1].parse::<usize>().unwrap_or(0);
        }
    }

    Ok(GitDiffSummary {
        files_changed,
        insertions,
        deletions,
        restored_files: Vec::new(),
        removed_files: Vec::new(),
    })
}

pub(crate) async fn list_commit_paths(
    worktree: &Path,
    commit_oid: &str,
) -> Result<HashSet<String>, CheckpointRefError> {
    let out = run_git(
        worktree,
        None,
        &["ls-tree", "-r", "-z", "--name-only", commit_oid],
        &[],
        CHECKPOINT_RESTORE_GIT_TIMEOUT,
    )
    .await?;
    Ok(parse_nul_delimited_paths(&out))
}

pub(crate) async fn list_worktree_non_ignored_paths(
    worktree: &Path,
) -> Result<HashSet<String>, CheckpointRefError> {
    let tracked = run_git(
        worktree,
        None,
        &["ls-files", "-z"],
        &[],
        CHECKPOINT_RESTORE_GIT_TIMEOUT,
    )
    .await?;
    let untracked = run_git(
        worktree,
        None,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        &[],
        CHECKPOINT_RESTORE_GIT_TIMEOUT,
    )
    .await?;

    let mut combined = parse_nul_delimited_paths(&tracked);
    combined.extend(parse_nul_delimited_paths(&untracked));
    Ok(combined)
}

fn parse_nul_delimited_paths(raw: &[u8]) -> HashSet<String> {
    raw.split(|b| *b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect()
}

pub(crate) fn prune_empty_parent_dirs(removed_file: &Path, stop_at: &Path) {
    let mut current = removed_file.parent();
    while let Some(dir) = current {
        if dir == stop_at || !dir.starts_with(stop_at) {
            break;
        }
        let is_empty = std::fs::read_dir(dir)
            .ok()
            .is_some_and(|mut entries| entries.next().is_none());
        if !is_empty || std::fs::remove_dir(dir).is_err() {
            break;
        }
        current = dir.parent();
    }
}

/// Builds a Git command with LFS smudge/clean/process disabled and CRLF untouched.
fn build_lfs_safe_git_command(
    worktree: &Path,
    git_index_file: Option<&Path>,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> tokio::process::Command {
    let mut cmd = new_hidden_tokio_command(
        "git",
        [
            "-c",
            "core.quotepath=false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.clean=",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.required=false",
        ],
    );
    cmd.args(args);
    cmd.current_dir(worktree);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_LFS_SKIP_SMUDGE", "1");
    if let Some(index_path) = git_index_file {
        cmd.env("GIT_INDEX_FILE", index_path);
    }
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    cmd
}

pub(crate) async fn run_git(
    worktree: &Path,
    git_index_file: Option<&Path>,
    args: &[&str],
    extra_env: &[(&str, &str)],
    timeout: Duration,
) -> Result<Vec<u8>, CheckpointRefError> {
    let mut cmd = build_lfs_safe_git_command(worktree, git_index_file, args, extra_env);
    let started = Instant::now();
    let output = run_command_output_with_timeout(&mut cmd, timeout)
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::TimedOut {
                CheckpointRefError::CaptureTimedOut {
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    budget_ms: timeout.as_millis() as u64,
                }
            } else {
                CheckpointRefError::Io(err)
            }
        })?;
    if !output.status.success() {
        return Err(CheckpointRefError::GitCommandFailed {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output.stdout)
}

pub(crate) async fn run_git_with_stdin(
    worktree: &Path,
    git_index_file: Option<&Path>,
    args: &[&str],
    extra_env: &[(&str, &str)],
    stdin_bytes: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, CheckpointRefError> {
    let mut cmd = build_lfs_safe_git_command(worktree, git_index_file, args, extra_env);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(stdin_bytes).await?;
        drop(stdin);
    }
    let started = Instant::now();
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| CheckpointRefError::CaptureTimedOut {
            elapsed_ms: started.elapsed().as_millis() as u64,
            budget_ms: timeout.as_millis() as u64,
        })??;
    if !output.status.success() {
        return Err(CheckpointRefError::GitCommandFailed {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output.stdout)
}
