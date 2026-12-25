use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
};

use chrono::Utc;
use tokio::sync::{OwnedSemaphorePermit, RwLock, Semaphore, broadcast};

use super::{
    AgentRuntime, ConnectAgentInput, EnsureAgentSessionInput, RuntimeEventSink,
    prewarm::PrewarmSlotKey,
    state_ops::{
        fail_connection_sessions_locked, is_live_bound_session_id, is_restorable_acp_session_id,
        prune_settled_history_locked, session_has_cancelling_prompt, touch_session_ids,
    },
    types::{RuntimeConnection, RuntimeConnectionLaunch, RuntimeState},
};
use crate::{
    AgentAutoApproveMode, AgentConnectionId, AgentConnectionLaunch, AgentConnectionManager,
    AgentError, AgentEvent, AgentEventEnvelope, AgentId, AgentPermissionId, AgentPromptId,
    AgentResult, AgentSessionId, AgentSessionSnapshot, AgentSessionStatus,
    state::{AgentConnectionSnapshot, AgentConnectionStatus},
};

pub(super) const CONVERSATION_ID_ENV: &str = "DIMO_CONVERSATION_ID";

pub(super) fn env_with_conversation_id(
    mut env: HashMap<String, String>,
    session_id: AgentSessionId,
) -> HashMap<String, String> {
    env.insert(CONVERSATION_ID_ENV.to_string(), session_id.to_string());
    env
}

pub(super) fn launch_env_matches(
    launch_env: &HashMap<String, String>,
    input_env: &HashMap<String, String>,
    session_id: AgentSessionId,
) -> bool {
    if launch_env.contains_key(CONVERSATION_ID_ENV) {
        *launch_env == env_with_conversation_id(input_env.clone(), session_id)
    } else {
        let mut stripped = input_env.clone();
        stripped.remove(CONVERSATION_ID_ENV);
        *launch_env == stripped
    }
}

pub(super) fn connection_agent_matches(left: &AgentId, right: &AgentId) -> bool {
    if left == right {
        return true;
    }
    match (
        crate::AgentKind::from_lenient(left.as_str()),
        crate::AgentKind::from_lenient(right.as_str()),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

impl AgentRuntime {
    /// Mark every live session for an Agent as using stale launch-time configuration.
    /// Native files and provider bindings only take effect when a runtime is launched,
    /// so settings writes must make that boundary visible to existing conversations.
    pub async fn mark_agent_sessions_config_stale(
        &self,
        agent_id: &AgentId,
        reason: impl Into<String>,
    ) -> usize {
        let _ = crate::engine::invalidate_engine_caches_for_agent(agent_id.as_str()).await;
        let _ = self
            .prewarm_pool
            .invalidate_agent(&self.connection_manager, agent_id.as_str())
            .await;
        let reason = reason.into();
        let mut state = self.state.write().await;
        for connection in state.connections.values_mut() {
            if connection.snapshot.agent_id == *agent_id {
                connection.config_stale = true;
            }
        }
        let sessions = state
            .sessions
            .iter()
            .filter_map(|(session_id, session)| {
                let connection_id = session.snapshot.connection_id;
                state
                    .connections
                    .get(&connection_id)
                    .is_some_and(|connection| connection.snapshot.agent_id == *agent_id)
                    .then_some((connection_id, *session_id))
            })
            .collect::<Vec<_>>();
        for (connection_id, session_id) in &sessions {
            Self::emit_with_parts_locked(
                &mut state,
                self.event_sink.as_ref(),
                &self.event_tx,
                *connection_id,
                Some(*session_id),
                AgentEvent::SessionConfigStale {
                    reason: Some(reason.clone()),
                },
            );
        }
        sessions.len()
    }

    pub async fn session_connection_config_stale(&self, session_id: AgentSessionId) -> bool {
        let state = self.state.read().await;
        let Some(session) = state.sessions.get(&session_id) else {
            return false;
        };
        state
            .connections
            .get(&session.snapshot.connection_id)
            .is_some_and(|connection| connection.config_stale)
    }

    pub async fn active_work_summary(&self) -> crate::ActiveWorkSummary {
        self.connection_manager.active_work_summary().await
    }

    pub async fn has_active_sessions_for_agent(&self, agent_id: &AgentId) -> bool {
        let state = self.state.read().await;
        state.sessions.values().any(|session| {
            state
                .connections
                .get(&session.snapshot.connection_id)
                .is_some_and(|connection| {
                    connection.snapshot.agent_id == *agent_id
                        && matches!(
                            connection.snapshot.status,
                            AgentConnectionStatus::Ready
                                | AgentConnectionStatus::Connecting
                                | AgentConnectionStatus::Recovering
                        )
                })
        })
    }

    pub(super) fn cold_spawn_concurrency_limit(agent_id: &AgentId) -> usize {
        match crate::AgentKind::from_lenient(agent_id.as_str()) {
            Some(crate::AgentKind::Antigravity) => 1,
            _ => 2,
        }
    }

    pub(super) async fn acquire_cold_spawn_permit(
        &self,
        agent_id: &AgentId,
    ) -> Option<OwnedSemaphorePermit> {
        if !self.driver_enabled {
            return None;
        }
        let key = crate::AgentKind::from_lenient(agent_id.as_str())
            .map(|kind| kind.as_str().to_string())
            .unwrap_or_else(|| agent_id.as_str().to_ascii_lowercase());
        let semaphore = {
            let mut semaphores = self.cold_spawn_semaphores.lock().await;
            Arc::clone(semaphores.entry(key).or_insert_with(|| {
                Arc::new(Semaphore::new(Self::cold_spawn_concurrency_limit(agent_id)))
            }))
        };
        semaphore.acquire_owned().await.ok()
    }

    async fn try_claim_prewarmed_connection(
        &self,
        input: &ConnectAgentInput,
        for_session_id: Option<AgentSessionId>,
    ) -> Option<AgentConnectionSnapshot> {
        let key = PrewarmSlotKey::from_connect_input(input);
        let slot = self.prewarm_pool.claim(&key)?;
        if !self
            .connection_manager
            .has_connection(slot.connection_id)
            .await
        {
            let _ = self.connection_manager.disconnect(slot.connection_id).await;
            return None;
        }

        self.connection_manager
            .rebind_workspace_id(slot.connection_id, input.workspace_id)
            .await;
        let _ = self.connection_manager.touch(slot.connection_id).await;

        let now = Utc::now();
        let mut ready_snapshot = slot.snapshot;
        ready_snapshot.workspace_id = input.workspace_id;
        ready_snapshot.working_dir = input.working_dir.display().to_string();
        ready_snapshot.status = AgentConnectionStatus::Ready;
        ready_snapshot.updated_at = now;

        let mut state_guard = self.state.write().await;
        state_guard.connections.insert(
            ready_snapshot.id,
            RuntimeConnection {
                snapshot: ready_snapshot.clone(),
                launch: slot.launch,
                config_stale: false,
            },
        );
        if let Some(session_id) = for_session_id {
            state_guard
                .pending_session_connections
                .insert(session_id, ready_snapshot.id);
        }
        Self::emit_with_parts_locked(
            &mut state_guard,
            self.event_sink.as_ref(),
            &self.event_tx,
            ready_snapshot.id,
            for_session_id,
            AgentEvent::ConnectionStatusChanged {
                snapshot: ready_snapshot.clone(),
            },
        );
        drop(state_guard);

        Some(ready_snapshot)
    }

    fn maybe_schedule_prewarm_replenish(&self, template: ConnectAgentInput) {
        if !self.auto_prewarm_enabled.load(Ordering::Relaxed) {
            return;
        }
        let _ = self.prewarm_pool.schedule_replenish(
            Arc::clone(&self.connection_manager),
            Arc::clone(&self.cold_spawn_semaphores),
            self.driver_enabled,
            template,
        );
    }

    pub async fn connect(&self, input: ConnectAgentInput) -> AgentResult<AgentConnectionSnapshot> {
        let replenish_template = input.clone();
        if let Some(claimed) = self.try_claim_prewarmed_connection(&input, None).await {
            self.maybe_schedule_prewarm_replenish(replenish_template);
            return Ok(claimed);
        }
        let _cold_spawn_permit = self.acquire_cold_spawn_permit(&input.agent_id).await;
        let snapshot = Self::establish_connection(
            &self.state,
            &self.connection_manager,
            self.event_sink.as_ref(),
            &self.event_tx,
            input,
            None,
        )
        .await?;
        self.maybe_schedule_prewarm_replenish(replenish_template);
        Ok(snapshot)
    }

    pub(super) async fn connect_for_session(
        &self,
        session_id: AgentSessionId,
        input: ConnectAgentInput,
    ) -> AgentResult<AgentConnectionSnapshot> {
        let replenish_template = input.clone();
        if let Some(claimed) = self
            .try_claim_prewarmed_connection(&input, Some(session_id))
            .await
        {
            self.maybe_schedule_prewarm_replenish(replenish_template);
            return Ok(claimed);
        }
        let _cold_spawn_permit = self.acquire_cold_spawn_permit(&input.agent_id).await;
        let snapshot = Self::establish_connection(
            &self.state,
            &self.connection_manager,
            self.event_sink.as_ref(),
            &self.event_tx,
            input,
            Some(session_id),
        )
        .await?;
        self.maybe_schedule_prewarm_replenish(replenish_template);
        Ok(snapshot)
    }

    pub(super) async fn establish_connection(
        state: &Arc<RwLock<RuntimeState>>,
        connection_manager: &AgentConnectionManager,
        event_sink: &dyn RuntimeEventSink,
        event_tx: &broadcast::Sender<AgentEventEnvelope>,
        input: ConnectAgentInput,
        for_session_id: Option<AgentSessionId>,
    ) -> AgentResult<AgentConnectionSnapshot> {
        struct PendingSessionConnectionGuard {
            state: Arc<RwLock<RuntimeState>>,
            session_id: Option<AgentSessionId>,
            connection_id: AgentConnectionId,
            armed: bool,
        }

        impl Drop for PendingSessionConnectionGuard {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                let Some(session_id) = self.session_id else {
                    return;
                };
                let connection_id = self.connection_id;
                if let Ok(mut guard) = self.state.try_write() {
                    if guard.pending_session_connections.get(&session_id) == Some(&connection_id) {
                        guard.pending_session_connections.remove(&session_id);
                    }
                } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let state = Arc::clone(&self.state);
                    handle.spawn(async move {
                        let mut guard = state.write().await;
                        if guard.pending_session_connections.get(&session_id)
                            == Some(&connection_id)
                        {
                            guard.pending_session_connections.remove(&session_id);
                        }
                    });
                }
            }
        }

        let now = Utc::now();
        let snapshot = AgentConnectionSnapshot {
            id: AgentConnectionId::new(),
            agent_id: input.agent_id,
            workspace_id: input.workspace_id,
            status: AgentConnectionStatus::Connecting,
            working_dir: input.working_dir.display().to_string(),
            status_message: None,
            created_at: now,
            updated_at: now,
        };

        let mut state_guard = state.write().await;
        state_guard.connections.insert(
            snapshot.id,
            RuntimeConnection {
                snapshot: snapshot.clone(),
                launch: RuntimeConnectionLaunch {
                    launch_lock: input.launch_lock.clone(),
                    auto_approve_mode: input.auto_approve_mode,
                    env: input.env.clone(),
                },
                config_stale: false,
            },
        );
        if let Some(session_id) = for_session_id {
            state_guard
                .pending_session_connections
                .insert(session_id, snapshot.id);
        }
        let mut pending_guard = PendingSessionConnectionGuard {
            state: Arc::clone(state),
            session_id: for_session_id,
            connection_id: snapshot.id,
            armed: for_session_id.is_some(),
        };
        Self::emit_with_parts_locked(
            &mut state_guard,
            event_sink,
            event_tx,
            snapshot.id,
            for_session_id,
            AgentEvent::ConnectionStatusChanged {
                snapshot: snapshot.clone(),
            },
        );
        drop(state_guard);

        let (_registered, ready_rx) = connection_manager
            .register_connection(AgentConnectionLaunch {
                connection_id: snapshot.id,
                agent_id: snapshot.agent_id.clone(),
                launch_lock: input.launch_lock,
                workspace_id: snapshot.workspace_id,
                working_dir: input.working_dir,
                additional_directories: input.additional_directories,
                auto_approve_mode: input.auto_approve_mode,
                env: input.env,
            })
            .await;

        let cancelled_before_register = {
            let state_guard = state.read().await;
            state_guard
                .connections
                .get(&snapshot.id)
                .is_none_or(|c| c.snapshot.status == AgentConnectionStatus::Disconnected)
        };
        if cancelled_before_register {
            let mut state_guard = state.write().await;
            if let Some(session_id) = for_session_id
                && state_guard.pending_session_connections.get(&session_id) == Some(&snapshot.id)
            {
                state_guard.pending_session_connections.remove(&session_id);
            }
            pending_guard.armed = false;
            drop(state_guard);
            let _ = connection_manager.disconnect(snapshot.id).await;
            return Err(AgentError::Runtime(
                "agent connection disconnected before it became ready".to_string(),
            ));
        }

        // Block until the ACP handshake completes. `run_acp` signals readiness
        // after InitializeRequest succeeds; any spawn/handshake failure drops the
        // sender. Marking the connection Ready only after this guarantees the
        // first prompt reaches a live agent instead of being buffered into a
        // command channel that is about to close (the silent "no response" bug).
        match ready_rx.await {
            Ok(Ok(())) => {}
            other => {
                let error = match other {
                    Ok(Err(error)) => error,
                    _ => AgentError::Runtime(
                        "agent connection failed before it became ready".to_string(),
                    ),
                };
                let message = error.to_string();
                let mut state_guard = state.write().await;
                if let Some(session_id) = for_session_id
                    && state_guard.pending_session_connections.get(&session_id)
                        == Some(&snapshot.id)
                {
                    state_guard.pending_session_connections.remove(&session_id);
                }
                pending_guard.armed = false;
                if let Some(connection) = state_guard.connections.get_mut(&snapshot.id)
                    && connection.snapshot.status != AgentConnectionStatus::Disconnected
                {
                    connection.snapshot.status = AgentConnectionStatus::Failed;
                    connection.snapshot.status_message = Some(message);
                    connection.snapshot.updated_at = Utc::now();
                    let failed = connection.snapshot.clone();
                    Self::emit_with_parts_locked(
                        &mut state_guard,
                        event_sink,
                        event_tx,
                        failed.id,
                        None,
                        AgentEvent::ConnectionStatusChanged { snapshot: failed },
                    );
                }
                drop(state_guard);
                let _ = connection_manager.disconnect(snapshot.id).await;
                return Err(error);
            }
        }

        let mut state_guard = state.write().await;
        let Some(connection) = state_guard.connections.get_mut(&snapshot.id) else {
            drop(state_guard);
            let _ = connection_manager.disconnect(snapshot.id).await;
            return Err(AgentError::Runtime(
                "agent connection discarded before it became ready".to_string(),
            ));
        };
        if connection.snapshot.status == AgentConnectionStatus::Disconnected {
            drop(state_guard);
            let _ = connection_manager.disconnect(snapshot.id).await;
            return Err(AgentError::Runtime(
                "agent connection disconnected before it became ready".to_string(),
            ));
        }
        connection.snapshot.status = AgentConnectionStatus::Ready;
        connection.snapshot.updated_at = Utc::now();
        let ready_snapshot = connection.snapshot.clone();
        Self::emit_with_parts_locked(
            &mut state_guard,
            event_sink,
            event_tx,
            ready_snapshot.id,
            None,
            AgentEvent::ConnectionStatusChanged {
                snapshot: ready_snapshot.clone(),
            },
        );
        // Keep `pending_session_connections` populated across the handoff into
        // `bind_or_create_session` / `new_session_with_id` so async event
        // consumers never observe a gap in `live_connection_id`.
        pending_guard.armed = false;

        Ok(ready_snapshot)
    }

    pub(super) async fn reap_unreferenced_connection(&self, connection_id: AgentConnectionId) {
        let still_referenced = self
            .state
            .read()
            .await
            .sessions
            .values()
            .any(|session| session.snapshot.connection_id == connection_id);
        if still_referenced {
            return;
        }
        let _ = self.connection_manager.disconnect(connection_id).await;
        self.state.write().await.connections.remove(&connection_id);
    }

    pub(super) async fn retire_failed_connection(
        &self,
        connection_id: AgentConnectionId,
        error: &AgentError,
    ) {
        // `disconnect` removes the manager entry before sending the command, so
        // this also evicts a stale sender whose receiver has already vanished.
        let _ = self.connection_manager.disconnect(connection_id).await;

        let mut state = self.state.write().await;
        let Some(connection) = state.connections.get_mut(&connection_id) else {
            return;
        };
        connection.snapshot.status = AgentConnectionStatus::Failed;
        connection.snapshot.status_message = Some(error.to_string());
        connection.snapshot.updated_at = Utc::now();
        let snapshot = connection.snapshot.clone();
        self.emit_locked(
            &mut state,
            snapshot.workspace_id,
            snapshot.id,
            None,
            AgentEvent::ConnectionStatusChanged { snapshot },
        );
    }

    pub async fn live_cancel_target(
        &self,
        session_id: AgentSessionId,
    ) -> Option<(AgentConnectionId, AgentPromptId)> {
        let state = self.state.read().await;
        let session = state.sessions.get(&session_id)?;
        Some((
            session.snapshot.connection_id,
            session.snapshot.active_prompt_id?,
        ))
    }

    pub async fn live_connection_id(
        &self,
        session_id: AgentSessionId,
    ) -> Option<AgentConnectionId> {
        let state = self.state.read().await;
        state
            .pending_session_connections
            .get(&session_id)
            .copied()
            .or_else(|| {
                state
                    .sessions
                    .get(&session_id)
                    .map(|session| session.snapshot.connection_id)
            })
    }

    pub async fn session_agent_id(&self, session_id: AgentSessionId) -> Option<AgentId> {
        let state = self.state.read().await;
        let connection_id = state.sessions.get(&session_id)?.snapshot.connection_id;
        state
            .connections
            .get(&connection_id)
            .map(|connection| connection.snapshot.agent_id.clone())
    }

    /// True when this conversation still has a live ACP session mapping on a
    /// live connection. A connection id in memory is not enough: cancel that
    /// the agent never acknowledged unbinds the mapping while leaving the
    /// process around, and the next turn must resume the stored external id
    /// instead of calling `session/new`.
    pub async fn touch_session(&self, session_id: AgentSessionId) -> AgentResult<()> {
        let Some(connection_id) = self.live_connection_id(session_id).await else {
            return Ok(());
        };
        match self.connection_manager.touch(connection_id).await {
            Ok(()) | Err(AgentError::ConnectionNotFound(_)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Remember that this conversation's surface is on screen, and bump it now.
    /// `watch == false` only forgets the id. Neither path connects or resumes.
    pub async fn set_session_keepalive(
        &self,
        session_id: AgentSessionId,
        watch: bool,
    ) -> AgentResult<()> {
        if watch {
            self.keepalive_sessions.lock().await.insert(session_id);
            self.touch_session(session_id).await
        } else {
            self.keepalive_sessions.lock().await.remove(&session_id);
            Ok(())
        }
    }

    pub async fn touch_watched_sessions(&self) {
        let ids: Vec<AgentSessionId> = self
            .keepalive_sessions
            .lock()
            .await
            .iter()
            .copied()
            .collect();
        touch_session_ids(&self.state, &self.connection_manager, ids).await;
    }

    pub async fn has_bound_acp_session(&self, session_id: AgentSessionId) -> bool {
        let Some(connection_id) = ({
            let state = self.state.read().await;
            state
                .sessions
                .get(&session_id)
                .map(|session| session.snapshot.connection_id)
        }) else {
            return false;
        };
        self.connection_manager
            .bound_acp_session_id(connection_id, session_id)
            .await
            .is_some_and(|id| is_live_bound_session_id(&id))
    }

    pub async fn bound_acp_session_id(&self, session_id: AgentSessionId) -> Option<String> {
        let connection_id = {
            let state = self.state.read().await;
            state
                .sessions
                .get(&session_id)
                .map(|session| session.snapshot.connection_id)
        }?;
        self.connection_manager
            .bound_acp_session_id(connection_id, session_id)
            .await
            .filter(|id| is_restorable_acp_session_id(id))
    }

    /// True only when this conversation still has a Ready ACP process that can
    /// serve the next turn. A Failed/Disconnected leftover, or a connection
    /// whose cancel handshake has not settled, must not count: the next turn
    /// has to `session/load` *this* conversation's ACP session instead of
    /// `session/new` in a shared working directory.
    pub async fn session_has_ready_connection(&self, session_id: AgentSessionId) -> bool {
        let connection_id = {
            let state = self.state.read().await;
            let Some(session) = state.sessions.get(&session_id) else {
                return false;
            };
            if session_has_cancelling_prompt(&state, session_id) {
                return false;
            }
            let Some(connection) = state.connections.get(&session.snapshot.connection_id) else {
                return false;
            };
            if connection.snapshot.status != AgentConnectionStatus::Ready {
                return false;
            }
            session.snapshot.connection_id
        };
        self.connection_manager.has_connection(connection_id).await
    }

    pub(super) async fn session_connection_is_reusable(
        &self,
        session: &AgentSessionSnapshot,
        input: &EnsureAgentSessionInput,
    ) -> bool {
        let connection_id = {
            let state = self.state.read().await;
            if session_has_cancelling_prompt(&state, session.id) {
                return false;
            }
            let Some(connection) = state.connections.get(&session.connection_id) else {
                return false;
            };
            if connection.config_stale
                || !matches!(
                    connection.snapshot.status,
                    AgentConnectionStatus::Ready
                        | AgentConnectionStatus::Connecting
                        | AgentConnectionStatus::Recovering
                )
                || connection.snapshot.agent_id != input.agent_id
                || connection.snapshot.workspace_id != input.workspace_id
                || connection.snapshot.working_dir != input.working_dir.display().to_string()
                || connection.launch.launch_lock != input.launch_lock
                || connection.launch.auto_approve_mode != input.auto_approve_mode
                || !launch_env_matches(&connection.launch.env, &input.env, input.session_id)
            {
                return false;
            }
            session.connection_id
        };
        self.connection_manager.has_connection(connection_id).await
    }

    /// True when this conversation still has an ACP child that has not exited.
    /// Distinct from [`Self::has_bound_acp_session`]: handshake / `session/resume`
    /// has a live process before the mapping exists. A dead process with a
    /// leftover in-memory connection id is not live.
    pub async fn has_live_agent_process(&self, session_id: AgentSessionId) -> bool {
        let Some(connection_id) = self.live_connection_id(session_id).await else {
            return false;
        };
        if self.connection_manager.has_connection(connection_id).await {
            return true;
        }
        let state = self.state.read().await;
        state.pending_session_connections.get(&session_id) == Some(&connection_id)
            && state
                .connections
                .get(&connection_id)
                .is_some_and(|c| c.snapshot.status == AgentConnectionStatus::Connecting)
    }

    pub async fn connection_agent_id(&self, connection_id: AgentConnectionId) -> Option<AgentId> {
        self.state
            .read()
            .await
            .connections
            .get(&connection_id)
            .map(|connection| connection.snapshot.agent_id.clone())
    }

    pub async fn permission_allows_auto_approve_persistence(
        &self,
        connection_id: AgentConnectionId,
        permission_id: AgentPermissionId,
    ) -> bool {
        self.connection_manager
            .permission_allows_auto_approve_persistence(connection_id, permission_id)
            .await
    }

    pub async fn set_agent_auto_approve_mode(
        &self,
        agent_id: &AgentId,
        mode: AgentAutoApproveMode,
    ) {
        let targets = {
            let mut state = self.state.write().await;
            let mut targets = Vec::new();
            for (connection_id, connection) in state.connections.iter_mut() {
                if !connection_agent_matches(&connection.snapshot.agent_id, agent_id)
                    || !matches!(
                        connection.snapshot.status,
                        AgentConnectionStatus::Ready
                            | AgentConnectionStatus::Connecting
                            | AgentConnectionStatus::Recovering
                    )
                {
                    continue;
                }
                let next_mode = if mode == AgentAutoApproveMode::AllowAlways
                    && connection.launch.auto_approve_mode == AgentAutoApproveMode::Yolo
                {
                    AgentAutoApproveMode::Yolo
                } else {
                    connection.launch.auto_approve_mode = mode;
                    mode
                };
                targets.push((*connection_id, next_mode));
            }
            targets
        };
        for (connection_id, next_mode) in targets {
            let _ = self
                .connection_manager
                .set_auto_approve_mode(connection_id, next_mode)
                .await;
        }
    }

    /// Dynamically updates `additional_directories` on a live connection without
    /// interrupting any in-flight turn. Takes effect on the next prompt turn
    /// (native engines) or triggers an ACP `session/resume` / `session/load`
    /// rebind when the server advertises `additionalDirectories`.
    pub async fn update_connection_additional_directories(
        &self,
        connection_id: AgentConnectionId,
        additional_directories: Vec<PathBuf>,
    ) -> AgentResult<()> {
        self.connection_manager
            .set_additional_directories(connection_id, additional_directories)
            .await
    }

    /// Dynamically updates `additional_directories` on the live connection
    /// bound to `session_id`.
    pub async fn update_session_additional_directories(
        &self,
        session_id: AgentSessionId,
        additional_directories: Vec<PathBuf>,
    ) -> AgentResult<()> {
        let connection_id = self
            .live_connection_id(session_id)
            .await
            .ok_or_else(|| AgentError::SessionNotFound(session_id.to_string()))?;
        self.connection_manager
            .set_additional_directories(connection_id, additional_directories)
            .await
    }

    /// Returns the live `additional_directories` currently applied to
    /// `session_id`'s connection.
    pub async fn session_additional_directories(
        &self,
        session_id: AgentSessionId,
    ) -> AgentResult<Vec<PathBuf>> {
        let connection_id = self
            .live_connection_id(session_id)
            .await
            .ok_or_else(|| AgentError::SessionNotFound(session_id.to_string()))?;
        self.connection_manager
            .additional_directories(connection_id)
            .await
    }

    pub fn kill_all_processes_on_exit(&self) {
        self.prewarm_pool.abort_and_clear_on_exit();
        self.connection_manager.kill_all_processes_on_exit();
    }

    pub async fn disconnect(
        &self,
        connection_id: AgentConnectionId,
    ) -> AgentResult<AgentConnectionSnapshot> {
        if let Err(err) = self.connection_manager.disconnect(connection_id).await {
            let is_pending_connecting = self
                .state
                .read()
                .await
                .connections
                .get(&connection_id)
                .is_some_and(|c| c.snapshot.status == AgentConnectionStatus::Connecting);
            if !is_pending_connecting {
                return Err(err);
            }
        }

        let (snapshot, affected_sessions, evicted_sessions) = {
            let mut state = self.state.write().await;
            state
                .pending_session_connections
                .retain(|_, cid| *cid != connection_id);
            let snapshot = state
                .connections
                .get_mut(&connection_id)
                .map(|connection| {
                    connection.snapshot.status = AgentConnectionStatus::Disconnected;
                    connection.snapshot.updated_at = Utc::now();
                    connection.snapshot.clone()
                })
                .ok_or_else(|| AgentError::ConnectionNotFound(connection_id.to_string()))?;

            let affected_sessions: Vec<AgentSessionId> = state
                .sessions
                .iter()
                .filter_map(|(sid, session)| {
                    (session.snapshot.connection_id == connection_id).then_some(*sid)
                })
                .collect();
            let has_running_or_queued = affected_sessions.iter().any(|sid| {
                state.sessions.get(sid).is_some_and(|session| {
                    session.snapshot.active_prompt_id.is_some()
                        || !session.snapshot.queued_prompt_ids.is_empty()
                        || session.snapshot.status == AgentSessionStatus::Running
                })
            });
            if has_running_or_queued {
                fail_connection_sessions_locked(
                    &mut state,
                    connection_id,
                    "Agent connection closed before the turn completed.".to_string(),
                );
            }

            for session_id in &affected_sessions {
                self.emit_locked(
                    &mut state,
                    snapshot.workspace_id,
                    snapshot.id,
                    Some(*session_id),
                    AgentEvent::ConnectionStatusChanged {
                        snapshot: snapshot.clone(),
                    },
                );
            }
            self.emit_locked(
                &mut state,
                snapshot.workspace_id,
                snapshot.id,
                None,
                AgentEvent::ConnectionStatusChanged {
                    snapshot: snapshot.clone(),
                },
            );

            let evicted_sessions = prune_settled_history_locked(&mut state);
            (snapshot, affected_sessions, evicted_sessions)
        };
        if !affected_sessions.is_empty() || !evicted_sessions.is_empty() {
            let mut keepalive = self.keepalive_sessions.lock().await;
            for sid in &affected_sessions {
                keepalive.remove(sid);
            }
            for sid in evicted_sessions {
                keepalive.remove(&sid);
            }
        }
        for sid in affected_sessions {
            crate::terminal::agent_terminal_registry()
                .release_all_for_session(sid)
                .await;
        }

        Ok(snapshot)
    }

    /// Reap a short-lived probe/discovery connection and remove it from the
    /// runtime active set instead of retaining a Disconnected history entry.
    pub async fn discard_connection(&self, connection_id: AgentConnectionId) -> AgentResult<()> {
        let manager_result = self.connection_manager.disconnect(connection_id).await;
        let removed_session_ids = {
            let mut state = self.state.write().await;
            let is_pending_connecting = state
                .connections
                .get(&connection_id)
                .is_some_and(|c| c.snapshot.status == AgentConnectionStatus::Connecting);
            if let Err(err) = manager_result
                && !is_pending_connecting
            {
                return Err(err);
            }
            state.connections.remove(&connection_id);
            state
                .pending_session_connections
                .retain(|_, cid| *cid != connection_id);
            let removed_sessions: Vec<AgentSessionId> = state
                .sessions
                .iter()
                .filter_map(|(sid, session)| {
                    (session.snapshot.connection_id == connection_id).then_some(*sid)
                })
                .collect();
            for sid in &removed_sessions {
                state.sessions.remove(sid);
            }
            if !removed_sessions.is_empty() {
                let removed_session_set: HashSet<AgentSessionId> =
                    removed_sessions.iter().copied().collect();
                let removed_prompt_ids: Vec<AgentPromptId> = state
                    .prompts
                    .iter()
                    .filter_map(|(pid, prompt)| {
                        removed_session_set
                            .contains(&prompt.session_id)
                            .then_some(*pid)
                    })
                    .collect();
                for pid in removed_prompt_ids {
                    state.prompts.remove(&pid);
                    state.prompt_blocks.remove(&pid);
                    state.prompt_display_blocks.remove(&pid);
                    state.prompt_options.remove(&pid);
                    state.request_activity.remove(&pid);
                }
            }
            removed_sessions
        };
        if !removed_session_ids.is_empty() {
            let mut keepalive = self.keepalive_sessions.lock().await;
            for sid in removed_session_ids {
                keepalive.remove(&sid);
            }
        }
        Ok(())
    }
}
