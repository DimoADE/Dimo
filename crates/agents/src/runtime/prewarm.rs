//! High-frequency agent prewarm standby pool.
//!
//! Keeps at most 1 pre-initialized warm standby connection per actively used
//! lightweight/native engine (capped globally across all engines), strictly
//! isolated by `(agent_id, provider_instance_id, auth_env_fingerprint,
//! canonical_cwd)`.
//!
//! ## Architectural Invariants
//! 1. **Antigravity Zero Auto-Prewarm Iron Law**: Antigravity (`antigravity`,
//!    `antigravity_acp`, `agy`, `agy_acp`, `agy_acp_server`, `gemini`,
//!    `google_antigravity`, and prefixed variants) and any heavy PyInstaller or
//!    explicitly opted-out engine are NEVER prewarmed. Attempting to prewarm an
//!    ineligible engine is a guaranteed no-op with 0 spawned slots.
//! 2. **Demand-Driven Only**: Standby slots are replenished asynchronously ONLY
//!    after real usage of an eligible engine — never on cold boot when the user
//!    is not using that engine.
//! 3. **Strict Isolation**: A standby connection is ONLY claimed when the full
//!    `(agent_id, provider_instance_id, auth_env_fingerprint, canonical_cwd)`
//!    key matches exactly, preventing cross-account, cross-auth, or
//!    cross-workspace leakage.
//! 4. **Job Object Supervision & Zero Leaks**: Every standby process is spawned
//!    through `AgentConnectionManager::register_connection` (running inside the
//!    managed `ProcessTreeJob`) and is cleanly terminated on TTL expiry,
//!    pressure eviction, config invalidation, slot replacement, or shutdown.

use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use chrono::Utc;
use sha2::{Digest, Sha256};
use tokio::sync::OwnedSemaphorePermit;
use uuid::Uuid;

use super::{
    ConnectAgentInput,
    connections::CONVERSATION_ID_ENV,
    types::{ColdSpawnSemaphores, RuntimeConnectionLaunch},
};
use crate::{
    AgentAutoApproveMode, AgentConnectionId, AgentConnectionLaunch, AgentConnectionManager,
    AgentError, AgentKind, AgentResult,
    state::{AgentConnectionSnapshot, AgentConnectionStatus},
};

/// Hard per-engine standby slot cap (`<= 1` warm standby per engine).
pub const PREWARM_MAX_SLOTS_PER_ENGINE: usize = 1;

/// Default bounded global standby slot cap across all engines.
pub const PREWARM_DEFAULT_MAX_TOTAL_SLOTS: usize = 3;

/// Hard upper bound for `DIMO_AGENT_PREWARM_MAX_SLOTS` to keep RAM bounded.
pub const PREWARM_HARD_MAX_TOTAL_SLOTS: usize = 6;

/// Environment variable overriding total standby slot cap (`0` disables prewarm).
pub const PREWARM_MAX_SLOTS_ENV: &str = "DIMO_AGENT_PREWARM_MAX_SLOTS";

/// Environment variable disabling prewarm globally when set to `1`/`true`.
pub const PREWARM_DISABLED_ENV: &str = "DIMO_PREWARM_DISABLED";

/// Comma-separated agent IDs explicitly excluded from prewarm.
pub const PREWARM_DENYLIST_ENV: &str = "DIMO_PREWARM_DENYLIST";

/// Per-launch opt-out environment keys respected in `ConnectAgentInput::env`.
pub const PREWARM_LAUNCH_OPT_OUT_ENV: &str = "DIMO_DISABLE_PREWARM";

/// Default standby slot idle TTL under normal load (15 minutes).
pub const PREWARM_DEFAULT_IDLE_TTL_SECS: u64 = 15 * 60;

/// Tightened standby slot idle TTL under elevated pressure (5 minutes).
pub const PREWARM_ELEVATED_IDLE_TTL_SECS: u64 = 5 * 60;

/// Tightened standby slot idle TTL under high pressure (2 minutes).
pub const PREWARM_PRESSURE_IDLE_TTL_SECS: u64 = 2 * 60;

/// Minimum cooldown between replenishment attempts for the same engine.
pub const PREWARM_DEFAULT_REPLENISH_COOLDOWN: Duration = Duration::from_secs(5);

const PROVIDER_INSTANCE_ID_ENV: &str = "DIMO_PROVIDER_INSTANCE_ID";

/// Normalizes an agent identifier for prewarm eligibility and per-engine bucket
/// accounting (`builtin:` / `profile:` stripped, lowercase ASCII, `-`/` ` -> `_`).
pub fn canonical_prewarm_engine_id(agent_id: &str) -> String {
    let trimmed = agent_id.trim();
    let unprefixed = trimmed
        .strip_prefix("builtin:")
        .or_else(|| trimmed.strip_prefix("profile:"))
        .unwrap_or(trimmed);
    if let Some(kind) = AgentKind::from_lenient(unprefixed) {
        return kind.as_str().to_string();
    }
    unprefixed
        .chars()
        .map(|ch| {
            if ch == '-' || ch == ' ' {
                '_'
            } else {
                ch.to_ascii_lowercase()
            }
        })
        .collect()
}

/// Returns `true` when `agent_id` is eligible for warm standby prewarming.
///
/// **IRON LAW**: Antigravity (`antigravity`, `antigravity_acp`, `agy`,
/// `agy_acp`, `agy_acp_server`, `gemini`, `google_antigravity`, and prefixed
/// variants) and any heavy PyInstaller bundle are strictly rejected.
pub fn is_prewarm_eligible(agent_id: &str) -> bool {
    let trimmed = agent_id.trim();
    if trimmed.is_empty() {
        return false;
    }
    let unprefixed = trimmed
        .strip_prefix("builtin:")
        .or_else(|| trimmed.strip_prefix("profile:"))
        .unwrap_or(trimmed)
        .trim();
    if unprefixed.is_empty() {
        return false;
    }

    if AgentKind::from_lenient(unprefixed) == Some(AgentKind::Antigravity) {
        return false;
    }

    let normalized: String = unprefixed
        .chars()
        .map(|ch| {
            if ch == '-' || ch == ' ' || ch == ':' {
                '_'
            } else {
                ch.to_ascii_lowercase()
            }
        })
        .collect();

    if normalized.contains("antigravity")
        || normalized.contains("pyinstaller")
        || normalized == "agy"
        || normalized.starts_with("agy_")
        || normalized.ends_with("_agy")
        || normalized.contains("_agy_")
        || normalized == "gemini"
        || normalized.starts_with("gemini_")
    {
        return false;
    }

    true
}

fn env_flag_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Eligibility check incorporating launch-env opt-out and optional process-level
/// denylist overrides (`DIMO_PREWARM_DISABLED`, `DIMO_PREWARM_DENYLIST`).
pub fn is_prewarm_eligible_for_launch(agent_id: &str, env: &HashMap<String, String>) -> bool {
    if !is_prewarm_eligible(agent_id) {
        return false;
    }
    if env
        .get(PREWARM_LAUNCH_OPT_OUT_ENV)
        .or_else(|| env.get("DIMO_PREWARM_OPT_OUT"))
        .is_some_and(|raw| env_flag_truthy(raw))
    {
        return false;
    }
    if std::env::var(PREWARM_DISABLED_ENV)
        .ok()
        .is_some_and(|raw| env_flag_truthy(&raw))
    {
        return false;
    }
    if let Ok(denylist) = std::env::var(PREWARM_DENYLIST_ENV) {
        let target = canonical_prewarm_engine_id(agent_id);
        let denied = denylist
            .split(',')
            .map(canonical_prewarm_engine_id)
            .filter(|entry| !entry.is_empty())
            .any(|entry| entry == target);
        if denied {
            return false;
        }
    }
    true
}

/// Strict isolation key for a warm standby connection.
///
/// A standby slot is only handed off when all four dimensions match identically:
/// `(agent_id, provider_instance_id, auth_env_fingerprint, canonical_cwd)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrewarmSlotKey {
    pub agent_id: String,
    pub provider_instance_id: Option<String>,
    pub auth_env_fingerprint: String,
    pub canonical_cwd: PathBuf,
}

impl PrewarmSlotKey {
    /// Derives a deterministic isolation key from a connection launch request.
    ///
    /// `DIMO_CONVERSATION_ID` is intentionally excluded from the fingerprint so
    /// a standby connection prepared ahead of time matches the next session
    /// opened with the exact same engine, provider instance, credentials/env,
    /// launch lock, auto-approve mode, additional directories, and workspace cwd.
    pub fn from_connect_input(input: &ConnectAgentInput) -> Self {
        let agent_id = canonical_prewarm_engine_id(input.agent_id.as_str());
        let provider_instance_id = input
            .env
            .get(PROVIDER_INSTANCE_ID_ENV)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let canonical_cwd = canonicalize_cwd(&input.working_dir);
        let auth_env_fingerprint =
            compute_auth_env_fingerprint(input, provider_instance_id.as_deref());

        Self {
            agent_id,
            provider_instance_id,
            auth_env_fingerprint,
            canonical_cwd,
        }
    }

    /// Engine bucket used to enforce `<= 1` standby slot per engine.
    pub fn engine_bucket(&self) -> &str {
        &self.agent_id
    }
}

fn canonicalize_cwd(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    workspace_utils::path::normalize_windows_extended_path_prefix(resolved)
}

fn feed_lp(hasher: &mut Sha256, tag: &str, value: &str) {
    hasher.update(tag.as_bytes());
    hasher.update(b":");
    hasher.update((value.len() as u64).to_le_bytes());
    hasher.update(value.as_bytes());
    hasher.update([0xff]);
}

fn auto_approve_mode_tag(mode: AgentAutoApproveMode) -> &'static str {
    match mode {
        AgentAutoApproveMode::Off => "off",
        AgentAutoApproveMode::AllowAlways => "allow_always",
        AgentAutoApproveMode::Yolo => "yolo",
    }
}

fn compute_auth_env_fingerprint(
    input: &ConnectAgentInput,
    provider_instance_id: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"dimo-agent-prewarm-key-v1\0");
    feed_lp(&mut hasher, "raw_agent", input.agent_id.as_str());
    feed_lp(
        &mut hasher,
        "provider_instance",
        provider_instance_id.unwrap_or(""),
    );
    feed_lp(
        &mut hasher,
        "auto_approve",
        auto_approve_mode_tag(input.auto_approve_mode),
    );

    // Launch lock identity (program, args, versions, locked env).
    feed_lp(
        &mut hasher,
        "lock_agent",
        input.launch_lock.agent_id.as_str(),
    );
    let lock_program = input
        .launch_lock
        .absolute_acp_program
        .to_string_lossy()
        .into_owned();
    feed_lp(&mut hasher, "lock_prog", &lock_program);
    feed_lp(
        &mut hasher,
        "lock_rt_ver",
        &input.launch_lock.runtime_version,
    );
    feed_lp(&mut hasher, "lock_acp_ver", &input.launch_lock.acp_version);
    for arg in &input.launch_lock.args {
        feed_lp(&mut hasher, "lock_arg", arg);
    }
    for (k, v) in &input.launch_lock.env {
        feed_lp(&mut hasher, "lock_env_k", k);
        feed_lp(&mut hasher, "lock_env_v", v);
    }

    // Additional directories (canonicalized and sorted).
    let mut extra_dirs: Vec<String> = input
        .additional_directories
        .iter()
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| canonicalize_cwd(path).to_string_lossy().into_owned())
        .collect();
    extra_dirs.sort();
    extra_dirs.dedup();
    for dir in extra_dirs {
        feed_lp(&mut hasher, "add_dir", &dir);
    }

    // Launch environment (sorted, excluding per-session DIMO_CONVERSATION_ID).
    let mut env_entries: Vec<(&String, &String)> = input
        .env
        .iter()
        .filter(|(k, _)| k.as_str() != CONVERSATION_ID_ENV)
        .collect();
    env_entries.sort_by(|(a, _), (b, _)| a.cmp(b));
    for (k, v) in env_entries {
        feed_lp(&mut hasher, "env_k", k);
        feed_lp(&mut hasher, "env_v", v);
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Configuration for [`AgentPrewarmPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrewarmPoolConfig {
    /// Maximum warm standby slots globally across all engines (default 3, 0 disables).
    pub max_total_slots: usize,
    /// Minimum interval between replenishment attempts for the same engine.
    pub replenish_cooldown: Duration,
}

impl Default for PrewarmPoolConfig {
    fn default() -> Self {
        Self {
            max_total_slots: PREWARM_DEFAULT_MAX_TOTAL_SLOTS,
            replenish_cooldown: PREWARM_DEFAULT_REPLENISH_COOLDOWN,
        }
    }
}

impl PrewarmPoolConfig {
    pub fn from_env() -> Self {
        let max_total_slots = match std::env::var(PREWARM_MAX_SLOTS_ENV) {
            Ok(raw) => raw
                .trim()
                .parse::<usize>()
                .unwrap_or(PREWARM_DEFAULT_MAX_TOTAL_SLOTS)
                .min(PREWARM_HARD_MAX_TOTAL_SLOTS),
            Err(_) => PREWARM_DEFAULT_MAX_TOTAL_SLOTS,
        };
        Self {
            max_total_slots,
            ..Self::default()
        }
    }
}

/// Operational counters exposed for observability and unit tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrewarmPoolMetrics {
    pub hits: u64,
    pub misses: u64,
    pub replenishments_started: u64,
    pub replenishments_succeeded: u64,
    pub replenishments_failed: u64,
    pub evictions_ttl: u64,
    pub evictions_pressure: u64,
    pub evictions_replaced: u64,
    pub evictions_invalidated: u64,
    pub rejected_ineligible: u64,
}

/// A warm, initialized connection held on standby until claimed or evicted.
#[derive(Debug, Clone)]
pub(super) struct StandbySlot {
    pub(super) key: PrewarmSlotKey,
    pub(super) connection_id: AgentConnectionId,
    pub(super) snapshot: AgentConnectionSnapshot,
    pub(super) launch: RuntimeConnectionLaunch,
    pub(super) created_at: Instant,
    pub(super) last_touched_at: Instant,
}

#[derive(Debug, Default)]
struct PrewarmPoolState {
    /// Strictly `<= 1` standby slot per engine bucket (`key.engine_bucket()`).
    slots_by_engine: HashMap<String, StandbySlot>,
    /// Secondary lookup from connection ID back to its engine bucket.
    engine_by_connection: HashMap<AgentConnectionId, String>,
    /// At most 1 in-flight replenishment task per engine bucket, paired with its target CWD.
    in_flight_by_engine: HashMap<String, (PathBuf, tokio::task::JoinHandle<()>)>,
    /// Per-engine last replenish attempt timestamp for cooldown gating.
    last_replenish_at: HashMap<String, Instant>,
    /// Set to `true` on shutdown so racing replenishments self-terminate cleanly.
    shutting_down: bool,
    metrics: PrewarmPoolMetrics,
}

#[derive(Debug)]
struct InsertSlotOutcome {
    accepted: bool,
    displaced_connections: Vec<AgentConnectionId>,
}

/// Bounded, strictly isolated standby pool for high-frequency lightweight/native
/// agent engines.
#[derive(Debug)]
pub struct AgentPrewarmPool {
    config: PrewarmPoolConfig,
    state: Mutex<PrewarmPoolState>,
}

impl Default for AgentPrewarmPool {
    fn default() -> Self {
        Self::new(PrewarmPoolConfig::default())
    }
}

impl Drop for AgentPrewarmPool {
    fn drop(&mut self) {
        self.abort_and_clear_on_exit();
    }
}

impl AgentPrewarmPool {
    pub fn new(config: PrewarmPoolConfig) -> Self {
        Self {
            config: PrewarmPoolConfig {
                max_total_slots: config.max_total_slots.min(PREWARM_HARD_MAX_TOTAL_SLOTS),
                replenish_cooldown: config.replenish_cooldown,
            },
            state: Mutex::new(PrewarmPoolState::default()),
        }
    }

    pub fn from_env() -> Self {
        Self::new(PrewarmPoolConfig::from_env())
    }

    pub fn config(&self) -> PrewarmPoolConfig {
        self.config
    }

    pub fn metrics(&self) -> PrewarmPoolMetrics {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).metrics
    }

    pub fn slot_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slots_by_engine
            .len()
    }

    pub fn slot_count_for_engine(&self, agent_id: &str) -> usize {
        let bucket = canonical_prewarm_engine_id(agent_id);
        usize::from(
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .slots_by_engine
                .contains_key(&bucket),
        )
    }

    pub fn contains_connection(&self, connection_id: AgentConnectionId) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .engine_by_connection
            .contains_key(&connection_id)
    }

    pub fn connection_ids(&self) -> HashSet<AgentConnectionId> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .engine_by_connection
            .keys()
            .copied()
            .collect()
    }

    /// Attempts to claim a standby slot matching `key` identically.
    ///
    /// On key mismatch (different `provider_instance_id`, `auth_env_fingerprint`,
    /// or `canonical_cwd`), the existing slot is left untouched and `None` is
    /// returned so a standby process is NEVER handed to the wrong context.
    pub(super) fn claim(&self, key: &PrewarmSlotKey) -> Option<StandbySlot> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let bucket = key.engine_bucket();
        let exact_match = state
            .slots_by_engine
            .get(bucket)
            .is_some_and(|slot| slot.key == *key);
        if !exact_match {
            state.metrics.misses = state.metrics.misses.saturating_add(1);
            return None;
        }
        let slot = state.slots_by_engine.remove(bucket)?;
        state.engine_by_connection.remove(&slot.connection_id);
        state.metrics.hits = state.metrics.hits.saturating_add(1);
        Some(slot)
    }

    /// Removes a standby slot if its underlying connection exited unexpectedly.
    pub(super) fn remove_dead_connection(&self, connection_id: AgentConnectionId) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(bucket) = state.engine_by_connection.remove(&connection_id) else {
            return false;
        };
        if state
            .slots_by_engine
            .get(&bucket)
            .is_some_and(|slot| slot.connection_id == connection_id)
        {
            state.slots_by_engine.remove(&bucket);
        }
        true
    }

    fn insert_ready_slot(&self, slot: StandbySlot) -> InsertSlotOutcome {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutting_down || self.config.max_total_slots == 0 {
            return InsertSlotOutcome {
                accepted: false,
                displaced_connections: vec![slot.connection_id],
            };
        }

        let mut displaced = Vec::new();
        let bucket = slot.key.engine_bucket().to_string();

        // Enforce <= 1 standby slot per engine bucket.
        if let Some(previous) = state.slots_by_engine.remove(&bucket) {
            state.engine_by_connection.remove(&previous.connection_id);
            state.metrics.evictions_replaced = state.metrics.evictions_replaced.saturating_add(1);
            displaced.push(previous.connection_id);
        }

        // Enforce bounded global standby cap via LRU eviction.
        while state.slots_by_engine.len() >= self.config.max_total_slots {
            let Some(lru_bucket) = state
                .slots_by_engine
                .iter()
                .min_by_key(|(_, entry)| (entry.last_touched_at, entry.created_at))
                .map(|(engine, _)| engine.clone())
            else {
                break;
            };
            if let Some(evicted) = state.slots_by_engine.remove(&lru_bucket) {
                state.engine_by_connection.remove(&evicted.connection_id);
                state.metrics.evictions_pressure =
                    state.metrics.evictions_pressure.saturating_add(1);
                displaced.push(evicted.connection_id);
            }
        }

        state
            .engine_by_connection
            .insert(slot.connection_id, bucket.clone());
        state.slots_by_engine.insert(bucket, slot);

        InsertSlotOutcome {
            accepted: true,
            displaced_connections: displaced,
        }
    }

    /// Directly prewarms (and awaits readiness of) at most 1 standby slot for
    /// `input`. Returns `Ok(true)` if a warm slot is now available for the key,
    /// or `Ok(false)` if rejected as ineligible (e.g. Antigravity), disabled, or
    /// already warm.
    pub(super) async fn prewarm_slot(
        self: &Arc<Self>,
        connection_manager: &Arc<AgentConnectionManager>,
        cold_spawn_permit: Option<OwnedSemaphorePermit>,
        input: ConnectAgentInput,
    ) -> AgentResult<bool> {
        if !is_prewarm_eligible_for_launch(input.agent_id.as_str(), &input.env) {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.metrics.rejected_ineligible = state.metrics.rejected_ineligible.saturating_add(1);
            return Ok(false);
        }

        if self.config.max_total_slots == 0 {
            return Ok(false);
        }

        let sanitized_input = sanitize_standby_input(input);
        let key = PrewarmSlotKey::from_connect_input(&sanitized_input);

        {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.shutting_down {
                return Ok(false);
            }
            if state
                .slots_by_engine
                .get(key.engine_bucket())
                .is_some_and(|slot| slot.key == key)
            {
                return Ok(true);
            }
        }

        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.metrics.replenishments_started =
                state.metrics.replenishments_started.saturating_add(1);
        }

        let _permit = cold_spawn_permit;
        let now = Utc::now();
        let connection_id = AgentConnectionId::new();
        let snapshot = AgentConnectionSnapshot {
            id: connection_id,
            agent_id: sanitized_input.agent_id.clone(),
            workspace_id: sanitized_input.workspace_id,
            status: AgentConnectionStatus::Ready,
            working_dir: sanitized_input.working_dir.display().to_string(),
            status_message: None,
            created_at: now,
            updated_at: now,
        };
        let launch = RuntimeConnectionLaunch {
            launch_lock: sanitized_input.launch_lock.clone(),
            auto_approve_mode: sanitized_input.auto_approve_mode,
            env: sanitized_input.env.clone(),
        };

        let (_registered, ready_rx) = connection_manager
            .register_connection(AgentConnectionLaunch {
                connection_id,
                agent_id: sanitized_input.agent_id,
                launch_lock: sanitized_input.launch_lock,
                workspace_id: sanitized_input.workspace_id,
                working_dir: sanitized_input.working_dir,
                additional_directories: sanitized_input.additional_directories,
                auto_approve_mode: sanitized_input.auto_approve_mode,
                env: sanitized_input.env,
            })
            .await;

        match ready_rx.await {
            Ok(Ok(())) => {}
            other => {
                let error = match other {
                    Ok(Err(error)) => error,
                    _ => AgentError::Runtime(
                        "prewarm standby connection failed before it became ready".to_string(),
                    ),
                };
                let _ = connection_manager.disconnect(connection_id).await;
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.metrics.replenishments_failed =
                    state.metrics.replenishments_failed.saturating_add(1);
                return Err(error);
            }
        }

        let instant_now = Instant::now();
        let outcome = self.insert_ready_slot(StandbySlot {
            key,
            connection_id,
            snapshot,
            launch,
            created_at: instant_now,
            last_touched_at: instant_now,
        });

        for evicted_id in outcome.displaced_connections {
            let _ = connection_manager.disconnect(evicted_id).await;
        }

        if outcome.accepted {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.metrics.replenishments_succeeded =
                state.metrics.replenishments_succeeded.saturating_add(1);
        }
        Ok(outcome.accepted)
    }

    /// Asynchronously replenishes at most 1 standby slot for `input`'s engine
    /// after real session usage.
    ///
    /// Strictly demand-driven and guaranteed to be a no-op for Antigravity or
    /// any other ineligible engine.
    pub(super) fn schedule_replenish(
        self: &Arc<Self>,
        connection_manager: Arc<AgentConnectionManager>,
        cold_spawn_semaphores: ColdSpawnSemaphores,
        driver_enabled: bool,
        input: ConnectAgentInput,
    ) -> bool {
        if !is_prewarm_eligible_for_launch(input.agent_id.as_str(), &input.env) {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.metrics.rejected_ineligible = state.metrics.rejected_ineligible.saturating_add(1);
            return false;
        }
        if self.config.max_total_slots == 0 {
            return false;
        }

        let sanitized = sanitize_standby_input(input);
        let key = PrewarmSlotKey::from_connect_input(&sanitized);
        let bucket = key.engine_bucket().to_string();

        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return false;
        };

        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutting_down {
            return false;
        }
        if state
            .slots_by_engine
            .get(&bucket)
            .is_some_and(|slot| slot.key == key)
        {
            return false;
        }
        if state
            .in_flight_by_engine
            .get(&bucket)
            .is_some_and(|(_, task)| !task.is_finished())
        {
            return false;
        }
        let now = Instant::now();
        if state.last_replenish_at.get(&bucket).is_some_and(|last| {
            now.saturating_duration_since(*last) < self.config.replenish_cooldown
        }) {
            return false;
        }
        state.last_replenish_at.insert(bucket.clone(), now);

        let pool = Arc::clone(self);
        let bucket_for_task = bucket.clone();
        let target_cwd = key.canonical_cwd.clone();
        let task = handle.spawn(async move {
            let permit = if driver_enabled {
                let semaphore = {
                    let mut semaphores = cold_spawn_semaphores.lock().await;
                    Arc::clone(
                        semaphores
                            .entry(bucket_for_task.clone())
                            .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(2))),
                    )
                };
                semaphore.acquire_owned().await.ok()
            } else {
                None
            };

            if let Err(error) = pool
                .prewarm_slot(&connection_manager, permit, sanitized)
                .await
            {
                tracing::debug!(
                    engine = %bucket_for_task,
                    error = %error,
                    "background agent prewarm standby replenishment did not complete"
                );
            }

            let mut guard = pool.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard
                .in_flight_by_engine
                .get(&bucket_for_task)
                .is_some_and(|(_, task)| task.is_finished())
            {
                guard.in_flight_by_engine.remove(&bucket_for_task);
            }
        });
        state.in_flight_by_engine.insert(bucket, (target_cwd, task));
        true
    }

    /// Invalidates and terminates any standby slot or in-flight replenish for
    /// `agent_id` (e.g. after API key / provider / model settings changed).
    pub async fn invalidate_agent(
        &self,
        connection_manager: &AgentConnectionManager,
        agent_id: &str,
    ) -> usize {
        let bucket = canonical_prewarm_engine_id(agent_id);
        let evicted = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, task)) = state.in_flight_by_engine.remove(&bucket) {
                task.abort();
            }
            state.last_replenish_at.remove(&bucket);
            state.slots_by_engine.remove(&bucket).inspect(|slot| {
                state.engine_by_connection.remove(&slot.connection_id);
                state.metrics.evictions_invalidated =
                    state.metrics.evictions_invalidated.saturating_add(1);
            })
        };
        let Some(slot) = evicted else {
            return 0;
        };
        let _ = connection_manager.disconnect(slot.connection_id).await;
        1
    }

    /// Immediately evicts and terminates any parked standby slot (and aborts any
    /// in-flight replenish) whose working directory equals or lives inside `dir`,
    /// releasing OS CWD handles on Windows before a worktree/directory is deleted.
    pub async fn invalidate_working_dir(
        &self,
        connection_manager: &AgentConnectionManager,
        dir: &Path,
    ) -> usize {
        let target_dir = canonicalize_cwd(dir);
        let to_disconnect: Vec<AgentConnectionId> = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let matching_in_flight: Vec<String> = state
                .in_flight_by_engine
                .iter()
                .filter(|(_, (cwd, _))| working_dir_matches_or_is_descendant(cwd, &target_dir))
                .map(|(bucket, _)| bucket.clone())
                .collect();
            for bucket in matching_in_flight {
                if let Some((_, task)) = state.in_flight_by_engine.remove(&bucket) {
                    task.abort();
                }
                state.last_replenish_at.remove(&bucket);
            }

            let matching_buckets: Vec<String> = state
                .slots_by_engine
                .iter()
                .filter(|(_, slot)| {
                    working_dir_matches_or_is_descendant(&slot.key.canonical_cwd, &target_dir)
                })
                .map(|(bucket, _)| bucket.clone())
                .collect();

            let mut disconnected = Vec::with_capacity(matching_buckets.len());
            for bucket in matching_buckets {
                state.last_replenish_at.remove(&bucket);
                if let Some(slot) = state.slots_by_engine.remove(&bucket) {
                    state.engine_by_connection.remove(&slot.connection_id);
                    state.metrics.evictions_invalidated =
                        state.metrics.evictions_invalidated.saturating_add(1);
                    disconnected.push(slot.connection_id);
                }
            }
            disconnected
        };

        let count = to_disconnect.len();
        for connection_id in to_disconnect {
            let _ = connection_manager.disconnect(connection_id).await;
        }
        count
    }

    /// Sweeps expired or dead standby slots and trims excess slots under pressure.
    pub async fn sweep_expired(
        &self,
        connection_manager: &AgentConnectionManager,
        standby_ttl: Duration,
        max_slots_allowed: usize,
    ) -> usize {
        let effective_cap = max_slots_allowed.min(self.config.max_total_slots);
        let snapshot_entries: Vec<(String, AgentConnectionId, Instant, Instant)> = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .slots_by_engine
                .iter()
                .map(|(bucket, slot)| {
                    (
                        bucket.clone(),
                        slot.connection_id,
                        slot.last_touched_at,
                        slot.created_at,
                    )
                })
                .collect()
        };

        let mut to_disconnect: Vec<AgentConnectionId> = Vec::new();
        let mut dead_or_expired_buckets: Vec<(String, AgentConnectionId, bool)> = Vec::new();
        for (bucket, connection_id, last_touched_at, _) in &snapshot_entries {
            let alive = connection_manager.has_connection(*connection_id).await;
            let expired = last_touched_at.elapsed() >= standby_ttl;
            if !alive || expired {
                dead_or_expired_buckets.push((bucket.clone(), *connection_id, expired));
            }
        }

        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for (bucket, connection_id, expired) in dead_or_expired_buckets {
                if state
                    .slots_by_engine
                    .get(&bucket)
                    .is_some_and(|slot| slot.connection_id == connection_id)
                {
                    state.slots_by_engine.remove(&bucket);
                    state.engine_by_connection.remove(&connection_id);
                    if expired {
                        state.metrics.evictions_ttl = state.metrics.evictions_ttl.saturating_add(1);
                    }
                    to_disconnect.push(connection_id);
                }
            }

            while state.slots_by_engine.len() > effective_cap {
                let Some(lru_bucket) = state
                    .slots_by_engine
                    .iter()
                    .min_by_key(|(_, entry)| (entry.last_touched_at, entry.created_at))
                    .map(|(engine, _)| engine.clone())
                else {
                    break;
                };
                if let Some(evicted) = state.slots_by_engine.remove(&lru_bucket) {
                    state.engine_by_connection.remove(&evicted.connection_id);
                    state.metrics.evictions_pressure =
                        state.metrics.evictions_pressure.saturating_add(1);
                    to_disconnect.push(evicted.connection_id);
                }
            }
        }

        let evicted_count = to_disconnect.len();
        for connection_id in to_disconnect {
            let _ = connection_manager.disconnect(connection_id).await;
        }
        evicted_count
    }

    /// Cleanly terminates all standby slots and cancels in-flight replenishments.
    pub async fn shutdown(&self, connection_manager: &AgentConnectionManager) -> usize {
        let connection_ids = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.shutting_down = true;
            for (_, (_, task)) in state.in_flight_by_engine.drain() {
                task.abort();
            }
            let ids: Vec<AgentConnectionId> = state
                .slots_by_engine
                .drain()
                .map(|(_, slot)| slot.connection_id)
                .collect();
            state.engine_by_connection.clear();
            ids
        };

        let count = connection_ids.len();
        for connection_id in connection_ids {
            let _ = connection_manager.disconnect(connection_id).await;
        }
        count
    }

    /// Synchronous shutdown hook invoked during process exit before
    /// `AgentConnectionManager::kill_all_processes_on_exit` terminates every
    /// managed Job Object.
    pub fn abort_and_clear_on_exit(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.shutting_down = true;
        for (_, (_, task)) in state.in_flight_by_engine.drain() {
            task.abort();
        }
        state.slots_by_engine.clear();
        state.engine_by_connection.clear();
    }

    #[cfg(test)]
    pub(crate) fn set_slot_age_for_test(&self, agent_id: &str, age: Duration) {
        let bucket = canonical_prewarm_engine_id(agent_id);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = state.slots_by_engine.get_mut(&bucket) {
            let backdated = Instant::now() - age;
            slot.created_at = backdated;
            slot.last_touched_at = backdated;
        }
    }
}

fn working_dir_matches_or_is_descendant(candidate: &Path, target_dir: &Path) -> bool {
    let norm_cand = workspace_utils::path::normalize_windows_extended_path_prefix(candidate);
    let norm_target = workspace_utils::path::normalize_windows_extended_path_prefix(target_dir);
    #[cfg(windows)]
    {
        let cand_str = norm_cand
            .to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase();
        let target_str = norm_target
            .to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase();
        if target_str.is_empty() {
            return false;
        }
        cand_str == target_str
            || cand_str
                .strip_prefix(&target_str)
                .is_some_and(|rest| rest.starts_with('/'))
    }
    #[cfg(not(windows))]
    {
        norm_cand == norm_target || norm_cand.starts_with(&norm_target)
    }
}

fn sanitize_standby_input(mut input: ConnectAgentInput) -> ConnectAgentInput {
    input.env.remove(CONVERSATION_ID_ENV);
    input.workspace_id = Uuid::nil();
    input
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{AgentId, SessionLaunchLock, manager::manager_event_channel};

    fn test_connect_input(
        agent_id: &str,
        working_dir: PathBuf,
        env: HashMap<String, String>,
    ) -> ConnectAgentInput {
        let parsed = AgentId::parse(agent_id).expect("valid agent id");
        ConnectAgentInput {
            agent_id: parsed.clone(),
            launch_lock: SessionLaunchLock {
                agent_id: parsed,
                absolute_acp_program: PathBuf::from("/managed/test-acp"),
                args: vec!["--acp".into()],
                env: BTreeMap::new(),
                runtime_version: "1.0.0".into(),
                acp_version: "1.0.0".into(),
            },
            workspace_id: Uuid::new_v4(),
            working_dir,
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env,
        }
    }

    #[test]
    fn is_prewarm_eligible_strictly_rejects_antigravity_and_heavy_engines() {
        for forbidden in [
            "antigravity",
            "ANTIGRAVITY",
            "antigravity_acp",
            "antigravity-acp",
            "builtin:antigravity",
            "profile:antigravity",
            "agy",
            "agy_acp",
            "agy-acp",
            "agy_acp_server",
            "gemini",
            "gemini_cli",
            "google_antigravity",
            "google-antigravity",
            "heavy-pyinstaller-agent",
            "",
            "   ",
        ] {
            assert!(
                !is_prewarm_eligible(forbidden),
                "IRON LAW violated: `{forbidden}` MUST be rejected from prewarm"
            );
        }

        for allowed in [
            "claude_code",
            "builtin:claude-code",
            "codex",
            "muse_code",
            "opencode",
            "pi",
            "cursor",
            "grok",
            "cline",
            "kimi_code",
        ] {
            assert!(
                is_prewarm_eligible(allowed),
                "expected lightweight engine `{allowed}` to be prewarm-eligible"
            );
        }
    }

    #[tokio::test]
    async fn prewarming_antigravity_is_strictly_rejected_with_zero_spawned_slots() {
        let (event_tx, _event_rx) = manager_event_channel();
        let manager = Arc::new(AgentConnectionManager::new_with_driver(event_tx, false));
        let pool = Arc::new(AgentPrewarmPool::new(PrewarmPoolConfig::default()));

        for forbidden_id in ["antigravity", "antigravity_acp", "agy_acp", "gemini"] {
            let input = test_connect_input(forbidden_id, std::env::temp_dir(), HashMap::new());
            let warmed = pool
                .prewarm_slot(&manager, None, input.clone())
                .await
                .expect("ineligible prewarm should be a clean no-op");
            assert!(!warmed, "Antigravity `{forbidden_id}` must never prewarm");

            let scheduled = pool.schedule_replenish(
                Arc::clone(&manager),
                Arc::new(tokio::sync::Mutex::new(HashMap::new())),
                false,
                input,
            );
            assert!(
                !scheduled,
                "Antigravity `{forbidden_id}` must never schedule background replenish"
            );
        }

        assert_eq!(pool.slot_count(), 0);
        assert!(manager.list_connections().await.is_empty());
        assert_eq!(pool.metrics().rejected_ineligible, 8);
    }

    #[tokio::test]
    async fn prewarm_pool_enforces_single_slot_per_engine_key_isolation_instant_claim_and_cleanup()
    {
        let (event_tx, _event_rx) = manager_event_channel();
        let manager = Arc::new(AgentConnectionManager::new_with_driver(event_tx, false));
        let pool = Arc::new(AgentPrewarmPool::new(PrewarmPoolConfig {
            max_total_slots: 2,
            replenish_cooldown: Duration::from_secs(0),
        }));

        let dir_a = std::env::temp_dir().join("dimo-prewarm-test-a");
        let dir_b = std::env::temp_dir().join("dimo-prewarm-test-b");

        let mut env_acct_1 = HashMap::new();
        env_acct_1.insert(
            "DIMO_PROVIDER_INSTANCE_ID".to_string(),
            "acct-1".to_string(),
        );
        env_acct_1.insert("OPENAI_API_KEY".to_string(), "sk-secret-1".to_string());

        let mut env_acct_2 = HashMap::new();
        env_acct_2.insert(
            "DIMO_PROVIDER_INSTANCE_ID".to_string(),
            "acct-2".to_string(),
        );
        env_acct_2.insert("OPENAI_API_KEY".to_string(), "sk-secret-1".to_string());

        let mut env_different_auth = env_acct_1.clone();
        env_different_auth.insert("OPENAI_API_KEY".to_string(), "sk-secret-2".to_string());

        let input_codex_a1 = test_connect_input("codex", dir_a.clone(), env_acct_1.clone());
        assert!(
            pool.prewarm_slot(&manager, None, input_codex_a1.clone())
                .await
                .expect("prewarm codex")
        );
        assert_eq!(pool.slot_count(), 1);
        assert_eq!(pool.slot_count_for_engine("codex"), 1);
        assert_eq!(manager.list_connections().await.len(), 1);

        // Strict isolation: mismatched provider_instance_id, auth_env_fingerprint, or cwd NEVER claims.
        let wrong_provider = test_connect_input("codex", dir_a.clone(), env_acct_2);
        assert!(
            pool.claim(&PrewarmSlotKey::from_connect_input(&wrong_provider))
                .is_none(),
            "different provider_instance_id must NEVER claim standby slot"
        );

        let wrong_auth = test_connect_input("codex", dir_a.clone(), env_different_auth);
        assert!(
            pool.claim(&PrewarmSlotKey::from_connect_input(&wrong_auth))
                .is_none(),
            "different auth_env_fingerprint must NEVER claim standby slot"
        );

        let wrong_cwd = test_connect_input("codex", dir_b.clone(), env_acct_1.clone());
        assert!(
            pool.claim(&PrewarmSlotKey::from_connect_input(&wrong_cwd))
                .is_none(),
            "different canonical_cwd must NEVER claim standby slot"
        );

        // Slot is still intact for the exact matching key (even with a session-specific DIMO_CONVERSATION_ID!).
        let mut matching_session_env = env_acct_1.clone();
        matching_session_env.insert(CONVERSATION_ID_ENV.to_string(), Uuid::new_v4().to_string());
        let matching_input = test_connect_input("codex", dir_a.clone(), matching_session_env);
        let claimed = pool
            .claim(&PrewarmSlotKey::from_connect_input(&matching_input))
            .expect("exact key match must claim standby slot immediately");
        assert!(manager.has_connection(claimed.connection_id).await);
        assert_eq!(pool.slot_count(), 0);
        assert_eq!(pool.metrics().hits, 1);
        assert_eq!(pool.metrics().misses, 3);
        let _ = manager.disconnect(claimed.connection_id).await;

        // Per-engine cap <= 1: prewarming codex for dir_b replaces dir_a and disconnects old slot (0 leaks).
        assert!(
            pool.prewarm_slot(&manager, None, input_codex_a1.clone())
                .await
                .unwrap()
        );
        assert!(
            pool.prewarm_slot(&manager, None, wrong_cwd.clone())
                .await
                .unwrap()
        );
        assert_eq!(pool.slot_count_for_engine("codex"), 1);
        assert_eq!(manager.list_connections().await.len(), 1);
        assert_eq!(pool.metrics().evictions_replaced, 1);

        // Global cap (2): adding claude_code and opencode evicts LRU engine cleanly.
        let claude_input = test_connect_input("claude_code", dir_a.clone(), HashMap::new());
        let opencode_input = test_connect_input("opencode", dir_a.clone(), HashMap::new());
        assert!(
            pool.prewarm_slot(&manager, None, claude_input)
                .await
                .unwrap()
        );
        assert_eq!(pool.slot_count(), 2);
        pool.set_slot_age_for_test("codex", Duration::from_secs(120));
        assert!(
            pool.prewarm_slot(&manager, None, opencode_input)
                .await
                .unwrap()
        );
        assert_eq!(pool.slot_count(), 2);
        assert_eq!(pool.slot_count_for_engine("codex"), 0);
        assert_eq!(pool.slot_count_for_engine("claude_code"), 1);
        assert_eq!(pool.slot_count_for_engine("opencode"), 1);
        assert_eq!(manager.list_connections().await.len(), 2);

        // Shutdown terminates all remaining standby slots with 0 leaks.
        let closed = pool.shutdown(&manager).await;
        assert_eq!(closed, 2);
        assert_eq!(pool.slot_count(), 0);
        assert!(manager.list_connections().await.is_empty());

        // After shutdown, new prewarm attempts are cleanly rejected.
        assert!(
            !pool
                .prewarm_slot(&manager, None, input_codex_a1)
                .await
                .unwrap()
        );
        assert!(manager.list_connections().await.is_empty());
    }

    #[tokio::test]
    async fn prewarm_standby_ttl_and_pressure_eviction_cleans_up_slots() {
        let (event_tx, _event_rx) = manager_event_channel();
        let manager = Arc::new(AgentConnectionManager::new_with_driver(event_tx, false));
        let pool = Arc::new(AgentPrewarmPool::new(PrewarmPoolConfig::default()));

        let codex = test_connect_input("codex", std::env::temp_dir(), HashMap::new());
        let claude = test_connect_input("claude_code", std::env::temp_dir(), HashMap::new());
        assert!(pool.prewarm_slot(&manager, None, codex).await.unwrap());
        assert!(pool.prewarm_slot(&manager, None, claude).await.unwrap());
        assert_eq!(pool.slot_count(), 2);

        // Age codex to 3m (safe under 15m normal standby TTL, expired under 2m pressure TTL).
        pool.set_slot_age_for_test("codex", Duration::from_secs(3 * 60));
        pool.set_slot_age_for_test("claude_code", Duration::from_secs(30));

        assert_eq!(
            pool.sweep_expired(&manager, Duration::from_secs(15 * 60), 3)
                .await,
            0,
            "3m-old standby slot must survive normal 15m standby TTL"
        );
        assert_eq!(pool.slot_count(), 2);

        assert_eq!(
            pool.sweep_expired(&manager, Duration::from_secs(2 * 60), 3)
                .await,
            1,
            "3m-old standby slot must be evicted under 2m pressure standby TTL"
        );
        assert_eq!(pool.slot_count_for_engine("codex"), 0);
        assert_eq!(pool.slot_count_for_engine("claude_code"), 1);
        assert_eq!(manager.list_connections().await.len(), 1);
    }

    #[tokio::test]
    async fn runtime_claims_prewarmed_standby_instantly_invalidates_on_stale_config_and_never_prewarms_antigravity()
     {
        let runtime = crate::AgentRuntime::new_with_driver(Arc::new(crate::NoopEventSink), false);
        let workspace_id = Uuid::new_v4();
        let working_dir = std::env::temp_dir();
        let mut env = HashMap::new();
        env.insert(
            "DIMO_PROVIDER_INSTANCE_ID".to_string(),
            "work-acct".to_string(),
        );
        env.insert("ANTHROPIC_API_KEY".to_string(), "sk-ant-test".to_string());

        let claude_connect = test_connect_input("claude_code", working_dir.clone(), env.clone());
        assert!(
            runtime
                .prewarm_standby(claude_connect.clone())
                .await
                .expect("prewarm claude_code standby")
        );
        assert_eq!(
            runtime.prewarm_pool().slot_count_for_engine("claude_code"),
            1
        );
        assert!(
            runtime.snapshot().await.connections.is_empty(),
            "unclaimed standby slots must not appear in workbench runtime snapshot"
        );

        let standby_connection_id = *runtime
            .prewarm_pool()
            .connection_ids()
            .iter()
            .next()
            .expect("one standby connection");

        // Opening a session with matching key claims the exact prewarmed standby connection!
        let session_id = crate::AgentSessionId::new();
        let ensured = runtime
            .ensure_session(crate::EnsureAgentSessionInput {
                agent_id: AgentId::parse("claude_code").unwrap(),
                launch_lock: claude_connect.launch_lock.clone(),
                workspace_id,
                working_dir: working_dir.clone(),
                additional_directories: Vec::new(),
                session_id,
                acp_session_id: String::new(),
                auto_approve_mode: AgentAutoApproveMode::Off,
                env: env.clone(),
                preferences: Default::default(),
            })
            .await
            .expect("ensure_session claims prewarmed standby");
        assert_eq!(
            ensured.connection_id, standby_connection_id,
            "matching session must receive the prewarmed standby connection directly"
        );
        assert_eq!(runtime.prewarm_pool().metrics().hits, 1);

        // Subsequent ensure_session on the same session reuses the claimed connection cleanly.
        let reused = runtime
            .ensure_session(crate::EnsureAgentSessionInput {
                agent_id: AgentId::parse("claude_code").unwrap(),
                launch_lock: claude_connect.launch_lock.clone(),
                workspace_id,
                working_dir: working_dir.clone(),
                additional_directories: Vec::new(),
                session_id,
                acp_session_id: String::new(),
                auto_approve_mode: AgentAutoApproveMode::Off,
                env: env.clone(),
                preferences: Default::default(),
            })
            .await
            .expect("second ensure_session reuses claimed connection");
        assert_eq!(reused.connection_id, standby_connection_id);

        // Prewarm another slot, then verify `mark_agent_sessions_config_stale` invalidates it.
        assert!(
            runtime
                .prewarm_standby(claude_connect.clone())
                .await
                .unwrap()
        );
        assert_eq!(
            runtime.prewarm_pool().slot_count_for_engine("claude_code"),
            1
        );
        let _ = runtime
            .mark_agent_sessions_config_stale(
                &AgentId::parse("claude_code").unwrap(),
                "API key rotated",
            )
            .await;
        assert_eq!(
            runtime.prewarm_pool().slot_count_for_engine("claude_code"),
            0,
            "config invalidation must immediately purge warm standby slots"
        );

        // Enable demand-driven auto-prewarm and verify Antigravity NEVER replenishes on connect.
        runtime.set_auto_prewarm_enabled(true);
        let agy_connect = test_connect_input("antigravity", working_dir, HashMap::new());
        let _ = runtime.connect(agy_connect).await.expect("connect agy");
        tokio::task::yield_now().await;
        assert_eq!(
            runtime.prewarm_pool().slot_count_for_engine("antigravity"),
            0,
            "demand-driven replenish must NEVER prewarm Antigravity"
        );
        assert!(runtime.prewarm_pool().metrics().rejected_ineligible >= 1);

        let _ = runtime.shutdown_prewarm_pool().await;
    }

    #[tokio::test]
    async fn invalidate_working_dir_evicts_matching_and_nested_standby_slots_only() {
        let (event_tx, _event_rx) = manager_event_channel();
        let manager = Arc::new(AgentConnectionManager::new_with_driver(event_tx, false));
        let pool = Arc::new(AgentPrewarmPool::new(PrewarmPoolConfig::default()));

        let wt_parent = tempfile::tempdir().expect("wt_parent");
        let wt_root = wt_parent.path().join("worktree-a");
        let wt_nested = wt_root.join("packages").join("app");
        let other_dir = wt_parent.path().join("worktree-b");
        std::fs::create_dir_all(&wt_nested).expect("mkdir wt_nested");
        std::fs::create_dir_all(&other_dir).expect("mkdir other_dir");

        assert!(
            pool.prewarm_slot(
                &manager,
                None,
                test_connect_input("codex", wt_root.clone(), HashMap::new()),
            )
            .await
            .unwrap()
        );
        assert!(
            pool.prewarm_slot(
                &manager,
                None,
                test_connect_input("claude_code", wt_nested.clone(), HashMap::new()),
            )
            .await
            .unwrap()
        );
        assert!(
            pool.prewarm_slot(
                &manager,
                None,
                test_connect_input("opencode", other_dir.clone(), HashMap::new()),
            )
            .await
            .unwrap()
        );
        assert_eq!(pool.slot_count(), 3);

        let evicted = pool.invalidate_working_dir(&manager, &wt_root).await;
        assert_eq!(
            evicted, 2,
            "must evict both exact worktree root and nested subdir standby slots"
        );
        assert_eq!(pool.slot_count_for_engine("codex"), 0);
        assert_eq!(pool.slot_count_for_engine("claude_code"), 0);
        assert_eq!(pool.slot_count_for_engine("opencode"), 1);
        assert_eq!(manager.list_connections().await.len(), 1);

        let _ = pool.shutdown(&manager).await;
    }
}
