use std::{collections::HashSet, sync::Arc, time::Duration};

use chrono::Utc;
use tokio::sync::{Mutex, RwLock, broadcast};
use uuid::Uuid;

use super::{
    AgentRuntime, RuntimeEventSink,
    state_ops::{
        fail_connection_sessions_locked, fail_prompt_locked,
        is_connection_loss_during_session_preparation, is_restorable_acp_session_id,
        prune_settled_history_locked, touch_session_ids,
    },
    types::{MAX_RECENT_EVENTS, PromptDispatchOptions, RuntimeState},
};
use crate::{
    AgentConnectionId, AgentConnectionManager, AgentConnectionManagerEvent, AgentContentBlock,
    AgentErrorEvent, AgentEvent, AgentEventEnvelope, AgentPromptId, AgentPromptSnapshot,
    AgentPromptStatus, AgentSessionId, AgentSessionStatus, QueueTransition,
    state::AgentConnectionStatus,
};

impl AgentRuntime {
    /// Bumps activity for on-screen conversations. No status event is emitted.
    pub(super) fn spawn_keepalive_touch(
        sessions: Arc<Mutex<HashSet<AgentSessionId>>>,
        state: Arc<RwLock<RuntimeState>>,
        manager: Arc<AgentConnectionManager>,
        interval: Duration,
    ) {
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let ids: Vec<AgentSessionId> = sessions.lock().await.iter().copied().collect();
                touch_session_ids(&state, &manager, ids).await;
            }
        });
    }

    pub(super) async fn dispatch_idle_compactions(
        state: &Arc<RwLock<RuntimeState>>,
        connection_manager: &Arc<AgentConnectionManager>,
    ) {
        let targets = connection_manager.collect_idle_compaction_targets().await;
        for (connection_id, session_id) in targets {
            let prompt_id = {
                let mut state = state.write().await;
                let Some(session) = state.sessions.get_mut(&session_id) else {
                    continue;
                };
                if session.snapshot.connection_id != connection_id
                    || session.queue.active().is_some()
                    || !session.queue.queued().is_empty()
                {
                    continue;
                }
                let now = Utc::now();
                let prompt_id = AgentPromptId::new();
                if !matches!(
                    session.queue.submit(prompt_id),
                    QueueTransition::Started { .. }
                ) {
                    continue;
                }
                session.snapshot.active_prompt_id = session.queue.active();
                session.snapshot.queued_prompt_ids = session.queue.queued();
                session.snapshot.status = AgentSessionStatus::Running;
                session.snapshot.updated_at = now;
                let prompt = AgentPromptSnapshot {
                    id: prompt_id,
                    session_id,
                    status: AgentPromptStatus::Running,
                    text_preview: "/compact".to_string(),
                    created_at: now,
                    updated_at: now,
                };
                state.prompts.insert(prompt_id, prompt);
                state.background_compactions.insert(prompt_id);
                prompt_id
            };

            connection_manager
                .touch_connection_activity(connection_id)
                .await;
            if let Err(error) = connection_manager
                .send_prompt_with_display_blocks(
                    connection_id,
                    session_id,
                    prompt_id,
                    vec![AgentContentBlock::Text {
                        text: "/compact".to_string(),
                    }],
                    None,
                    None,
                    Vec::new(),
                )
                .await
            {
                let next_prompt = {
                    let mut state = state.write().await;
                    state.background_compactions.remove(&prompt_id);
                    fail_prompt_locked(&mut state, session_id, prompt_id, error.to_string());
                    state
                        .sessions
                        .get(&session_id)
                        .and_then(|session| session.queue.active())
                        .filter(|next_id| *next_id != prompt_id)
                        .and_then(|next_id| {
                            let blocks = state.prompt_blocks.get(&next_id).cloned()?;
                            let display_blocks = state.prompt_display_blocks.get(&next_id).cloned();
                            let options = state
                                .prompt_options
                                .get(&next_id)
                                .cloned()
                                .unwrap_or_default();
                            Some((next_id, blocks, display_blocks, options))
                        })
                };
                if let Some((next_id, blocks, display_blocks, options)) = next_prompt {
                    let _ = connection_manager
                        .send_prompt_with_display_blocks(
                            connection_id,
                            session_id,
                            next_id,
                            blocks,
                            display_blocks,
                            options.mode_override,
                            options.config_overrides,
                        )
                        .await;
                }
            }
        }
    }

    pub(super) fn spawn_manager_event_pump(
        state: Arc<RwLock<RuntimeState>>,
        connection_manager: Arc<AgentConnectionManager>,
        prewarm_pool: Arc<super::prewarm::AgentPrewarmPool>,
        event_sink: Arc<dyn RuntimeEventSink>,
        event_tx: broadcast::Sender<AgentEventEnvelope>,
        mut manager_event_rx: crate::manager::ManagerEventReceiver,
    ) {
        tokio::spawn(async move {
            while let Some(manager_event) = manager_event_rx.recv().await {
                if prewarm_pool.contains_connection(manager_event.connection_id) {
                    if let AgentEvent::ConnectionStatusChanged { snapshot } = &manager_event.event
                        && matches!(
                            snapshot.status,
                            AgentConnectionStatus::Disconnected | AgentConnectionStatus::Failed
                        )
                    {
                        prewarm_pool.remove_dead_connection(manager_event.connection_id);
                    }
                    continue;
                }
                let (next_prompt, envelope, activity_envelope, connection_envelopes) = {
                    let mut state = state.write().await;
                    if manager_event
                        .session_id
                        .and_then(|id| state.sessions.get(&id))
                        .is_some_and(|session| {
                            session.snapshot.connection_id != manager_event.connection_id
                        })
                    {
                        continue;
                    }
                    let active_before =
                        Self::active_prompt_for_manager_event_locked(&state, &manager_event);
                    if manager_event.prompt_id.is_some() && manager_event.prompt_id != active_before
                    {
                        continue;
                    }
                    if let AgentEvent::PromptFinished { finished } = &manager_event.event
                        && Some(finished.prompt_id) != active_before
                    {
                        continue;
                    }
                    let is_background_compaction =
                        active_before.is_some_and(|id| state.background_compactions.contains(&id));
                    let activity = crate::request_status::activity_for_event(&manager_event.event);
                    if matches!(manager_event.event, AgentEvent::RequestActivity { .. })
                        && manager_event.prompt_id != active_before
                    {
                        continue;
                    }
                    if matches!(manager_event.event, AgentEvent::RequestActivity { .. })
                        && active_before
                            .and_then(|id| state.prompts.get(&id))
                            .is_some_and(|p| matches!(p.status, AgentPromptStatus::Cancelling))
                    {
                        continue;
                    }
                    let stranded_disconnect_sessions: Vec<(AgentSessionId, String)> =
                        if let AgentEvent::ConnectionStatusChanged { snapshot } =
                            &manager_event.event
                            && matches!(
                                snapshot.status,
                                AgentConnectionStatus::Disconnected | AgentConnectionStatus::Failed
                            )
                        {
                            let reason = snapshot
                                .status_message
                                .clone()
                                .filter(|m| !m.trim().is_empty())
                                .unwrap_or_else(|| {
                                    "Agent connection closed before the turn completed.".to_string()
                                });
                            state
                                .sessions
                                .iter()
                                .filter(|(_, session)| {
                                    session.snapshot.connection_id == manager_event.connection_id
                                        && session.snapshot.active_prompt_id.is_some()
                                })
                                .map(|(id, _)| (*id, reason.clone()))
                                .collect()
                        } else {
                            Vec::new()
                        };
                    Self::apply_manager_event_locked(&mut state, &manager_event);
                    let mut connection_envelopes = Vec::new();
                    if manager_event.session_id.is_none()
                        && matches!(
                            manager_event.event,
                            AgentEvent::ConnectionStatusChanged { .. }
                        )
                    {
                        let sessions: Vec<_> = state
                            .sessions
                            .iter()
                            .filter_map(|(id, session)| {
                                (session.snapshot.connection_id == manager_event.connection_id)
                                    .then_some(*id)
                            })
                            .collect();
                        for session in sessions {
                            connection_envelopes.push(Self::queue_envelope_locked(
                                &mut state,
                                manager_event.connection_id,
                                Some(session),
                                manager_event.event.clone(),
                            ));
                        }
                    }
                    for (session, reason) in stranded_disconnect_sessions {
                        connection_envelopes.push(Self::queue_envelope_locked(
                            &mut state,
                            manager_event.connection_id,
                            Some(session),
                            AgentEvent::Error {
                                error: AgentErrorEvent {
                                    message: reason,
                                    code: Some("connection_closed".to_string()),
                                    raw: None,
                                },
                            },
                        ));
                    }
                    let next_prompt = Self::prompt_to_dispatch_after_manager_event_locked(
                        &state,
                        &manager_event,
                        active_before,
                    );
                    if is_background_compaction {
                        if let Some(prompt_id) = active_before
                            && state.prompts.get(&prompt_id).is_some_and(|p| {
                                matches!(
                                    p.status,
                                    AgentPromptStatus::Completed { .. }
                                        | AgentPromptStatus::Failed { .. }
                                )
                            })
                        {
                            state.request_activity.remove(&prompt_id);
                            state.background_compactions.remove(&prompt_id);
                        }
                        (next_prompt, None, None, connection_envelopes)
                    } else {
                        // Persist/broadcast after releasing the runtime lock. Holding
                        // `state.write()` while the persist sink blocked deadlocked
                        // every concurrent session's ACP read loop at "生成中".
                        let explicit_activity =
                            matches!(manager_event.event, AgentEvent::RequestActivity { .. });
                        let envelope = Self::queue_envelope_locked(
                            &mut state,
                            manager_event.connection_id,
                            manager_event.session_id,
                            manager_event.event,
                        );
                        let activity_envelope =
                            if let (Some(prompt_id), Some(activity)) = (active_before, activity) {
                                let now = Utc::now();
                                let previous = state.request_activity.get(&prompt_id);
                                let cancelling = previous.is_some_and(|(held, _)| {
                                    held.phase == crate::request_status::RequestPhase::Cancelling
                                });
                                let changed = previous.is_none_or(|(held, at)| {
                                    held != &activity
                                        || now.signed_duration_since(*at).num_seconds() >= 5
                                });
                                if changed
                                    && (!cancelling
                                        || activity.phase
                                            == crate::request_status::RequestPhase::Cancelling)
                                {
                                    state
                                        .request_activity
                                        .insert(prompt_id, (activity.clone(), now));
                                    (!explicit_activity).then(|| {
                                        Self::queue_envelope_locked(
                                            &mut state,
                                            manager_event.connection_id,
                                            manager_event.session_id,
                                            AgentEvent::RequestActivity {
                                                prompt_id,
                                                activity,
                                            },
                                        )
                                    })
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                        if let Some(prompt_id) = active_before
                            && state.prompts.get(&prompt_id).is_some_and(|p| {
                                matches!(
                                    p.status,
                                    AgentPromptStatus::Completed { .. }
                                        | AgentPromptStatus::Failed { .. }
                                )
                            })
                        {
                            state.request_activity.remove(&prompt_id);
                        }
                        (
                            next_prompt,
                            Some(envelope),
                            activity_envelope,
                            connection_envelopes,
                        )
                    }
                };
                for envelope in connection_envelopes {
                    Self::dispatch_envelope(&*event_sink, &event_tx, envelope);
                }
                if let Some(envelope) = envelope {
                    Self::dispatch_envelope(&*event_sink, &event_tx, envelope);
                }
                if let Some(envelope) = activity_envelope {
                    Self::dispatch_envelope(&*event_sink, &event_tx, envelope);
                }

                if let Some((session_id, prompt_id, blocks, display_blocks, options)) = next_prompt
                    && let Err(error) = connection_manager
                        .send_prompt_with_display_blocks(
                            manager_event.connection_id,
                            session_id,
                            prompt_id,
                            blocks,
                            display_blocks,
                            options.mode_override,
                            options.config_overrides,
                        )
                        .await
                {
                    let mut state = state.write().await;
                    if is_connection_loss_during_session_preparation(&error) {
                        fail_connection_sessions_locked(
                            &mut state,
                            manager_event.connection_id,
                            error.to_string(),
                        );
                    } else {
                        fail_prompt_locked(&mut state, session_id, prompt_id, error.to_string());
                    }
                    let envelope = Self::queue_envelope_locked(
                        &mut state,
                        manager_event.connection_id,
                        Some(session_id),
                        AgentEvent::Error {
                            error: AgentErrorEvent {
                                message: error.to_string(),
                                code: error.turn_failure_code().map(str::to_string),
                                raw: None,
                            },
                        },
                    );
                    drop(state);
                    event_sink.emit(envelope.clone());
                    let _ = event_tx.send(envelope);
                }
            }
        });
    }

    pub(super) fn active_prompt_for_manager_event_locked(
        state: &RuntimeState,
        manager_event: &AgentConnectionManagerEvent,
    ) -> Option<AgentPromptId> {
        let session_id = manager_event.session_id?;
        state
            .sessions
            .get(&session_id)
            .and_then(|session| session.queue.active())
    }

    #[allow(clippy::type_complexity)]
    pub(super) fn prompt_to_dispatch_after_manager_event_locked(
        state: &RuntimeState,
        manager_event: &AgentConnectionManagerEvent,
        active_before: Option<AgentPromptId>,
    ) -> Option<(
        AgentSessionId,
        AgentPromptId,
        Vec<AgentContentBlock>,
        Option<Vec<AgentContentBlock>>,
        PromptDispatchOptions,
    )> {
        let session_id = manager_event.session_id?;
        let completed_active = match &manager_event.event {
            AgentEvent::PromptFinished { finished } => active_before == Some(finished.prompt_id),
            AgentEvent::Error { .. } => {
                active_before.is_some() && manager_event.prompt_id == active_before
            }
            _ => false,
        };
        if !completed_active {
            return None;
        }

        let prompt_id = state
            .sessions
            .get(&session_id)
            .and_then(|session| session.queue.active())?;
        if Some(prompt_id) == active_before {
            return None;
        }

        let blocks = state.prompt_blocks.get(&prompt_id).cloned()?;
        let display_blocks = state.prompt_display_blocks.get(&prompt_id).cloned();
        let options = state
            .prompt_options
            .get(&prompt_id)
            .cloned()
            .unwrap_or_default();
        Some((session_id, prompt_id, blocks, display_blocks, options))
    }

    pub(super) fn emit_locked(
        &self,
        state: &mut RuntimeState,
        _workspace_id: Uuid,
        connection_id: AgentConnectionId,
        session_id: Option<AgentSessionId>,
        event: AgentEvent,
    ) {
        Self::emit_with_parts_locked(
            state,
            &*self.event_sink,
            &self.event_tx,
            connection_id,
            session_id,
            event,
        );
    }

    pub(super) fn queue_envelope_locked(
        state: &mut RuntimeState,
        connection_id: AgentConnectionId,
        session_id: Option<AgentSessionId>,
        event: AgentEvent,
    ) -> AgentEventEnvelope {
        let workspace_id = state
            .connections
            .get(&connection_id)
            .map(|connection| connection.snapshot.workspace_id)
            .unwrap_or_else(Uuid::nil);
        state.sequence += 1;
        let envelope = AgentEventEnvelope {
            sequence: state.sequence,
            workspace_id,
            connection_id,
            session_id,
            event,
            created_at: Utc::now(),
        };
        state.recent_events.push_back(envelope.clone());
        while state.recent_events.len() > MAX_RECENT_EVENTS {
            state.recent_events.pop_front();
        }
        envelope
    }

    pub(super) fn dispatch_envelope(
        event_sink: &dyn RuntimeEventSink,
        event_tx: &broadcast::Sender<AgentEventEnvelope>,
        envelope: AgentEventEnvelope,
    ) {
        event_sink.emit(envelope.clone());
        let _ = event_tx.send(envelope);
    }

    pub(super) fn emit_with_parts_locked(
        state: &mut RuntimeState,
        event_sink: &dyn RuntimeEventSink,
        event_tx: &broadcast::Sender<AgentEventEnvelope>,
        connection_id: AgentConnectionId,
        session_id: Option<AgentSessionId>,
        event: AgentEvent,
    ) {
        let envelope = Self::queue_envelope_locked(state, connection_id, session_id, event);
        Self::dispatch_envelope(event_sink, event_tx, envelope);
    }

    pub(super) fn apply_manager_event_locked(
        state: &mut RuntimeState,
        manager_event: &AgentConnectionManagerEvent,
    ) {
        match &manager_event.event {
            AgentEvent::ConnectionStatusChanged { snapshot } => {
                if let Some(connection) = state.connections.get_mut(&snapshot.id) {
                    let created_at = connection.snapshot.created_at;
                    let existing_workspace_id = connection.snapshot.workspace_id;
                    let mut updated = snapshot.clone();
                    updated.created_at = created_at;
                    if updated.workspace_id.is_nil() && !existing_workspace_id.is_nil() {
                        updated.workspace_id = existing_workspace_id;
                    }
                    connection.snapshot = updated;
                }
                if matches!(
                    snapshot.status,
                    AgentConnectionStatus::Disconnected | AgentConnectionStatus::Failed
                ) {
                    state
                        .pending_session_connections
                        .retain(|_, cid| *cid != snapshot.id);
                    let has_running_or_queued = state.sessions.values().any(|session| {
                        session.snapshot.connection_id == snapshot.id
                            && (session.snapshot.active_prompt_id.is_some()
                                || !session.snapshot.queued_prompt_ids.is_empty()
                                || session.snapshot.status == AgentSessionStatus::Running)
                    });
                    if has_running_or_queued {
                        let reason = snapshot
                            .status_message
                            .clone()
                            .filter(|m| !m.trim().is_empty())
                            .unwrap_or_else(|| {
                                "Agent connection closed before the turn completed.".to_string()
                            });
                        fail_connection_sessions_locked(state, snapshot.id, reason);
                    }
                }
            }
            AgentEvent::PromptFinished { finished } => {
                if state
                    .prompts
                    .get(&finished.prompt_id)
                    .is_some_and(|prompt| {
                        matches!(
                            prompt.status,
                            AgentPromptStatus::Completed { .. } | AgentPromptStatus::Failed { .. }
                        )
                    })
                {
                    return;
                }
                if let Some(prompt) = state.prompts.get_mut(&finished.prompt_id)
                    && !matches!(prompt.status, AgentPromptStatus::Failed { .. })
                {
                    prompt.status = AgentPromptStatus::Completed {
                        stop_reason: finished.stop_reason.clone(),
                    };
                    prompt.updated_at = Utc::now();
                }
                if let Some(session_id) = manager_event.session_id
                    && let Some(session) = state.sessions.get_mut(&session_id)
                {
                    let _ = session.queue.complete(finished.prompt_id);
                    session.snapshot.active_prompt_id = session.queue.active();
                    session.snapshot.queued_prompt_ids = session.queue.queued();
                    session.snapshot.status = if session.snapshot.active_prompt_id.is_some() {
                        AgentSessionStatus::Running
                    } else {
                        AgentSessionStatus::Ready
                    };
                    session.snapshot.updated_at = Utc::now();
                    if let Some(next_prompt_id) = session.snapshot.active_prompt_id
                        && let Some(next_prompt) = state.prompts.get_mut(&next_prompt_id)
                    {
                        next_prompt.status = AgentPromptStatus::Running;
                        next_prompt.updated_at = Utc::now();
                    }
                }
                state.prompt_blocks.remove(&finished.prompt_id);
                state.prompt_display_blocks.remove(&finished.prompt_id);
                state.prompt_options.remove(&finished.prompt_id);
                state.request_activity.remove(&finished.prompt_id);
                let _ = prune_settled_history_locked(state);
            }
            AgentEvent::SessionLinked {
                acp_session_id,
                capabilities,
                ..
            } => {
                if let Some(session_id) = manager_event.session_id
                    && let Some(session) = state.sessions.get_mut(&session_id)
                {
                    if is_restorable_acp_session_id(acp_session_id) {
                        session.snapshot.acp_session_id = acp_session_id.clone();
                    }
                    session.controls.capabilities = Some(capabilities.clone());
                }
            }
            AgentEvent::SessionModes { modes, current } => {
                if let Some(session_id) = manager_event.session_id
                    && let Some(session) = state.sessions.get_mut(&session_id)
                {
                    session.controls.modes = modes.clone();
                    session.controls.current_mode = current.clone();
                }
            }
            AgentEvent::ModeChanged { mode_id } => {
                if let Some(session_id) = manager_event.session_id
                    && let Some(session) = state.sessions.get_mut(&session_id)
                {
                    session.controls.current_mode = Some(mode_id.clone());
                }
            }
            AgentEvent::SessionConfigOptions { options } => {
                if let Some(session_id) = manager_event.session_id
                    && let Some(session) = state.sessions.get_mut(&session_id)
                {
                    session.controls.config_options = options.clone();
                }
            }
            AgentEvent::AvailableCommands { commands } => {
                if let Some(session_id) = manager_event.session_id
                    && let Some(session) = state.sessions.get_mut(&session_id)
                {
                    session.controls.available_commands = Some(commands.clone());
                }
            }
            AgentEvent::GoalUpdated { goal, goal_actions } => {
                if let Some(session_id) = manager_event.session_id
                    && let Some(session) = state.sessions.get_mut(&session_id)
                {
                    session.controls.goal = goal.clone();
                    session.controls.goal_actions = goal_actions.clone();
                }
            }
            AgentEvent::AsyncTasksUpdated { tasks } => {
                if let Some(session_id) = manager_event.session_id
                    && let Some(session) = state.sessions.get_mut(&session_id)
                {
                    session.controls.async_tasks = tasks.clone();
                }
            }
            AgentEvent::PromptSuggestionUpdated { suggestion } => {
                if let Some(session_id) = manager_event.session_id
                    && let Some(session) = state.sessions.get_mut(&session_id)
                {
                    session.controls.prompt_suggestion = suggestion.clone();
                }
            }
            AgentEvent::Error { error } => {
                if matches!(
                    error.code.as_deref(),
                    Some("connection_closed" | "agent_connection_lost")
                ) {
                    // The ACP process is gone. Do not advance the prompt queue onto
                    // this connection — the next prompt would hang at "生成中".
                    fail_connection_sessions_locked(
                        state,
                        manager_event.connection_id,
                        error.message.clone(),
                    );
                } else if let (Some(session_id), Some(prompt_id)) =
                    (manager_event.session_id, manager_event.prompt_id)
                {
                    fail_prompt_locked(state, session_id, prompt_id, error.message.clone());
                } else {
                    fail_connection_sessions_locked(
                        state,
                        manager_event.connection_id,
                        error.message.clone(),
                    );
                }
                let _ = prune_settled_history_locked(state);
            }
            _ => {}
        }
        if matches!(
            &manager_event.event,
            AgentEvent::ConnectionStatusChanged { snapshot }
                if matches!(
                    snapshot.status,
                    AgentConnectionStatus::Disconnected | AgentConnectionStatus::Failed
                )
        ) {
            let _ = prune_settled_history_locked(state);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, HashMap},
        path::PathBuf,
        sync::Arc,
    };

    use chrono::Utc;
    use uuid::Uuid;

    use crate::{
        AgentAutoApproveMode, AgentConnectionManagerEvent, AgentEvent, AgentId, AgentRuntime,
        ConnectAgentInput, NoopEventSink, SessionLaunchLock,
        state::{AgentConnectionSnapshot, AgentConnectionStatus},
    };

    #[tokio::test]
    async fn rebind_workspace_id_updates_runner_and_event_pump_preserves_non_nil_workspace() {
        let runtime = AgentRuntime::new_with_driver(Arc::new(NoopEventSink), false);
        let workspace_id = Uuid::new_v4();
        let working_dir = std::env::temp_dir();
        let agent_id = AgentId::parse("codex").unwrap();
        let connect = ConnectAgentInput {
            agent_id: agent_id.clone(),
            launch_lock: SessionLaunchLock {
                agent_id,
                absolute_acp_program: PathBuf::from("/managed/test-acp"),
                args: vec!["--acp".into()],
                env: BTreeMap::new(),
                runtime_version: "1.0.0".into(),
                acp_version: "1.0.0".into(),
            },
            workspace_id,
            working_dir,
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        };

        assert!(runtime.prewarm_standby(connect.clone()).await.unwrap());
        let claimed = runtime
            .connect(connect)
            .await
            .expect("claim prewarmed standby");
        assert_eq!(claimed.workspace_id, workspace_id);

        // Even if a stale status snapshot arrives carrying `Uuid::nil()`, the event pump
        // must preserve the rebound non-nil `workspace_id`.
        let stale_event = AgentConnectionManagerEvent {
            connection_id: claimed.id,
            session_id: None,
            prompt_id: None,
            event: AgentEvent::ConnectionStatusChanged {
                snapshot: AgentConnectionSnapshot {
                    id: claimed.id,
                    agent_id: claimed.agent_id.clone(),
                    workspace_id: Uuid::nil(),
                    status: AgentConnectionStatus::Ready,
                    working_dir: claimed.working_dir.clone(),
                    status_message: None,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                },
            },
        };
        {
            let mut state = runtime.state.write().await;
            AgentRuntime::apply_manager_event_locked(&mut state, &stale_event);
        }
        let snap = runtime.snapshot().await;
        let conn = snap
            .connections
            .iter()
            .find(|c| c.id == claimed.id)
            .expect("connection in runtime snapshot");
        assert_eq!(
            conn.workspace_id, workspace_id,
            "event_pump must preserve rebound non-nil workspace_id"
        );
    }
}
