use std::{path::PathBuf, sync::Arc, time::Duration};

use chrono::Utc;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{
    AgentRuntime, ConnectAgentInput, EnsureAgentSessionInput, ResumeAgentSessionInput,
    connections::env_with_conversation_id,
    state_ops::{
        fail_connection_sessions_locked, is_restorable_acp_session_id,
        is_transient_session_prep_error,
    },
    types::{
        EnsureSessionGuard, EnsureSessionKey, RuntimeSession, RuntimeSessionOwnership,
        SESSION_PREP_MAX_RETRIES, SESSION_PREP_RETRY_BACKOFFS_MS,
    },
};
use crate::{
    AgentConnectionId, AgentError, AgentEvent, AgentId, AgentPreparedSessionSnapshot,
    AgentPromptQueue, AgentResult, AgentSessionControlsSnapshot, AgentSessionId,
    AgentSessionSnapshot, AgentSessionStatus,
};

impl AgentRuntime {
    pub async fn new_session(
        &self,
        connection_id: AgentConnectionId,
        acp_session_id: impl Into<String>,
    ) -> AgentResult<AgentSessionSnapshot> {
        self.new_session_with_id(connection_id, AgentSessionId::new(), acp_session_id)
            .await
    }

    pub async fn new_session_with_id(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        acp_session_id: impl Into<String>,
    ) -> AgentResult<AgentSessionSnapshot> {
        let now = Utc::now();
        let mut state = self.state.write().await;
        let workspace_id = state
            .connections
            .get(&connection_id)
            .map(|connection| connection.snapshot.workspace_id)
            .ok_or_else(|| AgentError::ConnectionNotFound(connection_id.to_string()))?;
        let snapshot = AgentSessionSnapshot {
            id: session_id,
            connection_id,
            acp_session_id: acp_session_id.into(),
            status: AgentSessionStatus::Ready,
            active_prompt_id: None,
            queued_prompt_ids: Vec::new(),
            created_at: now,
            updated_at: now,
        };

        state.pending_session_connections.remove(&snapshot.id);
        state.sessions.insert(
            snapshot.id,
            RuntimeSession {
                snapshot: snapshot.clone(),
                queue: AgentPromptQueue::default(),
                ownership: RuntimeSessionOwnership::Owned,
                controls: AgentSessionControlsSnapshot::default(),
            },
        );
        self.emit_locked(
            &mut state,
            workspace_id,
            connection_id,
            Some(snapshot.id),
            AgentEvent::SessionCreated {
                snapshot: snapshot.clone(),
            },
        );
        Ok(snapshot)
    }

    /// Record a live ACP mapping after the agent process actually created or
    /// restored the session. Must not be used to inject a persisted id onto a
    /// freshly spawned process — that skips `session/resume` and yields
    /// `unknown session id` on the next prompt.
    #[cfg(test)]
    pub(crate) async fn bind_live_acp_session(
        &self,
        session_id: AgentSessionId,
        acp_session_id: String,
    ) {
        let Some(connection_id) = self.live_connection_id(session_id).await else {
            return;
        };
        self.connection_manager
            .bind_known_acp_session(connection_id, session_id, acp_session_id)
            .await;
    }

    pub async fn ensure_session(
        &self,
        input: EnsureAgentSessionInput,
    ) -> AgentResult<AgentSessionSnapshot> {
        let key = EnsureSessionKey {
            session_id: input.session_id,
        };
        let session_lock = {
            let mut locks = self.session_locks.lock().await;
            Arc::clone(
                locks
                    .entry(key.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        // `lock_owned` consumes the Arc so the map holds the only other reference.
        // The guard prunes its map entry on drop — without that, `session_locks` grew
        // one mutex per conversation for the process's lifetime (ADR-0061 §3).
        let _ensure_guard = EnsureSessionGuard {
            locks: Arc::clone(&self.session_locks),
            key,
            guard: Some(session_lock.lock_owned().await),
        };

        let existing_session = self
            .state
            .read()
            .await
            .sessions
            .get(&input.session_id)
            .map(|session| session.snapshot.clone());
        let previous_connection_id = existing_session
            .as_ref()
            .map(|session| session.connection_id);

        if let Some(existing_session) = existing_session {
            if self
                .session_connection_is_reusable(&existing_session, &input)
                .await
            {
                let _ = self
                    .connection_manager
                    .set_additional_directories(
                        existing_session.connection_id,
                        input.additional_directories,
                    )
                    .await;
                return Ok(existing_session);
            }
            // A Ready-looking leftover from cancel-without-ack is dirty: its
            // command loop is still waiting for session/cancel and will not
            // read the next Prompt/Resume. Drop it so 继续 can session/load
            // this conversation's ACP id on a fresh process (ADR-0071).
            let _ = self.disconnect(existing_session.connection_id).await;
            // The old process will never ack session/cancel. Finalize those
            // prompts so the rebound connection can start a new turn instead
            // of queuing behind a Cancelling prompt that never settles.
            {
                let mut state = self.state.write().await;
                fail_connection_sessions_locked(
                    &mut state,
                    existing_session.connection_id,
                    "ACP connection replaced before the previous turn settled".to_string(),
                );
                if let Some(session) = state.sessions.get_mut(&input.session_id) {
                    session.snapshot.status = AgentSessionStatus::Ready;
                }
            }
        }

        // A connection serves exactly one conversation. `run_prompt` owns the
        // connection's command loop for the whole turn, so two conversations sharing
        // one connection serialize behind each other: the second `Prompt` command
        // cannot be served and its Turn never settles, while their `session/update`
        // streams interleave on the same process. Always start a fresh connection
        // instead of adopting another conversation's (ADR-0069).
        let connection_id = self
            .connect_for_session(
                input.session_id,
                ConnectAgentInput {
                    agent_id: input.agent_id,
                    launch_lock: input.launch_lock,
                    workspace_id: input.workspace_id,
                    working_dir: input.working_dir,
                    additional_directories: input.additional_directories,
                    auto_approve_mode: input.auto_approve_mode,
                    env: env_with_conversation_id(input.env, input.session_id),
                },
            )
            .await?
            .id;

        let rebound = {
            let mut state = self.state.write().await;
            if let Some(existing) = state.sessions.get_mut(&input.session_id) {
                existing.snapshot.connection_id = connection_id;
                existing.snapshot.acp_session_id = input.acp_session_id.clone();
                existing.snapshot.status = AgentSessionStatus::Ready;
                existing.snapshot.updated_at = Utc::now();
                let snapshot = existing.snapshot.clone();
                state.pending_session_connections.remove(&input.session_id);
                Some(snapshot)
            } else {
                None
            }
        };
        if let Some(previous_connection_id) = previous_connection_id
            && previous_connection_id != connection_id
        {
            self.reap_unreferenced_connection(previous_connection_id)
                .await;
        }
        if let Some(rebound) = rebound {
            return Ok(rebound);
        }

        self.new_session_with_id(connection_id, input.session_id, input.acp_session_id)
            .await
    }

    /// Establish the concrete ACP session now and retain it for the future
    /// conversation whose UUID equals `input.session_id`.
    pub async fn prepare_session(
        &self,
        input: EnsureAgentSessionInput,
    ) -> AgentResult<AgentPreparedSessionSnapshot> {
        if is_restorable_acp_session_id(&input.acp_session_id) {
            return Err(AgentError::Runtime(
                "conversation already has a restorable ACP session; resume instead of session/new"
                    .into(),
            ));
        }
        let already_registered = self
            .state
            .read()
            .await
            .sessions
            .contains_key(&input.session_id);
        let mut attempt = 0usize;
        let (session, acp_session_id, controls) = loop {
            let session = match self.ensure_session(input.clone()).await {
                Ok(session) => session,
                Err(error)
                    if attempt < SESSION_PREP_MAX_RETRIES
                        && is_transient_session_prep_error(&error) =>
                {
                    let backoff_ms = SESSION_PREP_RETRY_BACKOFFS_MS[attempt];
                    attempt += 1;
                    tracing::warn!(
                        attempt,
                        max_retries = SESSION_PREP_MAX_RETRIES,
                        backoff_ms,
                        agent_id = %input.agent_id,
                        session_id = %input.session_id.0,
                        error = %error,
                        "transient failure while connecting agent for session preparation; retrying"
                    );
                    if self.driver_enabled {
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            if !already_registered
                && let Some(stored) = self.state.write().await.sessions.get_mut(&session.id)
            {
                // Mark ownership before the ACP request so a failed/aborted
                // preparation can still be cleaned up as a draft session.
                stored.ownership = RuntimeSessionOwnership::Prepared;
            }
            match self
                .connection_manager
                .prepare_session(session.connection_id, session.id, input.preferences.clone())
                .await
            {
                Ok((acp_session_id, controls)) => break (session, acp_session_id, controls),
                Err(error)
                    if attempt < SESSION_PREP_MAX_RETRIES
                        && is_transient_session_prep_error(&error) =>
                {
                    let backoff_ms = SESSION_PREP_RETRY_BACKOFFS_MS[attempt];
                    attempt += 1;
                    tracing::warn!(
                        attempt,
                        max_retries = SESSION_PREP_MAX_RETRIES,
                        backoff_ms,
                        agent_id = %input.agent_id,
                        session_id = %session.id.0,
                        connection_id = %session.connection_id.0,
                        error = %error,
                        "transient failure during session preparation; retiring connection and retrying"
                    );
                    self.retire_failed_connection(session.connection_id, &error)
                        .await;
                    if self.driver_enabled {
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                    }
                    continue;
                }
                Err(error) => {
                    if !already_registered {
                        let _ = self.discard_prepared_session(session.id).await;
                    }
                    if is_transient_session_prep_error(&error) {
                        self.retire_failed_connection(session.connection_id, &error)
                            .await;
                    }
                    return Err(error);
                }
            }
        };

        let mut state = self.state.write().await;
        let stored = state
            .sessions
            .get_mut(&session.id)
            .ok_or_else(|| AgentError::SessionNotFound(session.id.to_string()))?;
        stored.snapshot.acp_session_id = acp_session_id.clone();
        stored.snapshot.updated_at = Utc::now();
        stored.controls = controls.clone();
        let snapshot = stored.snapshot.clone();
        drop(state);
        if is_restorable_acp_session_id(&acp_session_id) {
            self.connection_manager
                .bind_known_acp_session(snapshot.connection_id, snapshot.id, acp_session_id)
                .await;
        }
        Ok(AgentPreparedSessionSnapshot {
            session: snapshot,
            controls,
            stale_default_ids: None,
        })
    }

    /// Bind ACP `session/new` on a connection that is already initialize-Ready.
    ///
    /// Delegation `spawn` only `connect`s so the broker can cancel during setup.
    /// `connect` does not bind a session (ADR-0081); Prompt then fails with
    /// `AcpSessionNotBound`. Passing the child conversation UUID as the ACP id is
    /// also not a bind — that id is restorable, so `prepare_session` would refuse
    /// it. This method registers an empty ACP id on `connection_id` and prepares
    /// on that live process instead of spawning a second one.
    pub async fn prepare_session_on_connection(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        preferences: crate::SessionControlPreferences,
    ) -> AgentResult<AgentPreparedSessionSnapshot> {
        let (agent_id, workspace_id, working_dir, launch_lock, auto_approve_mode, env) = {
            let state = self.state.read().await;
            let connection = state
                .connections
                .get(&connection_id)
                .ok_or_else(|| AgentError::ConnectionNotFound(connection_id.to_string()))?;
            (
                connection.snapshot.agent_id.clone(),
                connection.snapshot.workspace_id,
                PathBuf::from(&connection.snapshot.working_dir),
                connection.launch.launch_lock.clone(),
                connection.launch.auto_approve_mode,
                connection.launch.env.clone(),
            )
        };
        let existing_additional_directories = self
            .connection_manager
            .additional_directories(connection_id)
            .await
            .unwrap_or_default();
        if !self.state.read().await.sessions.contains_key(&session_id) {
            self.new_session_with_id(connection_id, session_id, String::new())
                .await?;
        }
        self.prepare_session(EnsureAgentSessionInput {
            agent_id,
            launch_lock,
            workspace_id,
            working_dir,
            additional_directories: existing_additional_directories,
            session_id,
            acp_session_id: String::new(),
            auto_approve_mode,
            env,
            preferences,
        })
        .await
    }

    /// Mark a prepared session as owned by a persisted conversation. Cleanup
    /// requests from the creation form become no-ops after this point. The ACP
    /// controls were first emitted before the Conversation row existed, so
    /// publish the retained snapshot again now that it can be projected.
    pub async fn commit_prepared_session(&self, session_id: AgentSessionId) {
        let mut state = self.state.write().await;
        let Some((connection_id, controls)) = state.sessions.get_mut(&session_id).map(|session| {
            session.ownership = RuntimeSessionOwnership::Owned;
            (session.snapshot.connection_id, session.controls.clone())
        }) else {
            return;
        };
        Self::emit_with_parts_locked(
            &mut state,
            self.event_sink.as_ref(),
            &self.event_tx,
            connection_id,
            Some(session_id),
            AgentEvent::SessionModes {
                modes: controls.modes,
                current: controls.current_mode,
            },
        );
        Self::emit_with_parts_locked(
            &mut state,
            self.event_sink.as_ref(),
            &self.event_tx,
            connection_id,
            Some(session_id),
            AgentEvent::SessionConfigOptions {
                options: controls.config_options,
            },
        );
        if controls.goal.is_some() || controls.goal_actions.is_some() {
            Self::emit_with_parts_locked(
                &mut state,
                self.event_sink.as_ref(),
                &self.event_tx,
                connection_id,
                Some(session_id),
                AgentEvent::GoalUpdated {
                    goal: controls.goal,
                    goal_actions: controls.goal_actions,
                },
            );
        }
        if !controls.async_tasks.is_empty() {
            Self::emit_with_parts_locked(
                &mut state,
                self.event_sink.as_ref(),
                &self.event_tx,
                connection_id,
                Some(session_id),
                AgentEvent::AsyncTasksUpdated {
                    tasks: controls.async_tasks,
                },
            );
        }
        if controls.prompt_suggestion.is_some() {
            Self::emit_with_parts_locked(
                &mut state,
                self.event_sink.as_ref(),
                &self.event_tx,
                connection_id,
                Some(session_id),
                AgentEvent::PromptSuggestionUpdated {
                    suggestion: controls.prompt_suggestion,
                },
            );
        }
    }

    /// Atomically reserve the exact draft Session a caller is about to persist.
    /// Form cleanup becomes a no-op after this boundary, including while the
    /// database work is awaiting. Reclaiming is idempotent so a failed database
    /// write can be retried with the same prepared Session.
    pub async fn claim_prepared_session(
        &self,
        session_id: AgentSessionId,
        workspace_id: Uuid,
        agent_id: AgentId,
    ) -> AgentResult<AgentSessionSnapshot> {
        let mut state = self.state.write().await;
        let session = state
            .sessions
            .get(&session_id)
            .ok_or_else(|| AgentError::SessionNotFound(session_id.to_string()))?;
        if !matches!(
            session.ownership,
            RuntimeSessionOwnership::Prepared | RuntimeSessionOwnership::Claimed
        ) {
            return Err(AgentError::Runtime(format!(
                "session {session_id} is not an uncommitted prepared session"
            )));
        }
        let connection = state
            .connections
            .get(&session.snapshot.connection_id)
            .ok_or_else(|| {
                AgentError::ConnectionNotFound(session.snapshot.connection_id.to_string())
            })?;
        if connection.snapshot.workspace_id != workspace_id
            || connection.snapshot.agent_id != agent_id
        {
            return Err(AgentError::Runtime(format!(
                "prepared session {session_id} does not match the selected Workspace and Agent"
            )));
        }
        let snapshot = session.snapshot.clone();
        state
            .sessions
            .get_mut(&session_id)
            .expect("prepared session was validated while holding the runtime lock")
            .ownership = RuntimeSessionOwnership::Claimed;
        Ok(snapshot)
    }

    pub async fn discard_prepared_session(&self, session_id: AgentSessionId) -> AgentResult<()> {
        let session = self.state.read().await.sessions.get(&session_id).cloned();
        let Some(session) = session else {
            return Ok(());
        };
        if session.ownership != RuntimeSessionOwnership::Prepared {
            return Ok(());
        }
        let connection_id = session.snapshot.connection_id;
        self.connection_manager
            .discard_session(connection_id, session_id)
            .await?;
        let should_reap = {
            let mut state = self.state.write().await;
            match state.sessions.get(&session_id) {
                Some(session) if session.ownership != RuntimeSessionOwnership::Prepared => {
                    // Claimed or owned while session/close ran. Form cleanup must
                    // not delete a session the host has already persisted.
                    return Ok(());
                }
                Some(_) => {
                    state.sessions.remove(&session_id);
                }
                None => {}
            }
            !state
                .sessions
                .values()
                .any(|session| session.snapshot.connection_id == connection_id)
        };
        if should_reap {
            let disconnected = self.connection_manager.disconnect(connection_id).await;
            self.state.write().await.connections.remove(&connection_id);
            disconnected?;
        }
        Ok(())
    }

    pub async fn resume_session(
        &self,
        input: ResumeAgentSessionInput,
    ) -> AgentResult<(
        AgentSessionSnapshot,
        Option<crate::conversation::SessionRecoveryStrategy>,
    )> {
        let ensure_input = EnsureAgentSessionInput {
            agent_id: input.agent_id.clone(),
            launch_lock: input.launch_lock.clone(),
            workspace_id: input.workspace_id,
            working_dir: input.working_dir.clone(),
            additional_directories: input.additional_directories.clone(),
            session_id: input.session_id,
            acp_session_id: input.external_session_id.clone(),
            auto_approve_mode: input.auto_approve_mode,
            env: input.env.clone(),
            preferences: input.preferences.clone(),
        };
        let mut attempt = 0usize;
        let (acp_session_id, controls, restore_strategy) = loop {
            let session = match self.ensure_session(ensure_input.clone()).await {
                Ok(session) => session,
                Err(error)
                    if attempt < SESSION_PREP_MAX_RETRIES
                        && is_transient_session_prep_error(&error) =>
                {
                    let backoff_ms = SESSION_PREP_RETRY_BACKOFFS_MS[attempt];
                    attempt += 1;
                    tracing::warn!(
                        attempt,
                        max_retries = SESSION_PREP_MAX_RETRIES,
                        backoff_ms,
                        agent_id = %input.agent_id,
                        session_id = %input.session_id.0,
                        error = %error,
                        "transient failure while connecting agent for session resume; retrying"
                    );
                    if self.driver_enabled {
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            match self
                .connection_manager
                .resume_session(
                    session.connection_id,
                    input.session_id,
                    input.external_session_id.clone(),
                    input.preferences.clone(),
                )
                .await
            {
                Ok(restored) => break restored,
                Err(error)
                    if attempt < SESSION_PREP_MAX_RETRIES
                        && is_transient_session_prep_error(&error) =>
                {
                    let backoff_ms = SESSION_PREP_RETRY_BACKOFFS_MS[attempt];
                    attempt += 1;
                    tracing::warn!(
                        attempt,
                        max_retries = SESSION_PREP_MAX_RETRIES,
                        backoff_ms,
                        agent_id = %input.agent_id,
                        session_id = %input.session_id.0,
                        connection_id = %session.connection_id.0,
                        error = %error,
                        "transient failure during session resume; retiring connection and retrying"
                    );
                    self.retire_failed_connection(session.connection_id, &error)
                        .await;
                    if self.driver_enabled {
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                    }
                    continue;
                }
                Err(error) => {
                    if is_transient_session_prep_error(&error) {
                        self.retire_failed_connection(session.connection_id, &error)
                            .await;
                    }
                    return Err(error);
                }
            }
        };

        let mut state = self.state.write().await;
        let Some(session_state) = state.sessions.get_mut(&input.session_id) else {
            return Err(AgentError::SessionNotFound(input.session_id.to_string()));
        };
        session_state.snapshot.acp_session_id = acp_session_id;
        session_state.snapshot.status = AgentSessionStatus::Ready;
        session_state.snapshot.updated_at = Utc::now();
        session_state.controls = controls;
        Ok((session_state.snapshot.clone(), restore_strategy))
    }

    /// Fork the live ACP session behind `session_id` (P1-4). Returns the new
    /// forked external session id (the agent branched its context). Errors when
    /// the session has no live connection or the agent doesn't support fork —
    /// the caller then falls back to a context-free (import-semantics) branch.
    pub async fn fork_session(
        &self,
        session_id: AgentSessionId,
        fork_point: Option<crate::ForkPoint>,
    ) -> AgentResult<String> {
        let connection_id = {
            let state = self.state.read().await;
            state
                .sessions
                .get(&session_id)
                .map(|session| session.snapshot.connection_id)
        };
        let Some(connection_id) = connection_id else {
            return Err(AgentError::SessionNotFound(session_id.to_string()));
        };
        self.connection_manager
            .fork_session(connection_id, session_id, fork_point)
            .await
    }

    /// Atomically rewind `num_turns` (or to `checkpoint_point`) on a live native
    /// engine session (`thread/rollback` on Codex or `session/revert` on Claude).
    pub async fn rollback_turns(
        &self,
        session_id: AgentSessionId,
        num_turns: u32,
        checkpoint_point: Option<String>,
        git_ref: Option<String>,
        commit_oid: Option<String>,
    ) -> AgentResult<()> {
        let connection_id = {
            let state = self.state.read().await;
            state
                .sessions
                .get(&session_id)
                .map(|session| session.snapshot.connection_id)
        };
        let Some(connection_id) = connection_id else {
            return Err(AgentError::SessionNotFound(session_id.to_string()));
        };
        self.connection_manager
            .rollback_turns(
                connection_id,
                session_id,
                num_turns,
                checkpoint_point,
                git_ref,
                commit_oid,
            )
            .await
    }

    pub async fn list_agent_sessions(
        &self,
        connection_id: AgentConnectionId,
        cwd: Option<PathBuf>,
        cursor: Option<String>,
    ) -> AgentResult<crate::AgentSessionListPage> {
        self.connection_manager
            .list_sessions(connection_id, cwd, cursor)
            .await
    }

    /// Delete only the Agent-owned ACP session. Dimo conversation rows and
    /// durable event logs are intentionally outside this protocol operation.
    pub async fn delete_agent_session(
        &self,
        connection_id: AgentConnectionId,
        external_session_id: impl Into<String>,
    ) -> AgentResult<()> {
        self.connection_manager
            .delete_session(connection_id, external_session_id)
            .await
    }
}
