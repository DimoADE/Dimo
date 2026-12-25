use super::*;

impl AgentConnectionManager {
    pub async fn resume_session(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        external_session_id: impl Into<String>,
        preferences: crate::SessionControlPreferences,
    ) -> AgentResult<(
        String,
        AgentSessionControlsSnapshot,
        Option<crate::conversation::SessionRecoveryStrategy>,
    )> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::ResumeSession {
                session_id,
                external_session_id: external_session_id.into(),
                preferences,
                result_tx,
            },
        )
        .await?;
        let timeout = self
            .session_prep_timeout_for_connection(connection_id)
            .await;
        await_command_result(
            result_rx,
            timeout,
            "agent connection closed before session resume completed",
            format_session_prep_timeout_error(timeout),
        )
        .await
    }

    pub async fn prepare_session(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        preferences: crate::SessionControlPreferences,
    ) -> AgentResult<(String, AgentSessionControlsSnapshot)> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::PrepareSession {
                session_id,
                preferences,
                result_tx,
            },
        )
        .await?;
        let timeout = self
            .session_prep_timeout_for_connection(connection_id)
            .await;
        await_command_result(
            result_rx,
            timeout,
            "agent connection closed before ACP session preparation completed",
            format_session_prep_timeout_error(timeout),
        )
        .await
    }

    pub async fn discard_session(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
    ) -> AgentResult<()> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::DiscardSession {
                session_id,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime(
                "agent connection closed before prepared session cleanup completed".into(),
            )
        })?
    }

    /// Fork the live ACP session, returning the new (forked) external session id.
    /// Errors if the agent did not advertise `session/fork` support at handshake.
    pub async fn fork_session(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        fork_point: Option<crate::ForkPoint>,
    ) -> AgentResult<String> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::ForkSession {
                session_id,
                fork_point,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before session fork completed".into())
        })?
    }

    pub async fn list_sessions(
        &self,
        connection_id: AgentConnectionId,
        cwd: Option<PathBuf>,
        cursor: Option<String>,
    ) -> AgentResult<AgentSessionListPage> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::ListSessions {
                cwd,
                cursor,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before session list completed".into())
        })?
    }

    pub async fn delete_session(
        &self,
        connection_id: AgentConnectionId,
        external_session_id: impl Into<String>,
    ) -> AgentResult<()> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::DeleteSession {
                external_session_id: external_session_id.into(),
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before session delete completed".into())
        })?
    }

    /// Immediately switch the session's mode via ACP `session/set_mode`
    /// (matched against the modes the agent advertised). Errors while a turn is
    /// in flight — callers keep the choice as a next-turn override instead.
    pub async fn set_session_mode(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        mode_id: impl Into<String>,
    ) -> AgentResult<AgentSessionControlsSnapshot> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::SetSessionMode {
                session_id,
                mode_id: mode_id.into(),
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime(
                "agent connection closed before session mode change completed".into(),
            )
        })?
    }

    /// Immediately change one agent-advertised config option (model, permission
    /// mode, …) via ACP `session/set_config_option`. Same in-flight-turn caveat
    /// as [`Self::set_session_mode`].
    pub async fn set_session_config_option(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        key: impl Into<String>,
        value: serde_json::Value,
    ) -> AgentResult<AgentSessionControlsSnapshot> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::SetSessionConfigOption {
                session_id,
                key: key.into(),
                value,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime(
                "agent connection closed before session config change completed".into(),
            )
        })?
    }

    pub async fn goal_control(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        action: impl Into<String>,
    ) -> AgentResult<crate::GoalControlReceipt> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::GoalControl {
                session_id,
                action: action.into(),
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before goal control completed".into())
        })?
    }

    pub async fn stop_async_task(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        task_id: impl Into<String>,
    ) -> AgentResult<bool> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::StopAsyncTask {
                session_id,
                task_id: task_id.into(),
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before async task stop completed".into())
        })?
    }

    pub async fn disconnect(&self, connection_id: AgentConnectionId) -> AgentResult<()> {
        let connection = self.connections.lock().await.remove(&connection_id);
        let Some(connection) = connection else {
            return Err(AgentError::ConnectionNotFound(connection_id.to_string()));
        };
        self.disconnect_removed_connection(connection_id, connection)
            .await
    }

    async fn disconnect_removed_connection(
        &self,
        connection_id: AgentConnectionId,
        connection: ManagedAgentConnection,
    ) -> AgentResult<()> {
        self.workspace_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&connection_id);
        let is_connecting = *connection.status.lock().unwrap_or_else(|e| e.into_inner())
            == AgentConnectionStatus::Connecting;
        // A closed command channel means the process task is already exiting;
        // it is still safe and necessary to join it. When still in startup
        // handshake (`Connecting`), `cmd_rx` is not polled yet, so skip the
        // join timeout and abort immediately so `ready_rx` wakes without delay.
        if !is_connecting {
            let _ = connection
                .cmd_tx
                .send(AgentConnectionCommand::Disconnect)
                .await;
        }
        let mut task = connection.task;
        let join_result = if is_connecting {
            None
        } else {
            tokio::time::timeout(DISCONNECT_JOIN_TIMEOUT, &mut task)
                .await
                .ok()
        };
        match join_result {
            Some(result) => result.map_err(|error| {
                AgentError::Runtime(format!("agent connection task failed: {error}"))
            }),
            None => {
                task.abort();
                let _ = task.await;
                let _ = connection
                    .child_pid
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                if let Some(job) = connection
                    .process_job
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    let _ = job.terminate();
                }
                let mut session_ids: std::collections::HashSet<AgentSessionId> = connection
                    .session_map
                    .read()
                    .await
                    .keys()
                    .copied()
                    .collect();
                let pending_permissions = {
                    let mut guard = connection.pending_permissions.lock().await;
                    guard.drain().map(|(_, p)| p).collect::<Vec<_>>()
                };
                for pending in pending_permissions {
                    session_ids.insert(pending.session_id);
                    let response = AgentPermissionResponse::Cancelled;
                    let _ = pending.tx.send(response.clone());
                    send_manager_event(
                        &self.event_tx,
                        AgentConnectionManagerEvent {
                            connection_id,
                            session_id: Some(pending.session_id),
                            prompt_id: None,
                            event: AgentEvent::PermissionResponded {
                                permission_id: pending.permission_id,
                                response,
                                auto: false,
                            },
                        },
                    );
                }
                let pending_elicitations = {
                    let mut guard = connection.pending_elicitations.lock().await;
                    guard.drain().map(|(_, p)| p).collect::<Vec<_>>()
                };
                for pending in pending_elicitations {
                    session_ids.insert(pending.session_id);
                    let response = AgentElicitationResponse::Cancel;
                    let _ = pending.tx.send(response.clone());
                    send_manager_event(
                        &self.event_tx,
                        AgentConnectionManagerEvent {
                            connection_id,
                            session_id: Some(pending.session_id),
                            prompt_id: None,
                            event: AgentEvent::ElicitationResponded {
                                elicitation_id: pending.elicitation_id,
                                response,
                            },
                        },
                    );
                }
                if let Some((session_id, prompt_id)) = connection.active_prompt.lock().await.take()
                {
                    session_ids.insert(session_id);
                    send_manager_event(
                        &self.event_tx,
                        AgentConnectionManagerEvent {
                            connection_id,
                            session_id: Some(session_id),
                            prompt_id: Some(prompt_id),
                            event: AgentEvent::Error {
                                error: AgentErrorEvent {
                                    message: CONNECTION_CLOSED_TURN_MESSAGE.to_string(),
                                    code: Some("connection_closed".to_string()),
                                    raw: None,
                                },
                            },
                        },
                    );
                }
                for session_id in session_ids {
                    agent_terminal_registry()
                        .release_all_for_session(session_id)
                        .await;
                }
                Ok(())
            }
        }
    }

    /// Synchronously abort all active connection tasks and force-kill their OS
    /// process trees on application exit.
    pub fn kill_all_processes_on_exit(&self) {
        let mut jobs = Vec::new();
        self.workspace_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        if let Ok(mut connections) = self.connections.try_lock() {
            for (_, connection) in connections.drain() {
                let _ = connection
                    .cmd_tx
                    .try_send(AgentConnectionCommand::Disconnect);
                connection.task.abort();
                if let Ok(mut pid_guard) = connection.child_pid.lock() {
                    let _ = pid_guard.take();
                }
                if let Ok(mut job_guard) = connection.process_job.lock()
                    && let Some(job) = job_guard.take()
                {
                    jobs.push(job);
                }
            }
        }
        for job in jobs {
            let _ = job.terminate();
        }
    }

    pub async fn list_connections(&self) -> Vec<ManagedAgentConnectionSnapshot> {
        self.connections
            .lock()
            .await
            .values()
            .map(|connection| connection.snapshot.clone())
            .collect()
    }

    pub async fn has_connection(&self, connection_id: AgentConnectionId) -> bool {
        self.connections
            .lock()
            .await
            .get(&connection_id)
            .is_some_and(|connection| !connection.task.is_finished())
    }

    /// The ACP session id currently bound to this host conversation, if the
    /// connection is still live and `session/new` / `session/resume` has completed.
    /// An unbound mapping means the next turn must resume the stored external id
    /// on a fresh process — not call `session/new` on a wedged connection.
    pub async fn bound_acp_session_id(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
    ) -> Option<String> {
        let session_map = {
            let connections = self.connections.lock().await;
            let connection = connections.get(&connection_id)?;
            if connection.task.is_finished() {
                return None;
            }
            Arc::clone(&connection.session_map)
        };
        session_map.read().await.get(&session_id).cloned()
    }

    pub async fn touch(&self, connection_id: AgentConnectionId) -> AgentResult<()> {
        let connections = self.connections.lock().await;
        let connection = connections
            .get(&connection_id)
            .ok_or_else(|| AgentError::ConnectionNotFound(connection_id.to_string()))?;
        if connection.task.is_finished() {
            return Err(AgentError::ConnectionNotFound(connection_id.to_string()));
        }
        *connection
            .last_activity
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn last_activity_elapsed(
        &self,
        connection_id: AgentConnectionId,
    ) -> Option<Duration> {
        let connections = self.connections.lock().await;
        let connection = connections.get(&connection_id)?;
        Some(
            connection
                .last_activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .elapsed(),
        )
    }

    #[cfg(test)]
    pub(crate) async fn set_last_activity_elapsed(
        &self,
        connection_id: AgentConnectionId,
        elapsed: Duration,
    ) {
        let connections = self.connections.lock().await;
        if let Some(connection) = connections.get(&connection_id) {
            *connection
                .last_activity
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Instant::now() - elapsed;
        }
    }

    /// Disconnect Ready connections that have been idle past `idle_timeout`.
    /// Skips in-flight turns (including the ADR-0071 cancel window), pending
    /// permission prompts, and connections that are not Ready.
    pub async fn sweep_idle(&self, idle_timeout: Duration) -> usize {
        self.sweep_idle_with_extended(idle_timeout, None).await
    }

    /// Collect `(connection_id, session_id)` pairs whose Anthropic Prompt Cache
    /// is ready for `/compact` warm-preservation while the connection is idle.
    pub async fn collect_idle_compaction_targets(
        &self,
    ) -> Vec<(AgentConnectionId, AgentSessionId)> {
        let candidates = {
            let connections = self.connections.lock().await;
            connections
                .iter()
                .map(|(id, connection)| {
                    (
                        *id,
                        Arc::clone(&connection.status),
                        Arc::clone(&connection.active_prompt),
                        Arc::clone(&connection.pending_permissions),
                        Arc::clone(&connection.pending_elicitations),
                        Arc::clone(&connection.session_map),
                    )
                })
                .collect::<Vec<_>>()
        };

        let now = Utc::now();
        let mut targets = Vec::new();
        for (id, status, active_prompt, pending_permissions, pending_elicitations, session_map) in
            candidates
        {
            if *status.lock().unwrap_or_else(|e| e.into_inner()) != AgentConnectionStatus::Ready {
                continue;
            }
            if active_prompt.lock().await.is_some() {
                continue;
            }
            if !pending_permissions.lock().await.is_empty() {
                continue;
            }
            if !pending_elicitations.lock().await.is_empty() {
                continue;
            }
            let bound_sessions: Vec<AgentSessionId> =
                session_map.read().await.keys().copied().collect();
            for session_id in bound_sessions {
                if let Some(snap) = self.idle_compaction.session_snapshot(session_id.0)
                    && let Some(expires_at) = snap.cache_expires_at
                    && matches!(
                        self.idle_compaction.evaluate_at(
                            session_id.0,
                            snap.estimated_tokens,
                            expires_at,
                            now,
                        ),
                        crate::idle_compaction::CompactionDecision::Compact
                    )
                {
                    targets.push((id, session_id));
                    break;
                }
            }
        }
        targets
    }

    pub async fn touch_connection_activity(&self, connection_id: AgentConnectionId) {
        let connections = self.connections.lock().await;
        if let Some(connection) = connections.get(&connection_id) {
            *connection
                .last_activity
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Instant::now();
        }
    }

    /// Updates `workspace_id` on a live connection (and its runner task) when
    /// a prewarmed standby connection is handed off to a concrete workspace session.
    pub async fn rebind_workspace_id(
        &self,
        connection_id: AgentConnectionId,
        workspace_id: uuid::Uuid,
    ) {
        let mut connections = self.connections.lock().await;
        if let Some(connection) = connections.get_mut(&connection_id) {
            connection.snapshot.workspace_id = workspace_id;
        }
        if let Some(shared_ws) = self
            .workspace_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&connection_id)
            .cloned()
        {
            *shared_ws.lock().unwrap_or_else(|e| e.into_inner()) = workspace_id;
        }
    }
}

/// Snapshot of currently in-flight agent turns and background async tasks across
/// all live connections, used by the desktop daemon to decide whether Electron
/// should detach instead of terminating `dimo-server` on exit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveWorkSummary {
    pub active_turns: usize,
    pub active_async_tasks: usize,
    pub live_connections: usize,
}

impl ActiveWorkSummary {
    pub fn has_active_work(&self) -> bool {
        self.active_turns > 0 || self.active_async_tasks > 0
    }
}

impl AgentConnectionManager {
    /// Returns a non-blocking count of live connections, active in-flight turns,
    /// and non-terminal background async tasks.
    pub async fn active_work_summary(&self) -> ActiveWorkSummary {
        let connections = self.connections.lock().await;
        let mut live_connections = 0usize;
        let mut active_turns = 0usize;
        let mut active_async_tasks = 0usize;
        for connection in connections.values() {
            if connection.task.is_finished() {
                continue;
            }
            live_connections += 1;
            let has_turn = !connection
                .active_prompt
                .try_lock()
                .is_ok_and(|guard| guard.is_none())
                || !connection
                    .pending_session_id
                    .try_lock()
                    .is_ok_and(|guard| guard.is_none())
                || !connection
                    .pending_permissions
                    .try_lock()
                    .is_ok_and(|guard| guard.is_empty())
                || !connection
                    .pending_elicitations
                    .try_lock()
                    .is_ok_and(|guard| guard.is_empty());
            if has_turn {
                active_turns += 1;
            }
            if let Ok(controls) = connection.session_controls.try_read() {
                for state in controls.values() {
                    active_async_tasks += state
                        .async_tasks
                        .iter()
                        .filter(|task| {
                            !crate::async_tasks::async_task_state_is_terminal(&task.state)
                        })
                        .count();
                }
            }
        }
        ActiveWorkSummary {
            active_turns,
            active_async_tasks,
            live_connections,
        }
    }

    /// Samples current slot and memory pressure signals without blocking on any
    /// per-connection async locks.
    pub async fn pressure_snapshot(
        &self,
        standby_slots: usize,
    ) -> crate::idle_sweep::IdlePressureSnapshot {
        let (live_connections, busy_connections) = {
            let connections = self.connections.lock().await;
            let mut live = 0usize;
            let mut busy = 0usize;
            for connection in connections.values() {
                if connection.task.is_finished() {
                    continue;
                }
                live += 1;
                let is_busy = *connection.status.lock().unwrap_or_else(|e| e.into_inner())
                    != AgentConnectionStatus::Ready
                    || !connection
                        .active_prompt
                        .try_lock()
                        .is_ok_and(|guard| guard.is_none())
                    || !connection
                        .pending_session_id
                        .try_lock()
                        .is_ok_and(|guard| guard.is_none())
                    || !connection
                        .pending_permissions
                        .try_lock()
                        .is_ok_and(|guard| guard.is_empty())
                    || !connection
                        .pending_elicitations
                        .try_lock()
                        .is_ok_and(|guard| guard.is_empty());
                if is_busy {
                    busy += 1;
                }
            }
            (live, busy)
        };
        let idle_connections = live_connections
            .saturating_sub(busy_connections)
            .saturating_sub(standby_slots);
        crate::idle_sweep::IdlePressureSnapshot {
            live_connections,
            busy_connections,
            idle_connections,
            standby_slots,
            memory_used_percent: crate::idle_sweep::sample_host_memory_used_percent(),
        }
    }

    /// Same as [`Self::sweep_idle`], but sessions in `extended` use the longer
    /// timeout until the next sweep sees them drop out of that set.
    pub async fn sweep_idle_with_extended(
        &self,
        idle_timeout: Duration,
        extended: Option<(HashSet<AgentSessionId>, Duration)>,
    ) -> usize {
        self.sweep_idle_with_options(IdleSweepOptions {
            idle_timeout,
            extended,
            exclude_connection_ids: HashSet::new(),
            lru_live_connection_cap: None,
        })
        .await
    }

    /// Pressure-aware idle sweeper supporting standby exclusions and LRU shedding
    /// under high slot/memory pressure while never evicting busy connections.
    pub async fn sweep_idle_with_options(&self, options: IdleSweepOptions) -> usize {
        struct SweepCandidate {
            id: AgentConnectionId,
            status: Arc<std::sync::Mutex<AgentConnectionStatus>>,
            active_prompt: Arc<Mutex<Option<(AgentSessionId, AgentPromptId)>>>,
            pending_session_id: Arc<Mutex<Option<AgentSessionId>>>,
            pending_permissions: Arc<Mutex<HashMap<String, PendingPermission>>>,
            pending_elicitations: Arc<Mutex<HashMap<String, PendingElicitation>>>,
            session_map: Arc<RwLock<HashMap<AgentSessionId, String>>>,
            session_controls: Arc<RwLock<HashMap<AgentSessionId, SessionControlState>>>,
            last_activity: Arc<std::sync::Mutex<Instant>>,
        }

        enum EvictionReason {
            TtlExpired(Duration),
            LruPressure { sampled_activity: Instant },
        }

        let mut finished: Vec<(AgentConnectionId, ManagedAgentConnection)> = Vec::new();

        // Phase 1: snapshot candidate Arc handles under the connections lock with
        // ZERO nested `.await` calls so no lock ordering inversion is possible.
        let (total_live_connections, candidates): (usize, Vec<SweepCandidate>) = {
            let mut connections = self.connections.lock().await;
            let finished_ids: Vec<AgentConnectionId> = connections
                .iter()
                .filter_map(|(id, connection)| connection.task.is_finished().then_some(*id))
                .collect();
            for id in finished_ids {
                if let Some(connection) = connections.remove(&id) {
                    finished.push((id, connection));
                }
            }

            let total_live = connections.len();
            let candidates = connections
                .iter()
                .filter(|(id, connection)| {
                    !options.exclude_connection_ids.contains(id)
                        && *connection.status.lock().unwrap_or_else(|e| e.into_inner())
                            == AgentConnectionStatus::Ready
                })
                .map(|(id, connection)| SweepCandidate {
                    id: *id,
                    status: Arc::clone(&connection.status),
                    active_prompt: Arc::clone(&connection.active_prompt),
                    pending_session_id: Arc::clone(&connection.pending_session_id),
                    pending_permissions: Arc::clone(&connection.pending_permissions),
                    pending_elicitations: Arc::clone(&connection.pending_elicitations),
                    session_map: Arc::clone(&connection.session_map),
                    session_controls: Arc::clone(&connection.session_controls),
                    last_activity: Arc::clone(&connection.last_activity),
                })
                .collect();
            (total_live, candidates)
        };

        // Phase 2: evaluate all async predicates (including the global terminal
        // registry) completely unlocked. Active turns, pending approvals, running
        // terminals, and running async tasks are strictly skipped.
        let mut ttl_expired: Vec<(AgentConnectionId, Duration, Duration)> = Vec::new();
        let mut lru_pool: Vec<(AgentConnectionId, bool, Instant, Duration)> = Vec::new();
        for candidate in candidates {
            if *candidate.status.lock().unwrap_or_else(|e| e.into_inner())
                != AgentConnectionStatus::Ready
            {
                continue;
            }
            if candidate.active_prompt.lock().await.is_some() {
                continue;
            }
            if candidate.pending_session_id.lock().await.is_some() {
                continue;
            }
            if !candidate.pending_permissions.lock().await.is_empty() {
                continue;
            }
            if !candidate.pending_elicitations.lock().await.is_empty() {
                continue;
            }

            let bound_sessions: Vec<AgentSessionId> =
                candidate.session_map.read().await.keys().copied().collect();

            let mut has_background_work = false;
            for session_id in &bound_sessions {
                if agent_terminal_registry()
                    .has_running_for_session(*session_id)
                    .await
                {
                    has_background_work = true;
                    break;
                }
            }
            if has_background_work {
                continue;
            }
            {
                let controls = candidate.session_controls.read().await;
                if bound_sessions.iter().any(|session_id| {
                    controls.get(session_id).is_some_and(|state| {
                        state.async_tasks.iter().any(|task| {
                            !crate::async_tasks::async_task_state_is_terminal(&task.state)
                        })
                    })
                }) {
                    continue;
                }
            }

            let (is_hot, timeout) = match &options.extended {
                Some((ids, extended_timeout)) if !ids.is_empty() => {
                    let is_hot = bound_sessions
                        .iter()
                        .any(|session_id| ids.contains(session_id));
                    if is_hot {
                        (true, (*extended_timeout).max(options.idle_timeout))
                    } else {
                        (false, options.idle_timeout)
                    }
                }
                _ => (false, options.idle_timeout),
            };
            let sampled_activity = *candidate
                .last_activity
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let elapsed = sampled_activity.elapsed();
            if elapsed >= timeout {
                ttl_expired.push((candidate.id, timeout, elapsed));
            } else {
                lru_pool.push((candidate.id, is_hot, sampled_activity, elapsed));
            }
        }

        // Order TTL-expired connections LRU-first (oldest activity first).
        ttl_expired.sort_by(|a, b| b.2.cmp(&a.2));
        let mut stale_candidates: Vec<(AgentConnectionId, EvictionReason)> = ttl_expired
            .into_iter()
            .map(|(id, timeout, _)| (id, EvictionReason::TtlExpired(timeout)))
            .collect();

        // Under High pressure, if live connections still exceed the soft cap,
        // shed least-recently-used idle connections (non-hot first, oldest first).
        if let Some(cap) = options.lru_live_connection_cap {
            let remaining_after_ttl = total_live_connections.saturating_sub(stale_candidates.len());
            if remaining_after_ttl > cap {
                let excess = remaining_after_ttl - cap;
                lru_pool.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| b.3.cmp(&a.3)));
                for (id, _, sampled_activity, _) in lru_pool.into_iter().take(excess) {
                    stale_candidates.push((id, EvictionReason::LruPressure { sampled_activity }));
                }
            }
        }

        // Phase 3: re-verify synchronously (using non-blocking `try_lock` /
        // `try_read` so we still never `.await` under `self.connections`) before
        // removing each stale connection.
        let mut stale: Vec<(
            AgentConnectionId,
            ManagedAgentConnectionSnapshot,
            ManagedAgentConnection,
        )> = Vec::new();
        if !stale_candidates.is_empty() {
            let mut connections = self.connections.lock().await;
            for (id, reason) in stale_candidates {
                let Some(connection) = connections.get(&id) else {
                    continue;
                };
                if connection.task.is_finished() {
                    if let Some(dead) = connections.remove(&id) {
                        finished.push((id, dead));
                    }
                    continue;
                }
                if *connection.status.lock().unwrap_or_else(|e| e.into_inner())
                    != AgentConnectionStatus::Ready
                {
                    continue;
                }
                let current_activity = *connection
                    .last_activity
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let activity_still_evictable = match reason {
                    EvictionReason::TtlExpired(timeout) => current_activity.elapsed() >= timeout,
                    EvictionReason::LruPressure { sampled_activity } => {
                        current_activity == sampled_activity
                    }
                };
                let still_idle = activity_still_evictable
                    && connection
                        .active_prompt
                        .try_lock()
                        .is_ok_and(|guard| guard.is_none())
                    && connection
                        .pending_session_id
                        .try_lock()
                        .is_ok_and(|guard| guard.is_none())
                    && connection
                        .pending_permissions
                        .try_lock()
                        .is_ok_and(|guard| guard.is_empty())
                    && connection
                        .pending_elicitations
                        .try_lock()
                        .is_ok_and(|guard| guard.is_empty())
                    && connection
                        .session_controls
                        .try_read()
                        .is_ok_and(|controls| {
                            !controls.values().any(|state| {
                                state.async_tasks.iter().any(|task| task.state == "running")
                            })
                        });
                if !still_idle {
                    continue;
                }
                if let Some(connection) = connections.remove(&id) {
                    let snapshot = connection.snapshot.clone();
                    stale.push((id, snapshot, connection));
                }
            }
        }

        for (connection_id, connection) in finished {
            self.cleanup_dead_connection(connection_id, connection)
                .await;
        }

        let mut disconnected = 0;
        for (connection_id, snapshot, connection) in stale {
            if self
                .disconnect_removed_connection(connection_id, connection)
                .await
                .is_ok()
            {
                disconnected += 1;
                let event_now = Utc::now();
                send_manager_event(
                    &self.event_tx,
                    AgentConnectionManagerEvent {
                        connection_id,
                        session_id: None,
                        prompt_id: None,
                        event: AgentEvent::ConnectionStatusChanged {
                            snapshot: crate::state::AgentConnectionSnapshot {
                                id: snapshot.connection_id,
                                agent_id: snapshot.agent_id,
                                workspace_id: snapshot.workspace_id,
                                status: AgentConnectionStatus::Disconnected,
                                working_dir: snapshot.working_dir.display().to_string(),
                                status_message: None,
                                created_at: event_now,
                                updated_at: event_now,
                            },
                        },
                    },
                );
            }
        }
        disconnected
    }

    async fn cleanup_dead_connection(
        &self,
        connection_id: AgentConnectionId,
        connection: ManagedAgentConnection,
    ) {
        if !connection.task.is_finished() {
            connection.task.abort();
        }
        let _ = connection.task.await;
        let _ = connection
            .child_pid
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(job) = connection
            .process_job
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = job.terminate();
        }
        let mut session_ids: HashSet<AgentSessionId> = connection
            .session_map
            .read()
            .await
            .keys()
            .copied()
            .collect();
        let pending_permissions = {
            let mut guard = connection.pending_permissions.lock().await;
            guard.drain().map(|(_, p)| p).collect::<Vec<_>>()
        };
        for pending in pending_permissions {
            session_ids.insert(pending.session_id);
            let response = AgentPermissionResponse::Cancelled;
            let _ = pending.tx.send(response.clone());
            send_manager_event(
                &self.event_tx,
                AgentConnectionManagerEvent {
                    connection_id,
                    session_id: Some(pending.session_id),
                    prompt_id: None,
                    event: AgentEvent::PermissionResponded {
                        permission_id: pending.permission_id,
                        response,
                        auto: false,
                    },
                },
            );
        }
        let pending_elicitations = {
            let mut guard = connection.pending_elicitations.lock().await;
            guard.drain().map(|(_, p)| p).collect::<Vec<_>>()
        };
        for pending in pending_elicitations {
            session_ids.insert(pending.session_id);
            let response = AgentElicitationResponse::Cancel;
            let _ = pending.tx.send(response.clone());
            send_manager_event(
                &self.event_tx,
                AgentConnectionManagerEvent {
                    connection_id,
                    session_id: Some(pending.session_id),
                    prompt_id: None,
                    event: AgentEvent::ElicitationResponded {
                        elicitation_id: pending.elicitation_id,
                        response,
                    },
                },
            );
        }
        if let Some((session_id, prompt_id)) = connection.active_prompt.lock().await.take() {
            session_ids.insert(session_id);
            send_manager_event(
                &self.event_tx,
                AgentConnectionManagerEvent {
                    connection_id,
                    session_id: Some(session_id),
                    prompt_id: Some(prompt_id),
                    event: AgentEvent::Error {
                        error: AgentErrorEvent {
                            message: CONNECTION_CLOSED_TURN_MESSAGE.to_string(),
                            code: Some("connection_closed".to_string()),
                            raw: None,
                        },
                    },
                },
            );
        }
        for session_id in session_ids {
            agent_terminal_registry()
                .release_all_for_session(session_id)
                .await;
        }
        let status_needs_notify = {
            let mut status = connection.status.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(
                *status,
                AgentConnectionStatus::Disconnected | AgentConnectionStatus::Failed
            ) {
                false
            } else {
                *status = AgentConnectionStatus::Disconnected;
                true
            }
        };
        if status_needs_notify {
            let snapshot = connection.snapshot;
            let event_now = Utc::now();
            send_manager_event(
                &self.event_tx,
                AgentConnectionManagerEvent {
                    connection_id,
                    session_id: None,
                    prompt_id: None,
                    event: AgentEvent::ConnectionStatusChanged {
                        snapshot: crate::state::AgentConnectionSnapshot {
                            id: snapshot.connection_id,
                            agent_id: snapshot.agent_id,
                            workspace_id: snapshot.workspace_id,
                            status: AgentConnectionStatus::Disconnected,
                            working_dir: snapshot.working_dir.display().to_string(),
                            status_message: None,
                            created_at: event_now,
                            updated_at: event_now,
                        },
                    },
                },
            );
        }
    }

    /// Atomically rewind `num_turns` on a flagship native engine connection
    /// (`thread/rollback` on Codex or `session/revert` on Claude).
    pub async fn rollback_turns(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        num_turns: u32,
        checkpoint_point: Option<String>,
        git_ref: Option<String>,
        commit_oid: Option<String>,
    ) -> AgentResult<()> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::RollbackTurns {
                session_id,
                num_turns,
                checkpoint_point,
                git_ref,
                commit_oid,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before rollback completed".into())
        })?
    }

    #[cfg(test)]
    pub(crate) async fn set_connection_status(
        &self,
        connection_id: AgentConnectionId,
        status: AgentConnectionStatus,
    ) {
        let connections = self.connections.lock().await;
        if let Some(connection) = connections.get(&connection_id) {
            *connection.status.lock().unwrap_or_else(|e| e.into_inner()) = status;
        }
    }

    #[cfg(test)]
    pub(crate) async fn set_active_prompt_for_test(
        &self,
        connection_id: AgentConnectionId,
        active: Option<(AgentSessionId, AgentPromptId)>,
    ) {
        let prompt = {
            let connections = self.connections.lock().await;
            connections
                .get(&connection_id)
                .map(|connection| Arc::clone(&connection.active_prompt))
        };
        if let Some(prompt) = prompt {
            *prompt.lock().await = active;
        }
    }

    #[cfg(test)]
    pub(crate) async fn replace_command_sender(
        &self,
        connection_id: AgentConnectionId,
        cmd_tx: mpsc::Sender<AgentConnectionCommand>,
    ) -> mpsc::Sender<AgentConnectionCommand> {
        let mut connections = self.connections.lock().await;
        let connection = connections
            .get_mut(&connection_id)
            .expect("test connection must be registered");
        // Keep the previous sender alive so the connection task stays wedged
        // on its original receiver instead of exiting when this is dropped.
        std::mem::replace(&mut connection.cmd_tx, cmd_tx)
    }

    pub(super) async fn send_command(
        &self,
        connection_id: AgentConnectionId,
        command: AgentConnectionCommand,
    ) -> AgentResult<()> {
        let cmd_tx = {
            let mut connections = self.connections.lock().await;
            match connections.get(&connection_id) {
                None => {
                    return Err(AgentError::ConnectionNotFound(connection_id.to_string()));
                }
                Some(connection) if connection.task.is_finished() => {
                    let dead = connections.remove(&connection_id);
                    drop(connections);
                    if let Some(connection) = dead {
                        self.cleanup_dead_connection(connection_id, connection)
                            .await;
                    }
                    return Err(AgentError::Runtime(
                        "agent connection command channel closed".into(),
                    ));
                }
                Some(connection) => {
                    *connection
                        .last_activity
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Instant::now();
                    connection.cmd_tx.clone()
                }
            }
        };

        if cmd_tx.send(command).await.is_ok() {
            return Ok(());
        }

        let dead = self.connections.lock().await.remove(&connection_id);
        if let Some(connection) = dead {
            self.cleanup_dead_connection(connection_id, connection)
                .await;
        }
        Err(AgentError::Runtime(
            "agent connection command channel closed".into(),
        ))
    }
}
