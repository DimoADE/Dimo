//! Per-workspace circuit breaker and unchanged-worktree fast-path (`copyRefIfUnchanged`).
//!
//! - Tracks consecutive capture timeouts per workspace.
//! - After [`CIRCUIT_BREAKER_STRIKE_LIMIT`] (2) consecutive timeouts, enters a
//!   [`CIRCUIT_BREAKER_COOLDOWN`] (5-minute) cooldown during which captures return
//!   immediately with a non-blocking skipped status.
//! - Tracks the last captured `(HEAD, dirty-files digest)` fingerprint per
//!   `(workspace, conversation)` so identical states reuse the previous checkpoint
//!   commit via `git update-ref` in <5ms instead of re-indexing/hashing files.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Hard budget per checkpoint capture before aborting and dropping quarantine objects.
pub const DEFAULT_CAPTURE_BUDGET: Duration = Duration::from_secs(5);
/// Consecutive capture timeouts required to trip the per-workspace circuit breaker.
pub const CIRCUIT_BREAKER_STRIKE_LIMIT: u32 = 2;
/// Cooldown duration after tripping the circuit breaker.
pub const CIRCUIT_BREAKER_COOLDOWN: Duration = Duration::from_secs(300);

const MAX_TRACKED_WORKSPACES: usize = 256;
const MAX_TRACKED_FINGERPRINTS: usize = 512;
const INLINE_HASH_THRESHOLD_BYTES: u64 = 128 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkspaceFingerprint {
    pub(crate) head_oid: Option<String>,
    pub(crate) status_digest: [u8; 32],
}

#[derive(Debug, Clone)]
pub(crate) struct CachedCheckpointRef {
    pub(crate) fingerprint: WorkspaceFingerprint,
    pub(crate) commit_oid: String,
    pub(crate) tree_oid: String,
    pub(crate) last_used: Instant,
}

#[derive(Debug, Clone)]
struct WorkspaceCircuitState {
    consecutive_timeouts: u32,
    cooldown_until: Option<Instant>,
    last_touched: Instant,
}

#[derive(Debug, Default)]
struct BreakerInner {
    workspaces: HashMap<PathBuf, WorkspaceCircuitState>,
    fingerprints: HashMap<(PathBuf, Uuid), CachedCheckpointRef>,
}

/// Process-global circuit breaker + fingerprint cache shared by stateless [`super::CheckpointRef`].
#[derive(Debug)]
pub struct CheckpointCircuitBreaker {
    inner: Mutex<BreakerInner>,
    strike_limit: u32,
    cooldown: Duration,
}

static GLOBAL_CIRCUIT_BREAKER: LazyLock<CheckpointCircuitBreaker> =
    LazyLock::new(CheckpointCircuitBreaker::new);

impl Default for CheckpointCircuitBreaker {
    fn default() -> Self {
        Self::new()
    }
}

impl CheckpointCircuitBreaker {
    pub fn new() -> Self {
        Self::with_policy(CIRCUIT_BREAKER_STRIKE_LIMIT, CIRCUIT_BREAKER_COOLDOWN)
    }

    pub fn with_policy(strike_limit: u32, cooldown: Duration) -> Self {
        Self {
            inner: Mutex::new(BreakerInner::default()),
            strike_limit: strike_limit.max(1),
            cooldown,
        }
    }

    pub fn global() -> &'static Self {
        &GLOBAL_CIRCUIT_BREAKER
    }

    /// Returns `Some(remaining)` if `worktree` is currently in cooldown at `now`.
    pub fn cooldown_remaining(&self, worktree: &Path, now: Instant) -> Option<Duration> {
        let key = normalize_workspace_key(worktree);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.workspaces.get_mut(&key)?;
        if let Some(until) = state.cooldown_until {
            if now < until {
                return Some(until.saturating_duration_since(now));
            }
            // Cooldown expired: allow a fresh probe and reset strikes.
            state.cooldown_until = None;
            state.consecutive_timeouts = 0;
        }
        None
    }

    /// Records a capture timeout for `worktree`. Returns `(consecutive_timeouts, cooldown_activated)`.
    pub fn record_timeout(&self, worktree: &Path, now: Instant) -> (u32, bool) {
        let key = normalize_workspace_key(worktree);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        evict_if_needed(&mut guard.workspaces, MAX_TRACKED_WORKSPACES, |s| {
            s.last_touched
        });
        let entry = guard
            .workspaces
            .entry(key)
            .or_insert_with(|| WorkspaceCircuitState {
                consecutive_timeouts: 0,
                cooldown_until: None,
                last_touched: now,
            });
        entry.last_touched = now;
        entry.consecutive_timeouts = entry.consecutive_timeouts.saturating_add(1);
        let activated = if entry.consecutive_timeouts >= self.strike_limit {
            entry.cooldown_until = Some(now + self.cooldown);
            true
        } else {
            false
        };
        (entry.consecutive_timeouts, activated)
    }

    /// Resets timeout strikes after a successful capture or reuse.
    pub fn record_success(&self, worktree: &Path, now: Instant) {
        let key = normalize_workspace_key(worktree);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = guard.workspaces.get_mut(&key) {
            state.consecutive_timeouts = 0;
            state.cooldown_until = None;
            state.last_touched = now;
        }
    }

    /// Looks up a previously captured checkpoint whose `(HEAD, dirty-files digest)`
    /// matches `fingerprint` exactly.
    pub(crate) fn lookup_unchanged(
        &self,
        worktree: &Path,
        conversation_id: Uuid,
        fingerprint: &WorkspaceFingerprint,
        now: Instant,
    ) -> Option<CachedCheckpointRef> {
        let key = (normalize_workspace_key(worktree), conversation_id);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let cached = guard.fingerprints.get_mut(&key)?;
        if &cached.fingerprint == fingerprint {
            cached.last_used = now;
            return Some(cached.clone());
        }
        None
    }

    /// Stores the latest fingerprint and commit/tree OIDs for `(worktree, conversation_id)`.
    pub(crate) fn remember_checkpoint(
        &self,
        worktree: &Path,
        conversation_id: Uuid,
        fingerprint: WorkspaceFingerprint,
        commit_oid: String,
        tree_oid: String,
        now: Instant,
    ) {
        let key = (normalize_workspace_key(worktree), conversation_id);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        evict_if_needed(&mut guard.fingerprints, MAX_TRACKED_FINGERPRINTS, |c| {
            c.last_used
        });
        guard.fingerprints.insert(
            key,
            CachedCheckpointRef {
                fingerprint,
                commit_oid,
                tree_oid,
                last_used: now,
            },
        );
    }

    /// Invalidates cached fingerprint for a workspace (e.g., after a restore).
    pub(crate) fn invalidate_workspace(&self, worktree: &Path) {
        let key = normalize_workspace_key(worktree);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.fingerprints.retain(|(ws, _), _| ws != &key);
    }
}

/// Computes an exact, fast fingerprint of `(HEAD, git status --porcelain=v1 -z, dirty file state)`.
///
/// For clean workspaces this hashes zero files. For dirty/untracked files it hashes
/// either the file bytes (for files <= 128 KiB, immune to coarse filesystem mtime
/// granularity) or `(len, mtime)` for larger files, guaranteeing edits to already-dirty
/// files are never falsely treated as unchanged.
pub(crate) fn compute_workspace_fingerprint(
    worktree: &Path,
    head_oid: Option<&str>,
    status_porcelain_z: &[u8],
    excluded_paths: &[String],
) -> WorkspaceFingerprint {
    let mut hasher = Sha256::new();
    hasher.update(b"head:");
    if let Some(head) = head_oid {
        hasher.update(head.as_bytes());
    }
    hasher.update(b"\0status:");
    hasher.update(status_porcelain_z);
    hasher.update(b"\0excluded:");
    for ex in excluded_paths {
        hasher.update(ex.as_bytes());
        hasher.update(b"\0");
    }

    let excluded_set: std::collections::HashSet<&str> =
        excluded_paths.iter().map(String::as_str).collect();

    let mut tokens = status_porcelain_z.split(|b| *b == 0);
    while let Some(entry) = tokens.next() {
        if entry.len() < 4 {
            continue;
        }
        let x = entry[0];
        let y = entry[1];
        let rel = String::from_utf8_lossy(&entry[3..]).into_owned();
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            let _ = tokens.next();
        }
        let trimmed = rel.trim_end_matches('/');
        if trimmed.is_empty() || excluded_set.contains(trimmed) {
            continue;
        }
        hasher.update(b"file:");
        hasher.update(trimmed.as_bytes());
        hasher.update(b":");

        let full = worktree.join(trimmed);
        match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.is_file() => {
                hasher.update(meta.len().to_le_bytes());
                if meta.len() <= INLINE_HASH_THRESHOLD_BYTES {
                    if let Ok(bytes) = std::fs::read(&full) {
                        hasher.update(b"bytes:");
                        hasher.update(&bytes);
                    }
                } else if let Ok(modified) = meta.modified()
                    && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
                {
                    hasher.update(b"mtime:");
                    hasher.update(dur.as_nanos().to_le_bytes());
                }
            }
            Ok(meta) if meta.file_type().is_symlink() => {
                hasher.update(b"symlink:");
                if let Ok(target) = std::fs::read_link(&full) {
                    hasher.update(target.to_string_lossy().as_bytes());
                }
            }
            Ok(_) => {
                hasher.update(b"dir");
            }
            Err(_) => {
                hasher.update(b"missing");
            }
        }
        hasher.update(b"\0");
    }

    WorkspaceFingerprint {
        head_oid: head_oid.map(str::to_string),
        status_digest: hasher.finalize().into(),
    }
}

fn normalize_workspace_key(worktree: &Path) -> PathBuf {
    let raw = worktree.to_string_lossy().replace('\\', "/");
    let trimmed = raw.trim_end_matches('/');
    if cfg!(windows) {
        PathBuf::from(trimmed.to_ascii_lowercase())
    } else {
        PathBuf::from(trimmed)
    }
}

fn evict_if_needed<K, V, F>(map: &mut HashMap<K, V>, max_entries: usize, timestamp_fn: F)
where
    K: Eq + std::hash::Hash + Clone,
    F: Fn(&V) -> Instant,
{
    if map.len() < max_entries {
        return;
    }
    if let Some(oldest_key) = map
        .iter()
        .min_by_key(|(_, value)| timestamp_fn(value))
        .map(|(key, _)| key.clone())
    {
        map.remove(&oldest_key);
    }
}
