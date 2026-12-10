//! Pressure-aware periodic sweeper that disconnects idle agent connections and
//! expires warm standby prewarm slots.
//!
//! Under normal load (few active/idle sessions, healthy memory), idle session
//! connections remain warm for `25m` (configurable via `DIMO_AGENT_IDLE_TTL_SECS`
//! or legacy `DIMO_ACP_IDLE_TIMEOUT_SECS`) so switching tabs or pausing between
//! turns avoids repeated cold reconnects.
//!
//! Under elevated or high slot/memory pressure, [`DynamicIdlePolicy`] tightens
//! the idle TTL toward `5m–15m` and sheds least-recently-used (LRU) idle
//! connections first — while NEVER evicting connections with active turns,
//! pending permissions/elicitations, or running tools/terminals/async tasks.
//! Warm standby slots in [`crate::runtime::AgentPrewarmPool`] use a tighter
//! bounded TTL (`15m` normal, `2m` under high pressure) and are swept before
//! touching user session connections.

use std::{collections::HashSet, future::Future, pin::Pin, sync::Arc, time::Duration};

use tokio::sync::RwLock;

use crate::{
    AgentConnectionId, AgentConnectionManager, AgentSessionId,
    manager::IdleSweepOptions,
    runtime::prewarm::{
        AgentPrewarmPool, PREWARM_DEFAULT_IDLE_TTL_SECS, PREWARM_DEFAULT_MAX_TOTAL_SLOTS,
        PREWARM_ELEVATED_IDLE_TTL_SECS, PREWARM_PRESSURE_IDLE_TTL_SECS,
    },
};

/// Default idle session TTL under normal load (25 minutes, within 20m–30m target).
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 25 * 60;
/// Tightened idle session TTL under elevated pressure (12 minutes).
pub const ELEVATED_IDLE_TIMEOUT_SECS: u64 = 12 * 60;
/// Tightened idle session TTL under high slot/memory pressure (5 minutes).
pub const HIGH_PRESSURE_IDLE_TIMEOUT_SECS: u64 = 5 * 60;

/// Soft live-connection threshold entering `Elevated` pressure.
pub const DEFAULT_ELEVATED_CONNECTION_THRESHOLD: usize = 8;
/// High-water live-connection threshold entering `High` pressure & LRU shedding.
pub const DEFAULT_HIGH_CONNECTION_THRESHOLD: usize = 12;
/// Host RAM utilization percentage entering `Elevated` pressure.
pub const DEFAULT_ELEVATED_MEMORY_PERCENT: u8 = 75;
/// Host RAM utilization percentage entering `High` pressure.
pub const DEFAULT_HIGH_MEMORY_PERCENT: u8 = 85;

pub const SWEEP_INTERVAL_SECS: u64 = 60;
/// Primary env override for base idle session TTL (`0` disables idle sweeping).
pub const AGENT_IDLE_TTL_ENV: &str = "DIMO_AGENT_IDLE_TTL_SECS";
/// Legacy env override retained for backward compatibility.
pub const IDLE_TIMEOUT_ENV: &str = "DIMO_ACP_IDLE_TIMEOUT_SECS";

/// How long a group stays hot after a user message, in-flight delivery, or warmup.
pub const DEFAULT_HOT_GROUP_WINDOW_SECS: u64 = 15 * 60;
pub const HOT_GROUP_WINDOW_ENV: &str = "DIMO_ACP_HOT_GROUP_WINDOW_SECS";

/// Idle timeout applied to member sessions of a hot group (30 minutes).
pub const DEFAULT_HOT_GROUP_IDLE_TIMEOUT_SECS: u64 = 30 * 60;
pub const HOT_GROUP_IDLE_TIMEOUT_ENV: &str = "DIMO_ACP_HOT_GROUP_IDLE_TIMEOUT_SECS";

/// Reads the configured base idle timeout from `DIMO_AGENT_IDLE_TTL_SECS` (falling
/// back to legacy `DIMO_ACP_IDLE_TIMEOUT_SECS`, then [`DEFAULT_IDLE_TIMEOUT_SECS`]).
/// Returning `None` means `0` was explicitly configured to disable idle sweeping.
pub fn idle_timeout_from_env() -> Option<Duration> {
    if let Ok(raw) = std::env::var(AGENT_IDLE_TTL_ENV) {
        return parse_duration_secs(&raw, DEFAULT_IDLE_TIMEOUT_SECS);
    }
    duration_from_env(IDLE_TIMEOUT_ENV, DEFAULT_IDLE_TIMEOUT_SECS)
}

pub fn hot_group_window_from_env() -> Option<Duration> {
    duration_from_env(HOT_GROUP_WINDOW_ENV, DEFAULT_HOT_GROUP_WINDOW_SECS)
}

pub fn hot_group_idle_timeout_from_env() -> Option<Duration> {
    duration_from_env(
        HOT_GROUP_IDLE_TIMEOUT_ENV,
        DEFAULT_HOT_GROUP_IDLE_TIMEOUT_SECS,
    )
}

fn duration_from_env(key: &str, default_secs: u64) -> Option<Duration> {
    match std::env::var(key) {
        Ok(raw) => parse_duration_secs(&raw, default_secs),
        Err(_) => Some(Duration::from_secs(default_secs)),
    }
}

fn parse_duration_secs(raw: &str, default_secs: u64) -> Option<Duration> {
    let secs = raw.trim().parse::<u64>().unwrap_or(default_secs);
    if secs == 0 {
        return None;
    }
    Some(Duration::from_secs(secs))
}

/// Point-in-time slot and memory pressure signals sampled before an idle sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IdlePressureSnapshot {
    /// Total live managed connections (active + idle + standby).
    pub live_connections: usize,
    /// Connections currently running a turn, permission/elicitation, or tool.
    pub busy_connections: usize,
    /// Idle session connections eligible for eviction once past TTL.
    pub idle_connections: usize,
    /// Warm standby slots currently held in [`AgentPrewarmPool`].
    pub standby_slots: usize,
    /// Host physical memory utilization in percent (`0..=100`), when available.
    pub memory_used_percent: Option<u8>,
}

/// Effective pressure tier calculated by [`DynamicIdlePolicy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IdlePressureLevel {
    Normal,
    Elevated,
    High,
}

/// Pressure-aware dynamic idle TTL policy for live sessions and standby slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicIdlePolicy {
    pub normal_session_ttl: Duration,
    pub elevated_session_ttl: Duration,
    pub high_pressure_session_ttl: Duration,
    pub normal_standby_ttl: Duration,
    pub elevated_standby_ttl: Duration,
    pub high_pressure_standby_ttl: Duration,
    pub elevated_connection_threshold: usize,
    pub high_connection_threshold: usize,
    pub elevated_memory_percent: u8,
    pub high_memory_percent: u8,
}

impl Default for DynamicIdlePolicy {
    fn default() -> Self {
        Self::from_base_ttl(Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS))
    }
}

impl DynamicIdlePolicy {
    /// Constructs a policy anchored at `base_session_ttl` (from env or default),
    /// clamping elevated/high-pressure TTLs so they never exceed the base TTL.
    pub fn from_base_ttl(base_session_ttl: Duration) -> Self {
        let elevated = Duration::from_secs(ELEVATED_IDLE_TIMEOUT_SECS).min(base_session_ttl);
        let high = Duration::from_secs(HIGH_PRESSURE_IDLE_TIMEOUT_SECS).min(elevated);
        Self {
            normal_session_ttl: base_session_ttl,
            elevated_session_ttl: elevated,
            high_pressure_session_ttl: high,
            normal_standby_ttl: Duration::from_secs(PREWARM_DEFAULT_IDLE_TTL_SECS),
            elevated_standby_ttl: Duration::from_secs(PREWARM_ELEVATED_IDLE_TTL_SECS),
            high_pressure_standby_ttl: Duration::from_secs(PREWARM_PRESSURE_IDLE_TTL_SECS),
            elevated_connection_threshold: DEFAULT_ELEVATED_CONNECTION_THRESHOLD,
            high_connection_threshold: DEFAULT_HIGH_CONNECTION_THRESHOLD,
            elevated_memory_percent: DEFAULT_ELEVATED_MEMORY_PERCENT,
            high_memory_percent: DEFAULT_HIGH_MEMORY_PERCENT,
        }
    }

    /// Evaluates current slot and memory pressure into concrete TTL and LRU cap
    /// targets for the upcoming sweep tick.
    pub fn evaluate(&self, snapshot: IdlePressureSnapshot) -> DynamicIdleDecision {
        let high_memory = snapshot
            .memory_used_percent
            .is_some_and(|pct| pct >= self.high_memory_percent);
        let elevated_memory = snapshot
            .memory_used_percent
            .is_some_and(|pct| pct >= self.elevated_memory_percent);

        if snapshot.live_connections >= self.high_connection_threshold || high_memory {
            let lru_cap = if high_memory {
                (self.high_connection_threshold / 2).max(2)
            } else {
                self.high_connection_threshold
            };
            return DynamicIdleDecision {
                pressure_level: IdlePressureLevel::High,
                session_ttl: self.high_pressure_session_ttl.min(self.normal_session_ttl),
                standby_ttl: self.high_pressure_standby_ttl.min(self.normal_standby_ttl),
                lru_live_connection_cap: Some(lru_cap),
                max_standby_slots: if high_memory { 0 } else { 1 },
            };
        }

        if snapshot.live_connections >= self.elevated_connection_threshold || elevated_memory {
            return DynamicIdleDecision {
                pressure_level: IdlePressureLevel::Elevated,
                session_ttl: self.elevated_session_ttl.min(self.normal_session_ttl),
                standby_ttl: self.elevated_standby_ttl.min(self.normal_standby_ttl),
                lru_live_connection_cap: None,
                max_standby_slots: 2.min(PREWARM_DEFAULT_MAX_TOTAL_SLOTS),
            };
        }

        DynamicIdleDecision {
            pressure_level: IdlePressureLevel::Normal,
            session_ttl: self.normal_session_ttl,
            standby_ttl: self.normal_standby_ttl,
            lru_live_connection_cap: None,
            max_standby_slots: PREWARM_DEFAULT_MAX_TOTAL_SLOTS,
        }
    }
}

/// Concrete eviction parameters produced by [`DynamicIdlePolicy::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicIdleDecision {
    pub pressure_level: IdlePressureLevel,
    pub session_ttl: Duration,
    pub standby_ttl: Duration,
    pub lru_live_connection_cap: Option<usize>,
    pub max_standby_slots: usize,
}

/// Best-effort host RAM utilization percentage (`0..=100`).
///
/// Uses `GlobalMemoryStatusEx` on Windows and `/proc/meminfo` on Linux.
/// Returns `None` if unavailable so callers fall back cleanly to slot-count pressure.
pub fn sample_host_memory_used_percent() -> Option<u8> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            dw_length: u32,
            dw_memory_load: u32,
            ull_total_phys: u64,
            ull_avail_phys: u64,
            ull_total_page_file: u64,
            ull_avail_page_file: u64,
            ull_total_virtual: u64,
            ull_avail_virtual: u64,
            ull_avail_extended_virtual: u64,
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
        }

        let mut status = MemoryStatusEx {
            dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
            dw_memory_load: 0,
            ull_total_phys: 0,
            ull_avail_phys: 0,
            ull_total_page_file: 0,
            ull_avail_page_file: 0,
            ull_total_virtual: 0,
            ull_avail_virtual: 0,
            ull_avail_extended_virtual: 0,
        };
        // SAFETY: `status` is properly initialized with `dw_length == sizeof(MEMORYSTATUSEX)`
        // and points to valid stack memory for the duration of the Win32 call.
        let ok = unsafe { GlobalMemoryStatusEx(&mut status as *mut MemoryStatusEx) };
        if ok != 0 {
            Some(status.dw_memory_load.min(100) as u8)
        } else {
            None
        }
    }

    #[cfg(target_os = "linux")]
    {
        let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
        let mut total_kb: Option<u64> = None;
        let mut avail_kb: Option<u64> = None;
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                total_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok());
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                avail_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok());
            }
            if total_kb.is_some() && avail_kb.is_some() {
                break;
            }
        }
        let total = total_kb.filter(|v| *v > 0)?;
        let avail = avail_kb?.min(total);
        let used = total.saturating_sub(avail);
        Some(((used.saturating_mul(100)) / total).min(100) as u8)
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

pub type ExtendedIdleSessionsLookup =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = HashSet<AgentSessionId>> + Send>> + Send + Sync>;

/// Lookup installed after construction so collaboration can name hot sessions
/// without the agents crate querying SQLite.
#[derive(Clone, Default)]
pub struct IdleExtension {
    lookup: Arc<RwLock<Option<ExtendedIdleSessionsLookup>>>,
}

impl IdleExtension {
    pub async fn install(&self, lookup: ExtendedIdleSessionsLookup) {
        *self.lookup.write().await = Some(lookup);
    }

    pub async fn session_ids(&self) -> HashSet<AgentSessionId> {
        let lookup = self.lookup.read().await.clone();
        match lookup {
            Some(lookup) => lookup().await,
            None => HashSet::new(),
        }
    }
}

pub fn touch_interval_from_idle_timeout(idle_timeout: Duration) -> Duration {
    let half = idle_timeout / 2;
    let thirty = Duration::from_secs(30);
    if half < thirty { half } else { thirty }
}

pub type IdleCompactionTrigger =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Executes one pressure-aware sweep pass across optional standby prewarm slots
/// and active session connections.
pub async fn run_dynamic_idle_sweep_once(
    manager: &AgentConnectionManager,
    policy: &DynamicIdlePolicy,
    extended: Option<(HashSet<AgentSessionId>, Duration)>,
    prewarm_pool: Option<&AgentPrewarmPool>,
    memory_used_percent_override: Option<Option<u8>>,
) -> (usize, usize, DynamicIdleDecision) {
    let standby_slots = prewarm_pool.map_or(0, AgentPrewarmPool::slot_count);
    let mut pressure = manager.pressure_snapshot(standby_slots).await;
    if let Some(override_pct) = memory_used_percent_override {
        pressure.memory_used_percent = override_pct;
    }
    let decision = policy.evaluate(pressure);

    // Always shed expired/excess standby prewarm slots first so user sessions
    // stay warm as long as possible.
    let standby_evicted = match prewarm_pool {
        Some(pool) => {
            pool.sweep_expired(manager, decision.standby_ttl, decision.max_standby_slots)
                .await
        }
        None => 0,
    };

    let exclude_connection_ids: HashSet<AgentConnectionId> = prewarm_pool
        .map(AgentPrewarmPool::connection_ids)
        .unwrap_or_default();

    let session_evicted = manager
        .sweep_idle_with_options(IdleSweepOptions {
            idle_timeout: decision.session_ttl,
            extended,
            exclude_connection_ids,
            lru_live_connection_cap: decision.lru_live_connection_cap,
        })
        .await;

    (session_evicted, standby_evicted, decision)
}

pub async fn idle_sweep_task(
    manager: std::sync::Arc<AgentConnectionManager>,
    idle_timeout: Duration,
    interval: Duration,
    extension: IdleExtension,
    compaction: Option<IdleCompactionTrigger>,
) {
    idle_sweep_task_with_policy(
        manager,
        DynamicIdlePolicy::from_base_ttl(idle_timeout),
        interval,
        extension,
        compaction,
        None,
    )
    .await;
}

pub async fn idle_sweep_task_with_policy(
    manager: std::sync::Arc<AgentConnectionManager>,
    policy: DynamicIdlePolicy,
    interval: Duration,
    extension: IdleExtension,
    compaction: Option<IdleCompactionTrigger>,
    prewarm_pool: Option<Arc<AgentPrewarmPool>>,
) {
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;
    let mut ticks = 0u64;
    loop {
        ticker.tick().await;
        ticks = ticks.wrapping_add(1);
        if let Some(ref compact) = compaction {
            compact().await;
        }
        let extended_ids = extension.session_ids().await;
        let extended = hot_group_idle_timeout_from_env().map(|timeout| (extended_ids, timeout));
        let (session_evicted, standby_evicted, _decision) =
            run_dynamic_idle_sweep_once(&manager, &policy, extended, prewarm_pool.as_deref(), None)
                .await;
        crate::session_bind_metrics::record_idle_sweep_disconnects(session_evicted);
        if session_evicted > 0 || standby_evicted > 0 || ticks.is_multiple_of(10) {
            let _ = tokio::task::spawn_blocking(crate::sweep_stale_agent_runtime_temps).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, HashMap},
        path::PathBuf,
    };

    use super::*;
    use crate::{
        AgentAutoApproveMode, AgentConnectionLaunch, AgentId, AgentPromptId, SessionLaunchLock,
        manager::manager_event_channel, state::AgentConnectionStatus,
    };

    #[test]
    fn idle_timeout_env_parsing() {
        let _lock = ENV_LOCK.lock().expect("env lock");
        unsafe {
            std::env::remove_var(AGENT_IDLE_TTL_ENV);
            std::env::set_var(IDLE_TIMEOUT_ENV, "0");
        }
        assert!(idle_timeout_from_env().is_none());

        unsafe {
            std::env::set_var(IDLE_TIMEOUT_ENV, "not-a-number");
        }
        assert_eq!(
            idle_timeout_from_env().unwrap().as_secs(),
            DEFAULT_IDLE_TIMEOUT_SECS
        );

        unsafe {
            std::env::set_var(IDLE_TIMEOUT_ENV, "120");
        }
        assert_eq!(idle_timeout_from_env().unwrap().as_secs(), 120);

        // New DIMO_AGENT_IDLE_TTL_SECS takes precedence over legacy DIMO_ACP_IDLE_TIMEOUT_SECS.
        unsafe {
            std::env::set_var(AGENT_IDLE_TTL_ENV, "1800");
        }
        assert_eq!(idle_timeout_from_env().unwrap().as_secs(), 1800);

        unsafe {
            std::env::set_var(AGENT_IDLE_TTL_ENV, "0");
        }
        assert!(idle_timeout_from_env().is_none());

        unsafe {
            std::env::remove_var(AGENT_IDLE_TTL_ENV);
            std::env::remove_var(IDLE_TIMEOUT_ENV);
        }
        assert_eq!(
            idle_timeout_from_env().unwrap().as_secs(),
            DEFAULT_IDLE_TIMEOUT_SECS
        );
        assert!(
            (20 * 60..=30 * 60).contains(&DEFAULT_IDLE_TIMEOUT_SECS),
            "default normal idle TTL must be within 20m-30m"
        );
    }

    #[test]
    fn hot_group_env_parsing_matches_idle_timeout_style() {
        let _lock = ENV_LOCK.lock().expect("env lock");
        unsafe {
            std::env::set_var(HOT_GROUP_WINDOW_ENV, "0");
            std::env::set_var(HOT_GROUP_IDLE_TIMEOUT_ENV, "0");
        }
        assert!(hot_group_window_from_env().is_none());
        assert!(hot_group_idle_timeout_from_env().is_none());

        unsafe {
            std::env::set_var(HOT_GROUP_WINDOW_ENV, "not-a-number");
            std::env::set_var(HOT_GROUP_IDLE_TIMEOUT_ENV, "nope");
        }
        assert_eq!(
            hot_group_window_from_env().unwrap().as_secs(),
            DEFAULT_HOT_GROUP_WINDOW_SECS
        );
        assert_eq!(
            hot_group_idle_timeout_from_env().unwrap().as_secs(),
            DEFAULT_HOT_GROUP_IDLE_TIMEOUT_SECS
        );

        unsafe {
            std::env::set_var(HOT_GROUP_WINDOW_ENV, "60");
            std::env::set_var(HOT_GROUP_IDLE_TIMEOUT_ENV, "120");
        }
        assert_eq!(hot_group_window_from_env().unwrap().as_secs(), 60);
        assert_eq!(hot_group_idle_timeout_from_env().unwrap().as_secs(), 120);

        unsafe {
            std::env::remove_var(HOT_GROUP_WINDOW_ENV);
            std::env::remove_var(HOT_GROUP_IDLE_TIMEOUT_ENV);
        }
        assert_eq!(
            hot_group_window_from_env().unwrap().as_secs(),
            DEFAULT_HOT_GROUP_WINDOW_SECS
        );
        assert_eq!(
            hot_group_idle_timeout_from_env().unwrap().as_secs(),
            DEFAULT_HOT_GROUP_IDLE_TIMEOUT_SECS
        );
    }

    #[test]
    fn touch_cadence_is_strictly_less_than_idle_timeout() {
        let idle = Duration::from_secs(180);
        let cadence = touch_interval_from_idle_timeout(idle);
        assert!(cadence < idle);
        assert_eq!(cadence, Duration::from_secs(30));

        let short = Duration::from_secs(20);
        let cadence = touch_interval_from_idle_timeout(short);
        assert!(cadence < short);
        assert_eq!(cadence, Duration::from_secs(10));
    }

    #[test]
    fn dynamic_idle_policy_scales_ttl_by_slot_and_memory_pressure() {
        let policy = DynamicIdlePolicy::default();

        // Low load -> 25m session TTL, 15m standby TTL, no LRU cap.
        let normal = policy.evaluate(IdlePressureSnapshot {
            live_connections: 3,
            busy_connections: 1,
            idle_connections: 2,
            standby_slots: 1,
            memory_used_percent: Some(45),
        });
        assert_eq!(normal.pressure_level, IdlePressureLevel::Normal);
        assert_eq!(normal.session_ttl, Duration::from_secs(25 * 60));
        assert_eq!(normal.standby_ttl, Duration::from_secs(15 * 60));
        assert_eq!(normal.lru_live_connection_cap, None);

        // Elevated slot count -> 12m session TTL (within 5m-15m), 5m standby TTL.
        let elevated = policy.evaluate(IdlePressureSnapshot {
            live_connections: 9,
            busy_connections: 2,
            idle_connections: 7,
            standby_slots: 2,
            memory_used_percent: Some(55),
        });
        assert_eq!(elevated.pressure_level, IdlePressureLevel::Elevated);
        assert_eq!(elevated.session_ttl, Duration::from_secs(12 * 60));
        assert_eq!(elevated.standby_ttl, Duration::from_secs(5 * 60));
        assert_eq!(elevated.lru_live_connection_cap, None);

        // High slot pressure -> 5m session TTL, 2m standby TTL, LRU cap engaged.
        let high_slots = policy.evaluate(IdlePressureSnapshot {
            live_connections: 14,
            busy_connections: 2,
            idle_connections: 12,
            standby_slots: 2,
            memory_used_percent: Some(60),
        });
        assert_eq!(high_slots.pressure_level, IdlePressureLevel::High);
        assert_eq!(high_slots.session_ttl, Duration::from_secs(5 * 60));
        assert_eq!(high_slots.standby_ttl, Duration::from_secs(2 * 60));
        assert_eq!(high_slots.lru_live_connection_cap, Some(12));
        assert_eq!(high_slots.max_standby_slots, 1);

        // High memory pressure -> 5m session TTL, 2m standby TTL, standby cap 0.
        let high_mem = policy.evaluate(IdlePressureSnapshot {
            live_connections: 4,
            busy_connections: 1,
            idle_connections: 3,
            standby_slots: 2,
            memory_used_percent: Some(90),
        });
        assert_eq!(high_mem.pressure_level, IdlePressureLevel::High);
        assert_eq!(high_mem.session_ttl, Duration::from_secs(5 * 60));
        assert_eq!(high_mem.standby_ttl, Duration::from_secs(2 * 60));
        assert_eq!(high_mem.max_standby_slots, 0);
        assert!(high_mem.lru_live_connection_cap.is_some());
    }

    async fn register_ready_test_connection(manager: &AgentConnectionManager) -> AgentConnectionId {
        let agent_id = AgentId::parse("codex").unwrap();
        let (snapshot, ready_rx) = manager
            .register_connection(AgentConnectionLaunch {
                connection_id: AgentConnectionId::new(),
                agent_id: agent_id.clone(),
                launch_lock: SessionLaunchLock {
                    agent_id,
                    absolute_acp_program: PathBuf::from("/managed/test-acp"),
                    args: vec!["--acp".into()],
                    env: BTreeMap::new(),
                    runtime_version: "1.0.0".into(),
                    acp_version: "1.0.0".into(),
                },
                workspace_id: uuid::Uuid::new_v4(),
                working_dir: std::env::temp_dir(),
                additional_directories: Vec::new(),
                auto_approve_mode: AgentAutoApproveMode::Off,
                env: HashMap::new(),
            })
            .await;
        ready_rx.await.unwrap().unwrap();
        manager
            .set_connection_status(snapshot.connection_id, AgentConnectionStatus::Ready)
            .await;
        snapshot.connection_id
    }

    #[tokio::test]
    async fn dynamic_idle_eviction_retains_under_low_pressure_and_evicts_lru_under_high_pressure_never_active_turns()
     {
        let (event_tx, _event_rx) = manager_event_channel();
        let manager = AgentConnectionManager::new_with_driver(event_tx, false);
        let policy = DynamicIdlePolicy {
            normal_session_ttl: Duration::from_secs(25 * 60),
            elevated_session_ttl: Duration::from_secs(12 * 60),
            high_pressure_session_ttl: Duration::from_secs(5 * 60),
            normal_standby_ttl: Duration::from_secs(15 * 60),
            elevated_standby_ttl: Duration::from_secs(5 * 60),
            high_pressure_standby_ttl: Duration::from_secs(2 * 60),
            elevated_connection_threshold: 4,
            high_connection_threshold: 5,
            elevated_memory_percent: 75,
            high_memory_percent: 85,
        };

        let active_conn = register_ready_test_connection(&manager).await;
        let oldest_idle_conn = register_ready_test_connection(&manager).await;
        let newer_idle_conn = register_ready_test_connection(&manager).await;

        // Mark `active_conn` as executing an active turn.
        manager
            .set_active_prompt_for_test(
                active_conn,
                Some((AgentSessionId::new(), AgentPromptId::new())),
            )
            .await;

        // Age all 3 connections past the old 3-minute (180s) threshold (e.g. 10m and 7m).
        manager
            .set_last_activity_elapsed(active_conn, Duration::from_secs(30 * 60))
            .await;
        manager
            .set_last_activity_elapsed(oldest_idle_conn, Duration::from_secs(10 * 60))
            .await;
        manager
            .set_last_activity_elapsed(newer_idle_conn, Duration::from_secs(7 * 60))
            .await;

        // 1. Low pressure (3 connections < threshold 4, 40% RAM): retains idle connections past 3m!
        let (evicted, _, decision) =
            run_dynamic_idle_sweep_once(&manager, &policy, None, None, Some(Some(40))).await;
        assert_eq!(decision.pressure_level, IdlePressureLevel::Normal);
        assert_eq!(evicted, 0, "low pressure must retain 10m-idle sessions");
        assert!(manager.has_connection(active_conn).await);
        assert!(manager.has_connection(oldest_idle_conn).await);
        assert!(manager.has_connection(newer_idle_conn).await);

        // 2. Add 3 more idle connections with shorter idle ages (4m, 2m, 1m) to enter High slot pressure (6 >= 5).
        let mid_idle_conn = register_ready_test_connection(&manager).await;
        let recent_idle_conn = register_ready_test_connection(&manager).await;
        let freshest_idle_conn = register_ready_test_connection(&manager).await;
        manager
            .set_last_activity_elapsed(mid_idle_conn, Duration::from_secs(4 * 60))
            .await;
        manager
            .set_last_activity_elapsed(recent_idle_conn, Duration::from_secs(2 * 60))
            .await;
        manager
            .set_last_activity_elapsed(freshest_idle_conn, Duration::from_secs(60))
            .await;

        // Under High pressure (6 >= 5): session TTL tightens to 5m -> evicts 10m & 7m idle connections
        // first, while keeping active_conn (even at 30m!) and <5m idle connections (total drops to 4 <= cap 5).
        let (evicted, _, decision) =
            run_dynamic_idle_sweep_once(&manager, &policy, None, None, Some(Some(50))).await;
        assert_eq!(decision.pressure_level, IdlePressureLevel::High);
        assert_eq!(decision.session_ttl, Duration::from_secs(5 * 60));
        assert_eq!(evicted, 2);
        assert!(
            manager.has_connection(active_conn).await,
            "active-turn connection MUST NEVER be evicted"
        );
        assert!(!manager.has_connection(oldest_idle_conn).await);
        assert!(!manager.has_connection(newer_idle_conn).await);
        assert!(manager.has_connection(mid_idle_conn).await);
        assert!(manager.has_connection(recent_idle_conn).await);
        assert!(manager.has_connection(freshest_idle_conn).await);

        // 3. Under High MEMORY pressure (90% >= 85%): LRU cap drops to max(5/2, 2) = 2.
        // We have 4 connections (1 active + 3 idle < 5m): must evict the 2 OLDEST LRU idle connections
        // (`mid_idle_conn` at 4m and `recent_idle_conn` at 2m), keeping `freshest_idle_conn` (1m) and `active_conn`!
        let (evicted, _, decision) =
            run_dynamic_idle_sweep_once(&manager, &policy, None, None, Some(Some(90))).await;
        assert_eq!(decision.pressure_level, IdlePressureLevel::High);
        assert_eq!(decision.lru_live_connection_cap, Some(2));
        assert_eq!(
            evicted, 2,
            "must shed 2 LRU idle connections to reach cap 2"
        );
        assert!(
            manager.has_connection(active_conn).await,
            "active-turn connection MUST NEVER be evicted even under 90% RAM pressure"
        );
        assert!(!manager.has_connection(mid_idle_conn).await);
        assert!(!manager.has_connection(recent_idle_conn).await);
        assert!(
            manager.has_connection(freshest_idle_conn).await,
            "most-recently-used idle connection should survive LRU shedding"
        );
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
}
