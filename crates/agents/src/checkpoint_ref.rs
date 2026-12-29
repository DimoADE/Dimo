//! Orca-grade zero-index-pollution Git checkpoint refs.
//!
//! Stores immutable workspace snapshots under the private GC-immune namespace
//! `refs/dimo/checkpoints/<session_hash>/...` (invisible to `git branch` and
//! `git push`, immune to `git gc --prune=now`) while preserving full dual-read
//! compatibility with legacy `refs/dimo/checkpoints/<conversation_uuid>/<ordinal>` refs.
//!
//! # Six-Pattern Reliability Architecture
//! 1. **Private GC-Immune Ref Namespace**: `refs/dimo/checkpoints/<session_hash>/turn-<turn_id>`
//!    and `refs/dimo/checkpoints/<session_hash>/<turn_ordinal>`.
//! 2. **Quarantine Temp Object Dir + Atomic Hardlink Publish**: stages blobs, trees, and
//!    commits in `<git_common_dir>/dimo-quarantine-<uuid>/objects` via `GIT_OBJECT_DIRECTORY`
//!    and `GIT_ALTERNATE_OBJECT_DIRECTORIES`; only publishes via `fs::hard_link` (fallback
//!    atomic rename) after staging finishes within budget. Timeout/cancellation leaves
//!    **zero** orphan objects in `.git/objects/`.
//! 3. **5s Capture Budget + 2-Strike 5m Cooldown Circuit Breaker + `copyRefIfUnchanged`**:
//!    reuses unchanged checkpoints in <5ms; trips a 5-minute per-workspace cooldown after
//!    2 consecutive timeouts so slow/huge repos never stall turns.
//! 4. **LFS-Safe & Non-Git Graceful Degradation**: disables LFS smudge/clean filters,
//!    skips oversized files (>50 MiB) and nested `.git` submodules, and gracefully skips
//!    non-Git directories without ever creating `.git/`.
//! 5. **Per-Session Retention Cap (30 Checkpoints)**: atomically batch-prunes oldest refs
//!    via a single `git update-ref --stdin` invocation.
//! 6. **`RawWorkspaceBackup` Atomic Rollback Safety**: snapshots every target file
//!    byte-for-byte before mutating the workspace during rollback and atomically restores
//!    them if any mid-rollback write fails.

pub mod backup;
pub mod circuit_breaker;
mod git_ops;
mod quarantine;

#[cfg(test)]
mod tests;

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub use backup::RawWorkspaceBackup;
use circuit_breaker::compute_workspace_fingerprint;
pub use circuit_breaker::{
    CIRCUIT_BREAKER_COOLDOWN, CIRCUIT_BREAKER_STRIKE_LIMIT, CheckpointCircuitBreaker,
    DEFAULT_CAPTURE_BUDGET,
};
#[cfg(test)]
use git_ops::try_rev_parse_head;
use git_ops::{
    batch_delete_refs, compute_diff_against_tree, list_commit_paths,
    list_worktree_non_ignored_paths, parse_ordinal_from_ref_tail, prune_empty_parent_dirs,
    resolve_git_dirs, resolve_ref_commit, resolve_tree_oid, run_git, run_git_with_stdin,
    should_check_retention_prune, try_rev_parse_head_fast, verify_checkpoint_commit,
    verify_commit_oid,
};
pub use quarantine::MAX_CHECKPOINT_FILE_BYTES;
use quarantine::{QuarantineDirGuard, collect_excluded_paths, remove_file_force};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const CHECKPOINT_REF_PREFIX: &str = "refs/dimo/checkpoints";
/// Maximum checkpoints retained per conversation session before batch pruning.
pub const DEFAULT_RETENTION_CAP: usize = 30;
pub(crate) const CHECKPOINT_RESTORE_GIT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum CheckpointRefError {
    #[error("`{0}` is not inside a Git worktree")]
    NotAGitRepository(PathBuf),

    #[error("Checkpoint ref `{0}` was not found")]
    CheckpointNotFound(String),

    #[error("Git checkpoint capture timed out after {elapsed_ms}ms (budget {budget_ms}ms)")]
    CaptureTimedOut { elapsed_ms: u64, budget_ms: u64 },

    #[error(
        "Git checkpoint circuit breaker active for `{}` ({remaining_secs}s remaining)",
        worktree.display()
    )]
    CircuitBreakerOpen {
        worktree: PathBuf,
        remaining_secs: u64,
    },

    #[error("Git command `git {args}` failed: {stderr}")]
    GitCommandFailed { args: String, stderr: String },

    #[error("Rollback failed ({cause}); workspace restored from RawWorkspaceBackup")]
    RollbackFailedRestored {
        cause: String,
        restore_errors: Vec<String>,
    },

    #[error("I/O error during Git checkpoint operation: {0}")]
    Io(#[from] std::io::Error),
}

/// Handle to an immutable hidden Git commit stored under `refs/dimo/checkpoints/...`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRefHandle {
    pub conversation_id: Uuid,
    pub turn_ordinal: i32,
    pub ref_name: String,
    pub commit_oid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_commit_oid: Option<String>,
}

/// Rich outcome of an Orca-grade non-blocking checkpoint capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    /// Captured a fresh checkpoint commit via quarantine + atomic hardlink publish.
    Captured {
        handle: CheckpointRefHandle,
        tree_oid: String,
    },
    /// Fast-path `copyRefIfUnchanged`: working tree matched previous checkpoint; ref copied in <5ms.
    Reused {
        handle: CheckpointRefHandle,
        tree_oid: String,
    },
    /// Gracefully skipped without failing the user's turn.
    Skipped(CaptureSkipReason),
}

impl CaptureOutcome {
    pub fn handle(&self) -> Option<&CheckpointRefHandle> {
        match self {
            Self::Captured { handle, .. } | Self::Reused { handle, .. } => Some(handle),
            Self::Skipped(_) => None,
        }
    }

    pub fn tree_oid(&self) -> Option<&str> {
        match self {
            Self::Captured { tree_oid, .. } | Self::Reused { tree_oid, .. } => {
                Some(tree_oid.as_str())
            }
            Self::Skipped(_) => None,
        }
    }

    pub fn status_label(&self) -> &'static str {
        match self {
            Self::Captured { .. } => "captured",
            Self::Reused { .. } => "reused",
            Self::Skipped(reason) => reason.status_label(),
        }
    }
}

/// Non-fatal reason a checkpoint capture was skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureSkipReason {
    NotAGitRepository,
    Timeout {
        elapsed_ms: u64,
        consecutive_timeouts: u32,
        cooldown_activated: bool,
    },
    CircuitBreakerCooldown {
        remaining_secs: u64,
    },
    GitError(String),
}

impl CaptureSkipReason {
    pub fn status_label(&self) -> &'static str {
        match self {
            Self::NotAGitRepository => "skipped_non_git",
            Self::Timeout { .. } => "skipped_timeout",
            Self::CircuitBreakerCooldown { .. } => "skipped_cooldown",
            Self::GitError(_) => "skipped_error",
        }
    }
}

/// Configuration for [`CheckpointRef`] captures (allows custom budgets/breakers in tests).
#[derive(Debug, Clone, Copy)]
pub struct CaptureOptions {
    pub capture_budget: Duration,
    pub retention_cap: usize,
    pub max_file_bytes: u64,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            capture_budget: DEFAULT_CAPTURE_BUDGET,
            retention_cap: DEFAULT_RETENTION_CAP,
            max_file_bytes: MAX_CHECKPOINT_FILE_BYTES,
        }
    }
}

/// One file patch entry used to materialize a legacy inline checkpoint into a Git tree.
#[derive(Debug, Clone)]
pub struct LegacySnapshotPatchEntry {
    pub path: String,
    pub old_path: Option<String>,
    pub deleted: bool,
    pub content: Option<Vec<u8>>,
}

/// Result of materializing a legacy inline snapshot into a private Git checkpoint ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedCheckpointRef {
    pub ref_name: String,
    pub commit_oid: String,
    pub tree_oid: String,
}

/// Summary of working-tree changes between current disk state and a checkpoint tree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffSummary {
    pub files_changed: usize,
    pub insertions: usize,
    pub deletions: usize,
    pub restored_files: Vec<String>,
    pub removed_files: Vec<String>,
}

/// Stateless service managing hidden Git checkpoint refs for multi-turn Rewind.
#[derive(Debug, Clone, Copy, Default)]
pub struct CheckpointRef;

impl CheckpointRef {
    pub const fn new() -> Self {
        Self
    }

    /// Deterministic compact session hash used in `refs/dimo/checkpoints/<session_hash>/...`.
    pub fn session_hash(conversation_id: Uuid) -> String {
        let digest = Sha256::digest(conversation_id.to_string().as_bytes());
        let mut out = String::with_capacity(16);
        for byte in &digest[..8] {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    }

    /// Private ordinal checkpoint ref under `refs/dimo/checkpoints/<session_hash>/<turn_ordinal>`.
    pub fn ref_name(conversation_id: Uuid, turn_ordinal: i32) -> String {
        format!(
            "{CHECKPOINT_REF_PREFIX}/{}/{turn_ordinal}",
            Self::session_hash(conversation_id)
        )
    }

    /// Private per-turn checkpoint ref under `refs/dimo/checkpoints/<session_hash>/turn-<turn_id>`.
    pub fn turn_ref_name(conversation_id: Uuid, turn_id: Uuid) -> String {
        format!(
            "{CHECKPOINT_REF_PREFIX}/{}/turn-{turn_id}",
            Self::session_hash(conversation_id)
        )
    }

    /// Private per-ordinal `turn-` ref under `refs/dimo/checkpoints/<session_hash>/turn-<ordinal>`.
    pub fn turn_ordinal_ref_name(conversation_id: Uuid, turn_ordinal: i32) -> String {
        format!(
            "{CHECKPOINT_REF_PREFIX}/{}/turn-{turn_ordinal}",
            Self::session_hash(conversation_id)
        )
    }

    /// Legacy v1/v2 checkpoint ref format preserved for seamless backward-compatible reads.
    pub fn legacy_ref_name(conversation_id: Uuid, turn_ordinal: i32) -> String {
        format!("{CHECKPOINT_REF_PREFIX}/{conversation_id}/{turn_ordinal}")
    }

    /// Captures all tracked modifications, deletions, and non-ignored untracked files
    /// in `worktree` into `refs/dimo/checkpoints/<session_hash>/<turn_ordinal>` using
    /// quarantine object staging, atomic hardlink publish, 5s budget, circuit breaker,
    /// `copyRefIfUnchanged`, LFS-safe flags, and automatic 30-checkpoint retention pruning.
    pub async fn capture(
        &self,
        worktree: &Path,
        conversation_id: Uuid,
        turn_ordinal: i32,
    ) -> Result<CheckpointRefHandle, CheckpointRefError> {
        let ref_name = Self::ref_name(conversation_id, turn_ordinal);
        match self
            .capture_into_ref(
                worktree,
                conversation_id,
                turn_ordinal,
                &ref_name,
                CaptureOptions::default(),
                CheckpointCircuitBreaker::global(),
                Instant::now(),
            )
            .await
        {
            CaptureOutcome::Captured { handle, .. } | CaptureOutcome::Reused { handle, .. } => {
                Ok(handle)
            }
            CaptureOutcome::Skipped(CaptureSkipReason::NotAGitRepository) => Err(
                CheckpointRefError::NotAGitRepository(worktree.to_path_buf()),
            ),
            CaptureOutcome::Skipped(CaptureSkipReason::Timeout { elapsed_ms, .. }) => {
                Err(CheckpointRefError::CaptureTimedOut {
                    elapsed_ms,
                    budget_ms: DEFAULT_CAPTURE_BUDGET.as_millis() as u64,
                })
            }
            CaptureOutcome::Skipped(CaptureSkipReason::CircuitBreakerCooldown {
                remaining_secs,
            }) => Err(CheckpointRefError::CircuitBreakerOpen {
                worktree: worktree.to_path_buf(),
                remaining_secs,
            }),
            CaptureOutcome::Skipped(CaptureSkipReason::GitError(msg)) => {
                Err(CheckpointRefError::GitCommandFailed {
                    args: "checkpoint capture".to_string(),
                    stderr: msg,
                })
            }
        }
    }

    /// Non-blocking Orca-grade capture for a turn under
    /// `refs/dimo/checkpoints/<session_hash>/turn-<turn_id>`.
    ///
    /// Never fails on non-Git directories, timeouts, or active circuit-breaker cooldowns —
    /// instead returns [`CaptureOutcome::Skipped`].
    pub async fn capture_turn_outcome(
        &self,
        worktree: &Path,
        conversation_id: Uuid,
        turn_ordinal: i32,
        turn_id: Uuid,
    ) -> CaptureOutcome {
        let ref_name = Self::turn_ref_name(conversation_id, turn_id);
        self.capture_into_ref(
            worktree,
            conversation_id,
            turn_ordinal,
            &ref_name,
            CaptureOptions::default(),
            CheckpointCircuitBreaker::global(),
            Instant::now(),
        )
        .await
    }

    /// Captures into an arbitrary private ref with explicit budget, breaker, and clock.
    #[allow(clippy::too_many_arguments)]
    pub async fn capture_into_ref(
        &self,
        worktree: &Path,
        conversation_id: Uuid,
        turn_ordinal: i32,
        target_ref_name: &str,
        options: CaptureOptions,
        breaker: &CheckpointCircuitBreaker,
        now: Instant,
    ) -> CaptureOutcome {
        if let Some(remaining) = breaker.cooldown_remaining(worktree, now) {
            return CaptureOutcome::Skipped(CaptureSkipReason::CircuitBreakerCooldown {
                remaining_secs: remaining.as_secs().max(1),
            });
        }

        let started = Instant::now();
        let fut = capture_inner(
            worktree,
            conversation_id,
            turn_ordinal,
            target_ref_name,
            options,
            breaker,
            now,
        );

        let result = tokio::time::timeout(options.capture_budget, fut).await;
        match result {
            Err(_) => {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                let (consecutive_timeouts, cooldown_activated) =
                    breaker.record_timeout(worktree, now);
                tracing::warn!(
                    worktree = %worktree.display(),
                    %conversation_id,
                    turn_ordinal,
                    elapsed_ms,
                    consecutive_timeouts,
                    cooldown_activated,
                    "git checkpoint capture exceeded budget; quarantine dropped with zero orphan objects"
                );
                CaptureOutcome::Skipped(CaptureSkipReason::Timeout {
                    elapsed_ms,
                    consecutive_timeouts,
                    cooldown_activated,
                })
            }
            Ok(Ok(outcome)) => {
                breaker.record_success(worktree, now);
                if options.retention_cap > 0
                    && should_check_retention_prune(
                        worktree,
                        conversation_id,
                        options.retention_cap,
                    )
                    && let Err(err) = self
                        .prune(worktree, conversation_id, options.retention_cap)
                        .await
                {
                    tracing::debug!(
                        worktree = %worktree.display(),
                        %conversation_id,
                        %err,
                        "best-effort checkpoint retention prune skipped"
                    );
                }
                outcome
            }
            Ok(Err(CheckpointRefError::NotAGitRepository(_))) => {
                CaptureOutcome::Skipped(CaptureSkipReason::NotAGitRepository)
            }
            Ok(Err(CheckpointRefError::CaptureTimedOut { elapsed_ms, .. })) => {
                let (consecutive_timeouts, cooldown_activated) =
                    breaker.record_timeout(worktree, now);
                CaptureOutcome::Skipped(CaptureSkipReason::Timeout {
                    elapsed_ms,
                    consecutive_timeouts,
                    cooldown_activated,
                })
            }
            Ok(Err(err)) => {
                tracing::warn!(
                    worktree = %worktree.display(),
                    %conversation_id,
                    turn_ordinal,
                    %err,
                    "git checkpoint capture skipped due to git error"
                );
                CaptureOutcome::Skipped(CaptureSkipReason::GitError(err.to_string()))
            }
        }
    }

    /// Points `target_ref_name` at an already-existing checkpoint `commit_oid` in <5ms
    /// and returns its tree OID.
    pub async fn alias_ref(
        &self,
        worktree: &Path,
        target_ref_name: &str,
        commit_oid: &str,
    ) -> Result<String, CheckpointRefError> {
        let _ = resolve_git_dirs(worktree, DEFAULT_CAPTURE_BUDGET).await?;
        let verified = verify_commit_oid(worktree, commit_oid, DEFAULT_CAPTURE_BUDGET).await?;
        let tree_oid = resolve_tree_oid(worktree, &verified, DEFAULT_CAPTURE_BUDGET).await?;
        run_git(
            worktree,
            None,
            &["update-ref", target_ref_name, &verified],
            &[],
            DEFAULT_CAPTURE_BUDGET,
        )
        .await?;
        Ok(tree_oid)
    }

    /// Materializes a historical legacy inline snapshot (`base_head_commit` + file patch entries)
    /// into a private Git checkpoint ref using quarantine staging, verifies every single entry
    /// byte-for-byte against the resulting tree before publishing, and atomically publishes via
    /// hardlinks. If verification fails, zero objects leak into `.git/objects/`.
    pub async fn materialize_from_base_and_entries(
        &self,
        worktree: &Path,
        base_head_commit: &str,
        target_ref_name: &str,
        commit_message: &str,
        entries: &[LegacySnapshotPatchEntry],
    ) -> Result<MaterializedCheckpointRef, CheckpointRefError> {
        let dirs = resolve_git_dirs(worktree, CHECKPOINT_RESTORE_GIT_TIMEOUT).await?;
        let base_oid =
            verify_commit_oid(worktree, base_head_commit, CHECKPOINT_RESTORE_GIT_TIMEOUT).await?;

        let quarantine = QuarantineDirGuard::new(&dirs.common_dir)?;
        let idx = quarantine.index_path();
        let q_obj = quarantine.objects_dir().to_string_lossy().into_owned();
        let alt_obj = dirs.objects_dir.to_string_lossy().into_owned();
        let q_env = [
            ("GIT_OBJECT_DIRECTORY", q_obj.as_str()),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", alt_obj.as_str()),
        ];

        run_git(
            worktree,
            Some(idx),
            &["read-tree", &base_oid],
            &q_env,
            CHECKPOINT_RESTORE_GIT_TIMEOUT,
        )
        .await?;

        for entry in entries {
            if let Some(ref old_path) = entry.old_path
                && old_path != &entry.path
            {
                let _ = run_git(
                    worktree,
                    Some(idx),
                    &["update-index", "--force-remove", "--", old_path.as_str()],
                    &q_env,
                    CHECKPOINT_RESTORE_GIT_TIMEOUT,
                )
                .await;
            }
            if entry.deleted {
                let _ = run_git(
                    worktree,
                    Some(idx),
                    &["update-index", "--force-remove", "--", entry.path.as_str()],
                    &q_env,
                    CHECKPOINT_RESTORE_GIT_TIMEOUT,
                )
                .await;
            } else if let Some(ref bytes) = entry.content {
                let blob_out = run_git_with_stdin(
                    worktree,
                    Some(idx),
                    &["hash-object", "-w", "--stdin"],
                    &q_env,
                    bytes,
                    CHECKPOINT_RESTORE_GIT_TIMEOUT,
                )
                .await?;
                let blob_oid = String::from_utf8_lossy(&blob_out).trim().to_string();
                let cacheinfo = format!("100644,{blob_oid},{}", entry.path);
                run_git(
                    worktree,
                    Some(idx),
                    &["update-index", "--add", "--cacheinfo", &cacheinfo],
                    &q_env,
                    CHECKPOINT_RESTORE_GIT_TIMEOUT,
                )
                .await?;
            }
        }

        let tree_out = run_git(
            worktree,
            Some(idx),
            &["write-tree"],
            &q_env,
            CHECKPOINT_RESTORE_GIT_TIMEOUT,
        )
        .await?;
        let tree_oid = String::from_utf8_lossy(&tree_out).trim().to_string();

        // Byte-for-byte verification BEFORE publishing a single object into `.git/objects/`.
        for entry in entries {
            let spec = format!("{tree_oid}:{}", entry.path);
            if entry.deleted {
                if run_git(
                    worktree,
                    None,
                    &["cat-file", "-e", &spec],
                    &q_env,
                    CHECKPOINT_RESTORE_GIT_TIMEOUT,
                )
                .await
                .is_ok()
                {
                    return Err(CheckpointRefError::GitCommandFailed {
                        args: format!("verify deleted {}", entry.path),
                        stderr: "deleted file still present in synthesized checkpoint tree"
                            .to_string(),
                    });
                }
            } else if let Some(ref expected_bytes) = entry.content {
                let actual_bytes = run_git(
                    worktree,
                    None,
                    &["cat-file", "blob", &spec],
                    &q_env,
                    CHECKPOINT_RESTORE_GIT_TIMEOUT,
                )
                .await?;
                if actual_bytes != *expected_bytes {
                    return Err(CheckpointRefError::GitCommandFailed {
                        args: format!("verify blob {}", entry.path),
                        stderr: "synthesized checkpoint blob bytes mismatch".to_string(),
                    });
                }
            }
        }

        let commit_env = [
            ("GIT_OBJECT_DIRECTORY", q_obj.as_str()),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", alt_obj.as_str()),
            ("GIT_AUTHOR_NAME", "Dimo Checkpoint"),
            ("GIT_AUTHOR_EMAIL", "checkpoint@dimo.local"),
            ("GIT_COMMITTER_NAME", "Dimo Checkpoint"),
            ("GIT_COMMITTER_EMAIL", "checkpoint@dimo.local"),
        ];
        let commit_out = run_git(
            worktree,
            Some(idx),
            &[
                "commit-tree",
                &tree_oid,
                "-p",
                &base_oid,
                "-m",
                commit_message,
            ],
            &commit_env,
            CHECKPOINT_RESTORE_GIT_TIMEOUT,
        )
        .await?;
        let commit_oid = String::from_utf8_lossy(&commit_out).trim().to_string();

        quarantine.publish_into(&dirs.objects_dir)?;
        run_git(
            worktree,
            None,
            &["update-ref", target_ref_name, &commit_oid],
            &[],
            CHECKPOINT_RESTORE_GIT_TIMEOUT,
        )
        .await?;

        Ok(MaterializedCheckpointRef {
            ref_name: target_ref_name.to_string(),
            commit_oid,
            tree_oid,
        })
    }

    /// Verifies that an existing commit's tree matches all `entries` byte-for-byte.
    pub async fn verify_commit_matches_entries(
        &self,
        worktree: &Path,
        commit_oid: &str,
        entries: &[LegacySnapshotPatchEntry],
    ) -> Result<bool, CheckpointRefError> {
        let _ = resolve_git_dirs(worktree, CHECKPOINT_RESTORE_GIT_TIMEOUT).await?;
        let tree_oid =
            match resolve_tree_oid(worktree, commit_oid, CHECKPOINT_RESTORE_GIT_TIMEOUT).await {
                Ok(oid) => oid,
                Err(_) => return Ok(false),
            };

        for entry in entries {
            let spec = format!("{tree_oid}:{}", entry.path);
            if entry.deleted {
                if run_git(
                    worktree,
                    None,
                    &["cat-file", "-e", &spec],
                    &[],
                    CHECKPOINT_RESTORE_GIT_TIMEOUT,
                )
                .await
                .is_ok()
                {
                    return Ok(false);
                }
            } else if let Some(ref expected) = entry.content {
                let Ok(actual) = run_git(
                    worktree,
                    None,
                    &["cat-file", "blob", &spec],
                    &[],
                    CHECKPOINT_RESTORE_GIT_TIMEOUT,
                )
                .await
                else {
                    return Ok(false);
                };
                if actual != *expected {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Computes a non-mutating diff summary between the current working tree and `handle`.
    /// Uses a quarantine object dir so diff computation leaves zero orphan objects in `.git/objects/`.
    pub async fn diff_summary(
        &self,
        worktree: &Path,
        handle: &CheckpointRefHandle,
    ) -> Result<GitDiffSummary, CheckpointRefError> {
        let dirs = resolve_git_dirs(worktree, CHECKPOINT_RESTORE_GIT_TIMEOUT).await?;
        let target_commit = verify_checkpoint_commit(worktree, handle).await?;
        compute_diff_against_tree(worktree, &dirs, &target_commit).await
    }

    /// Restores `worktree` files (both tracked and checkpointed untracked) to the exact
    /// tree recorded in `handle`, protected by [`RawWorkspaceBackup`].
    ///
    /// If any file removal or checkout fails mid-way (e.g., Windows file lock / permission
    /// error), [`RawWorkspaceBackup`] atomically restores the pre-rollback files so the
    /// workspace is never left half-reverted.
    pub async fn restore(
        &self,
        worktree: &Path,
        handle: &CheckpointRefHandle,
    ) -> Result<GitDiffSummary, CheckpointRefError> {
        self.restore_internal(worktree, handle, None, MAX_CHECKPOINT_FILE_BYTES)
            .await
    }

    async fn restore_internal(
        &self,
        worktree: &Path,
        handle: &CheckpointRefHandle,
        fault_inject_after_removals: Option<std::io::ErrorKind>,
        max_file_bytes: u64,
    ) -> Result<GitDiffSummary, CheckpointRefError> {
        let dirs = resolve_git_dirs(worktree, CHECKPOINT_RESTORE_GIT_TIMEOUT).await?;
        let target_commit = verify_checkpoint_commit(worktree, handle).await?;

        let mut summary = compute_diff_against_tree(worktree, &dirs, &target_commit).await?;

        let target_paths = list_commit_paths(worktree, &target_commit).await?;
        let current_paths = list_worktree_non_ignored_paths(worktree).await?;

        let paths_to_remove: Vec<String> = current_paths
            .iter()
            .filter(|rel| !target_paths.contains(*rel))
            .filter(|rel| {
                // Never delete pre-existing oversized files that `capture` excluded
                // from checkpoint staging (> `max_file_bytes`).
                let full_path = worktree.join(rel);
                !std::fs::symlink_metadata(&full_path)
                    .is_ok_and(|meta| meta.is_file() && meta.len() > max_file_bytes)
            })
            .cloned()
            .collect();

        // Snapshot EVERY affected path byte-for-byte BEFORE mutating anything on disk.
        let affected_paths = target_paths.iter().chain(paths_to_remove.iter());
        let backup = RawWorkspaceBackup::capture(worktree, Some(&dirs.git_dir), affected_paths)?;

        let apply_result: Result<Vec<String>, CheckpointRefError> = async {
            let mut removed_files = Vec::new();
            for rel_path in &paths_to_remove {
                let full_path = worktree.join(rel_path);
                if full_path.is_file() || full_path.is_symlink() {
                    remove_file_force(&full_path)?;
                    prune_empty_parent_dirs(&full_path, worktree);
                    removed_files.push(rel_path.clone());
                }
            }
            removed_files.sort();

            if let Some(err_kind) = fault_inject_after_removals {
                return Err(CheckpointRefError::Io(std::io::Error::new(
                    err_kind,
                    "simulated mid-rollback write failure",
                )));
            }

            // Materialize every blob in `target_commit` into `worktree` via an isolated
            // temporary index inside a quarantine dir so `.git/index` and `HEAD` stay untouched.
            let quarantine = QuarantineDirGuard::new(&dirs.common_dir)?;
            let idx = quarantine.index_path();
            run_git(
                worktree,
                Some(idx),
                &["read-tree", &target_commit],
                &[],
                CHECKPOINT_RESTORE_GIT_TIMEOUT,
            )
            .await?;
            run_git(
                worktree,
                Some(idx),
                &["checkout-index", "-a", "-f"],
                &[],
                CHECKPOINT_RESTORE_GIT_TIMEOUT,
            )
            .await?;

            Ok(removed_files)
        }
        .await;

        match apply_result {
            Ok(removed_files) => {
                CheckpointCircuitBreaker::global().invalidate_workspace(worktree);
                let mut restored_files: Vec<String> = target_paths.into_iter().collect();
                restored_files.sort();
                summary.restored_files = restored_files;
                summary.removed_files = removed_files;
                Ok(summary)
            }
            Err(cause) => {
                let restore_errors = backup.restore_all(worktree);
                tracing::warn!(
                    worktree = %worktree.display(),
                    %cause,
                    restore_error_count = restore_errors.len(),
                    "checkpoint restore failed mid-way; restored original files from RawWorkspaceBackup"
                );
                Err(CheckpointRefError::RollbackFailedRestored {
                    cause: cause.to_string(),
                    restore_errors,
                })
            }
        }
    }

    /// Convenience helper resolving `refs/dimo/checkpoints/...` (trying private `<session_hash>`
    /// namespace first, then legacy `<conversation_id>` namespace) and restoring `worktree`.
    pub async fn restore_by_ordinal(
        &self,
        worktree: &Path,
        conversation_id: Uuid,
        turn_ordinal: i32,
    ) -> Result<GitDiffSummary, CheckpointRefError> {
        let candidates = [
            Self::ref_name(conversation_id, turn_ordinal),
            Self::turn_ordinal_ref_name(conversation_id, turn_ordinal),
            Self::legacy_ref_name(conversation_id, turn_ordinal),
        ];
        for candidate in &candidates {
            if let Ok(commit_oid) = resolve_ref_commit(worktree, candidate).await {
                let handle = CheckpointRefHandle {
                    conversation_id,
                    turn_ordinal,
                    ref_name: candidate.clone(),
                    commit_oid,
                    head_commit_oid: None,
                };
                return self.restore(worktree, &handle).await;
            }
        }
        Err(CheckpointRefError::CheckpointNotFound(Self::ref_name(
            conversation_id,
            turn_ordinal,
        )))
    }

    /// Lists all recorded checkpoint handles for `conversation_id` across BOTH the new
    /// private `<session_hash>` namespace and legacy `<conversation_id>` namespace,
    /// ordered by `turn_ordinal` ascending.
    pub async fn list_checkpoints(
        &self,
        worktree: &Path,
        conversation_id: Uuid,
    ) -> Result<Vec<CheckpointRefHandle>, CheckpointRefError> {
        let _ = resolve_git_dirs(worktree, CHECKPOINT_RESTORE_GIT_TIMEOUT).await?;
        let hash_prefix = format!(
            "{CHECKPOINT_REF_PREFIX}/{}/",
            Self::session_hash(conversation_id)
        );
        let legacy_prefix = format!("{CHECKPOINT_REF_PREFIX}/{conversation_id}/");
        let out = run_git(
            worktree,
            None,
            &[
                "for-each-ref",
                "--format=%(refname)\t%(objectname)\t%(subject)",
                hash_prefix.as_str(),
                legacy_prefix.as_str(),
            ],
            &[],
            CHECKPOINT_RESTORE_GIT_TIMEOUT,
        )
        .await?;

        let mut handles = Vec::new();
        for line in String::from_utf8_lossy(&out).lines() {
            let mut parts = line.trim().splitn(3, '\t');
            let Some(ref_name) = parts.next() else {
                continue;
            };
            let Some(oid) = parts.next() else {
                continue;
            };
            let subject = parts.next().unwrap_or("");
            let tail = ref_name
                .strip_prefix(&hash_prefix)
                .or_else(|| ref_name.strip_prefix(&legacy_prefix));
            let Some(tail) = tail else {
                continue;
            };
            let Some(turn_ordinal) = parse_ordinal_from_ref_tail(tail, subject) else {
                continue;
            };
            handles.push(CheckpointRefHandle {
                conversation_id,
                turn_ordinal,
                ref_name: ref_name.to_string(),
                commit_oid: oid.to_string(),
                head_commit_oid: None,
            });
        }
        handles.sort_by(|a, b| {
            a.turn_ordinal
                .cmp(&b.turn_ordinal)
                .then_with(|| a.ref_name.cmp(&b.ref_name))
        });
        Ok(handles)
    }

    /// Prunes older checkpoint refs for `conversation_id`, keeping the newest `keep_recent`
    /// distinct turns grouped by `turn_ordinal` (across both new and legacy namespaces, so
    /// turns with both `<ordinal>` and `turn-<uuid>` aliases retain all `keep_recent` full turns)
    /// via a SINGLE atomic `git update-ref --stdin` invocation. Returns the number of deleted refs.
    pub async fn prune(
        &self,
        worktree: &Path,
        conversation_id: Uuid,
        keep_recent: usize,
    ) -> Result<usize, CheckpointRefError> {
        let handles = self.list_checkpoints(worktree, conversation_id).await?;
        let mut distinct_ordinals: Vec<i32> = handles.iter().map(|h| h.turn_ordinal).collect();
        distinct_ordinals.sort_unstable_by(|a, b| b.cmp(a));
        distinct_ordinals.dedup();

        if distinct_ordinals.len() <= keep_recent {
            return Ok(0);
        }

        let kept_ordinals: HashSet<i32> = distinct_ordinals.into_iter().take(keep_recent).collect();

        let to_delete: Vec<String> = handles
            .into_iter()
            .filter(|h| !kept_ordinals.contains(&h.turn_ordinal))
            .map(|h| h.ref_name)
            .collect();
        batch_delete_refs(worktree, &to_delete).await
    }

    /// Deletes all checkpoint refs for `conversation_id` at or above `min_ordinal`
    /// in a single `git update-ref --stdin` batch.
    pub async fn delete_refs_from_ordinal(
        &self,
        worktree: &Path,
        conversation_id: Uuid,
        min_ordinal: i32,
    ) -> Result<usize, CheckpointRefError> {
        let handles = self.list_checkpoints(worktree, conversation_id).await?;
        let to_delete: Vec<String> = handles
            .into_iter()
            .filter(|h| h.turn_ordinal >= min_ordinal)
            .map(|h| h.ref_name)
            .collect();
        batch_delete_refs(worktree, &to_delete).await
    }
}

async fn capture_inner(
    worktree: &Path,
    conversation_id: Uuid,
    turn_ordinal: i32,
    target_ref_name: &str,
    options: CaptureOptions,
    breaker: &CheckpointCircuitBreaker,
    now: Instant,
) -> Result<CaptureOutcome, CheckpointRefError> {
    let dirs = resolve_git_dirs(worktree, options.capture_budget).await?;
    let head_oid = try_rev_parse_head_fast(worktree, &dirs, options.capture_budget).await;

    let status_out = run_git(
        worktree,
        None,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        &[],
        options.capture_budget,
    )
    .await?;

    let excluded_paths = collect_excluded_paths(worktree, &status_out, options.max_file_bytes);
    let fingerprint =
        compute_workspace_fingerprint(worktree, head_oid.as_deref(), &status_out, &excluded_paths);

    // Fast-path `copyRefIfUnchanged`: reuse previous commit in <5ms if workspace state is identical.
    if let Some(cached) = breaker.lookup_unchanged(worktree, conversation_id, &fingerprint, now)
        && verify_commit_oid(worktree, &cached.commit_oid, options.capture_budget)
            .await
            .is_ok()
    {
        run_git(
            worktree,
            None,
            &["update-ref", target_ref_name, &cached.commit_oid],
            &[],
            options.capture_budget,
        )
        .await?;
        return Ok(CaptureOutcome::Reused {
            handle: CheckpointRefHandle {
                conversation_id,
                turn_ordinal,
                ref_name: target_ref_name.to_string(),
                commit_oid: cached.commit_oid,
                head_commit_oid: head_oid,
            },
            tree_oid: cached.tree_oid,
        });
    }

    // Stage into quarantine object dir so any timeout/error/cancellation leaves ZERO orphan objects.
    let quarantine = QuarantineDirGuard::new(&dirs.common_dir)?;
    let idx = quarantine.index_path();
    let q_obj = quarantine.objects_dir().to_string_lossy().into_owned();
    let alt_obj = dirs.objects_dir.to_string_lossy().into_owned();
    let q_env = [
        ("GIT_OBJECT_DIRECTORY", q_obj.as_str()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", alt_obj.as_str()),
    ];

    if let Some(ref head) = head_oid {
        run_git(
            worktree,
            Some(idx),
            &["read-tree", head],
            &q_env,
            options.capture_budget,
        )
        .await?;
    }

    let exclude_specs: Vec<String> = excluded_paths
        .iter()
        .map(|p| format!(":(literal,exclude){p}"))
        .collect();
    let mut add_args: Vec<&str> = Vec::with_capacity(4 + exclude_specs.len());
    add_args.extend(["add", "-A", "--", "."]);
    for spec in &exclude_specs {
        add_args.push(spec.as_str());
    }
    run_git(
        worktree,
        Some(idx),
        &add_args,
        &q_env,
        options.capture_budget,
    )
    .await?;

    let tree_out = run_git(
        worktree,
        Some(idx),
        &["write-tree"],
        &q_env,
        options.capture_budget,
    )
    .await?;
    let tree_oid = String::from_utf8_lossy(&tree_out).trim().to_string();

    let message = format!("dimo checkpoint {conversation_id} turn-{turn_ordinal}");
    let mut commit_args = vec!["commit-tree", tree_oid.as_str()];
    if let Some(ref head) = head_oid {
        commit_args.push("-p");
        commit_args.push(head.as_str());
    }
    commit_args.push("-m");
    commit_args.push(message.as_str());

    let commit_env = [
        ("GIT_OBJECT_DIRECTORY", q_obj.as_str()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", alt_obj.as_str()),
        ("GIT_AUTHOR_NAME", "Dimo Checkpoint"),
        ("GIT_AUTHOR_EMAIL", "checkpoint@dimo.local"),
        ("GIT_COMMITTER_NAME", "Dimo Checkpoint"),
        ("GIT_COMMITTER_EMAIL", "checkpoint@dimo.local"),
    ];
    let commit_out = run_git(
        worktree,
        Some(idx),
        &commit_args,
        &commit_env,
        options.capture_budget,
    )
    .await?;
    let commit_oid = String::from_utf8_lossy(&commit_out).trim().to_string();

    // Atomically hardlink-publish quarantine objects into `.git/objects/` BEFORE updating the ref.
    quarantine.publish_into(&dirs.objects_dir)?;

    run_git(
        worktree,
        None,
        &["update-ref", target_ref_name, &commit_oid],
        &[],
        options.capture_budget,
    )
    .await?;

    breaker.remember_checkpoint(
        worktree,
        conversation_id,
        fingerprint,
        commit_oid.clone(),
        tree_oid.clone(),
        now,
    );

    Ok(CaptureOutcome::Captured {
        handle: CheckpointRefHandle {
            conversation_id,
            turn_ordinal,
            ref_name: target_ref_name.to_string(),
            commit_oid,
            head_commit_oid: head_oid,
        },
        tree_oid,
    })
}
