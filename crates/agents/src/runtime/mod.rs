mod connections;
mod controls;
mod event_pump;
mod event_sink;
pub mod prewarm;
mod prompts;
mod sessions;
mod state_ops;
mod types;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub use event_sink::{NoopEventSink, RuntimeEventSink, runtime_event_channel};
pub use prewarm::{
    AgentPrewarmPool, PREWARM_DEFAULT_IDLE_TTL_SECS, PREWARM_DEFAULT_MAX_TOTAL_SLOTS,
    PREWARM_ELEVATED_IDLE_TTL_SECS, PREWARM_MAX_SLOTS_ENV, PREWARM_MAX_SLOTS_PER_ENGINE,
    PREWARM_PRESSURE_IDLE_TTL_SECS, PrewarmPoolConfig, PrewarmPoolMetrics, PrewarmSlotKey,
    canonical_prewarm_engine_id, is_prewarm_eligible, is_prewarm_eligible_for_launch,
};
pub(crate) use state_ops::is_live_bound_session_id;
use state_ops::{active_permissions_from_events, workbench_snapshot_events};
pub use state_ops::{is_placeholder_acp_session_id, is_restorable_acp_session_id};
use tokio::sync::{Mutex, RwLock, broadcast};
pub use types::{
    CancelAgentPromptInput, ConnectAgentInput, EnsureAgentSessionInput,
    ProbeNativeProviderControlsInput, RespondAgentElicitationInput, RespondAgentPermissionInput,
    ResumeAgentSessionInput, RuntimeSnapshot, SendAgentPromptInput, SteerAgentPromptInput,
};
use types::{ColdSpawnSemaphores, EnsureSessionLocks, RuntimeState};

use crate::{
    AgentConnectionId, AgentConnectionManager, AgentEvent, AgentEventEnvelope, AgentResult,
    AgentSessionId,
};

pub struct AgentRuntime {
    state: Arc<RwLock<RuntimeState>>,
    connection_manager: Arc<AgentConnectionManager>,
    event_sink: Arc<dyn RuntimeEventSink>,
    event_tx: broadcast::Sender<AgentEventEnvelope>,
    session_locks: EnsureSessionLocks,
    /// Per-agent cold-spawn gate that serializes heavy single-file/ACP launches
    /// (e.g. Antigravity PyInstaller extraction + handshake) and caps concurrent
    /// cold spawns across all agents during parallel delegation bursts.
    cold_spawn_semaphores: ColdSpawnSemaphores,
    /// Conversations whose surface is on screen. The backend bumps their
    /// activity; the UI only adds and removes ids.
    keepalive_sessions: Arc<Mutex<HashSet<AgentSessionId>>>,
    idle_extension: crate::idle_sweep::IdleExtension,
    /// Demand-driven warm standby pool for high-frequency lightweight/native engines.
    prewarm_pool: Arc<AgentPrewarmPool>,
    /// Controls whether successful session connects trigger background replenishment.
    /// Defaults to `driver_enabled` so in-memory unit tests stay deterministic.
    auto_prewarm_enabled: Arc<AtomicBool>,
    driver_enabled: bool,
}

impl Default for AgentRuntime {
    fn default() -> Self {
        Self::new(Arc::new(NoopEventSink))
    }
}

impl AgentRuntime {
    pub fn new(event_sink: Arc<dyn RuntimeEventSink>) -> Self {
        Self::new_with_driver(event_sink, true)
    }

    #[doc(hidden)]
    pub fn new_with_driver(event_sink: Arc<dyn RuntimeEventSink>, driver_enabled: bool) -> Self {
        let (event_tx, _) = broadcast::channel(512);
        let (manager_event_tx, manager_event_rx) = crate::manager::manager_event_channel();
        let state = Arc::new(RwLock::new(RuntimeState::default()));
        let session_locks = Arc::new(Mutex::new(HashMap::new()));
        let cold_spawn_semaphores = Arc::new(Mutex::new(HashMap::new()));
        let connection_manager = Arc::new(AgentConnectionManager::new_with_driver(
            manager_event_tx,
            driver_enabled,
        ));
        let keepalive_sessions = Arc::new(Mutex::new(HashSet::new()));
        let idle_extension = crate::idle_sweep::IdleExtension::default();
        let prewarm_pool = Arc::new(AgentPrewarmPool::from_env());
        let auto_prewarm_enabled = Arc::new(AtomicBool::new(driver_enabled));
        let runtime = Self {
            state: Arc::clone(&state),
            connection_manager: Arc::clone(&connection_manager),
            event_sink: Arc::clone(&event_sink),
            event_tx: event_tx.clone(),
            session_locks,
            cold_spawn_semaphores,
            keepalive_sessions: Arc::clone(&keepalive_sessions),
            idle_extension: idle_extension.clone(),
            prewarm_pool: Arc::clone(&prewarm_pool),
            auto_prewarm_enabled,
            driver_enabled,
        };
        Self::spawn_manager_event_pump(
            Arc::clone(&state),
            Arc::clone(&connection_manager),
            Arc::clone(&prewarm_pool),
            event_sink,
            event_tx,
            manager_event_rx,
        );
        if driver_enabled && let Some(idle_timeout) = crate::idle_sweep::idle_timeout_from_env() {
            let compact_state = Arc::clone(&state);
            let compact_manager = Arc::clone(&connection_manager);
            let compact_trigger: crate::idle_sweep::IdleCompactionTrigger = Arc::new(move || {
                let state = Arc::clone(&compact_state);
                let manager = Arc::clone(&compact_manager);
                Box::pin(async move {
                    Self::dispatch_idle_compactions(&state, &manager).await;
                })
            });
            tokio::spawn(crate::idle_sweep::idle_sweep_task_with_policy(
                Arc::clone(&connection_manager),
                crate::idle_sweep::DynamicIdlePolicy::from_base_ttl(idle_timeout),
                Duration::from_secs(crate::idle_sweep::SWEEP_INTERVAL_SECS),
                idle_extension,
                Some(compact_trigger),
                Some(Arc::clone(&prewarm_pool)),
            ));
            Self::spawn_keepalive_touch(
                keepalive_sessions,
                state,
                connection_manager,
                crate::idle_sweep::touch_interval_from_idle_timeout(idle_timeout),
            );
        }
        runtime
    }

    pub fn prewarm_pool(&self) -> &Arc<AgentPrewarmPool> {
        &self.prewarm_pool
    }

    pub fn set_auto_prewarm_enabled(&self, enabled: bool) {
        self.auto_prewarm_enabled.store(enabled, Ordering::Relaxed);
    }

    /// Explicitly prewarms at most 1 standby slot for `input` if eligible.
    /// Guaranteed no-op returning `Ok(false)` for Antigravity and heavy engines.
    pub async fn prewarm_standby(&self, input: ConnectAgentInput) -> AgentResult<bool> {
        if !is_prewarm_eligible_for_launch(input.agent_id.as_str(), &input.env) {
            return self
                .prewarm_pool
                .prewarm_slot(&self.connection_manager, None, input)
                .await;
        }
        let permit = self.acquire_cold_spawn_permit(&input.agent_id).await;
        self.prewarm_pool
            .prewarm_slot(&self.connection_manager, permit, input)
            .await
    }

    /// Cleanly terminates all warm standby slots and cancels background replenishment.
    pub async fn shutdown_prewarm_pool(&self) -> usize {
        self.prewarm_pool.shutdown(&self.connection_manager).await
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<AgentEventEnvelope> {
        self.event_tx.subscribe()
    }

    /// Emit a synthetic event onto `connection_id`'s stream as if the runtime
    /// produced it. The delegation layer uses this to surface
    /// `AgentEvent::DelegationStarted` / `DelegationCompleted` on the parent
    /// connection, so they flow through the normal sink (DB) + broadcast
    /// (frontend) path with a proper sequence number.
    pub async fn emit_external(
        &self,
        connection_id: AgentConnectionId,
        session_id: Option<AgentSessionId>,
        event: AgentEvent,
    ) {
        let mut state = self.state.write().await;
        Self::emit_with_parts_locked(
            &mut state,
            self.event_sink.as_ref(),
            &self.event_tx,
            connection_id,
            session_id,
            event,
        );
    }

    /// Install the delegation companion injector so each new ACP session can
    /// have the companion MCP server spliced into its `session/new`.
    pub fn install_delegation_injector(
        &self,
        injector: Arc<dyn crate::delegation_inject::DelegationInjector>,
    ) {
        self.connection_manager
            .install_delegation_injector(injector);
    }

    pub async fn snapshot(&self) -> RuntimeSnapshot {
        let state = self.state.read().await;
        RuntimeSnapshot {
            sequence: state.sequence,
            connections: state
                .connections
                .values()
                .map(|connection| connection.snapshot.clone())
                .collect(),
            sessions: state
                .sessions
                .values()
                .map(|session| session.snapshot.clone())
                .collect(),
            prompts: state.prompts.values().cloned().collect(),
            permissions: active_permissions_from_events(&state.recent_events),
            // The WebView replays this list on every window load. Transcript
            // payloads stay in `recent_events` for turn-output detection and on
            // the conversation log; copying them into each renderer duplicated
            // tool text and images for no workbench state.
            events: workbench_snapshot_events(&state.recent_events),
        }
    }

    pub fn idle_extension(&self) -> crate::idle_sweep::IdleExtension {
        self.idle_extension.clone()
    }
}
