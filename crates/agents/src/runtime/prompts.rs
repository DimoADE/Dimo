use chrono::Utc;

use super::{
    AgentRuntime, CancelAgentPromptInput, RespondAgentElicitationInput,
    RespondAgentPermissionInput, SendAgentPromptInput, SteerAgentPromptInput,
    state_ops::{fail_prompt_locked, preview_text_from_blocks},
    types::PromptDispatchOptions,
};
use crate::{
    AgentConnectionId, AgentContentBlock, AgentError, AgentEvent, AgentPromptId,
    AgentPromptSnapshot, AgentPromptStatus, AgentResult, AgentSessionId, AgentSessionStatus,
    QueueTransition, state::AgentConnectionStatus,
};

impl AgentRuntime {
    pub(super) async fn fail_prompt_after_send(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        error: &AgentError,
    ) {
        let mut state = self.state.write().await;
        fail_prompt_locked(&mut state, session_id, prompt_id, error.to_string());
        if let Some(connection) = state.connections.get_mut(&connection_id) {
            connection.snapshot.status = AgentConnectionStatus::Failed;
            connection.snapshot.status_message = Some(error.to_string());
            connection.snapshot.updated_at = Utc::now();
            let snapshot = connection.snapshot.clone();
            self.emit_locked(
                &mut state,
                snapshot.workspace_id,
                snapshot.id,
                Some(session_id),
                AgentEvent::ConnectionStatusChanged { snapshot },
            );
        }
    }

    pub async fn send_prompt(
        &self,
        input: SendAgentPromptInput,
    ) -> AgentResult<AgentPromptSnapshot> {
        self.send_prompt_with_display_blocks(input, None).await
    }

    pub async fn send_prompt_with_display_blocks(
        &self,
        input: SendAgentPromptInput,
        display_blocks: Option<Vec<AgentContentBlock>>,
    ) -> AgentResult<AgentPromptSnapshot> {
        self.enqueue_prompt(AgentPromptId::new(), input, display_blocks)
            .await
    }

    /// Enqueue the exact durable request reserved by the Conversation service.
    /// Recovery belongs to the service once its sending intent is persisted.
    pub async fn send_reserved_prompt(
        &self,
        prompt_id: AgentPromptId,
        input: SendAgentPromptInput,
        display_blocks: Option<Vec<AgentContentBlock>>,
    ) -> AgentResult<AgentPromptSnapshot> {
        self.enqueue_prompt(prompt_id, input, display_blocks).await
    }

    pub(super) async fn enqueue_prompt(
        &self,
        prompt_id: AgentPromptId,
        input: SendAgentPromptInput,
        display_blocks: Option<Vec<AgentContentBlock>>,
    ) -> AgentResult<AgentPromptSnapshot> {
        if input.blocks.is_empty() {
            return Err(AgentError::Runtime(
                "prompt must include at least one content block".to_string(),
            ));
        }
        if !self.has_bound_acp_session(input.session_id).await {
            return Err(AgentError::AcpSessionNotBound);
        }

        let now = Utc::now();
        let mut state = self.state.write().await;
        if state.prompts.contains_key(&prompt_id) {
            return Err(AgentError::Runtime(
                "prompt request was already enqueued".into(),
            ));
        }
        let session_connection_id = state
            .sessions
            .get(&input.session_id)
            .ok_or_else(|| AgentError::SessionNotFound(input.session_id.to_string()))?
            .snapshot
            .connection_id;
        let connection_id = if state.connections.contains_key(&session_connection_id) {
            session_connection_id
        } else if state.connections.contains_key(&input.connection_id) {
            input.connection_id
        } else {
            return Err(AgentError::ConnectionNotFound(
                session_connection_id.to_string(),
            ));
        };
        let workspace_id = state
            .connections
            .get(&connection_id)
            .map(|connection| connection.snapshot.workspace_id)
            .ok_or_else(|| AgentError::ConnectionNotFound(connection_id.to_string()))?;
        let (transition, cleared_prompt_suggestion) = {
            let session = state
                .sessions
                .get_mut(&input.session_id)
                .ok_or_else(|| AgentError::SessionNotFound(input.session_id.to_string()))?;
            session.snapshot.connection_id = connection_id;
            let cleared_prompt_suggestion = session.controls.prompt_suggestion.take().is_some();
            let transition = session.queue.submit(prompt_id);
            session.snapshot.active_prompt_id = session.queue.active();
            session.snapshot.queued_prompt_ids = session.queue.queued();
            session.snapshot.status = if session.snapshot.active_prompt_id.is_some() {
                AgentSessionStatus::Running
            } else {
                AgentSessionStatus::Ready
            };
            session.snapshot.updated_at = now;
            (transition, cleared_prompt_suggestion)
        };
        let status = match transition {
            QueueTransition::Started { .. } => AgentPromptStatus::Running,
            QueueTransition::Queued { .. } => AgentPromptStatus::Queued,
            _ => AgentPromptStatus::Failed {
                message: "invalid prompt queue transition".to_string(),
            },
        };

        let SendAgentPromptInput {
            connection_id: _,
            session_id,
            blocks,
            mode_override,
            config_overrides,
        } = input;
        let prompt = AgentPromptSnapshot {
            id: prompt_id,
            session_id,
            status,
            text_preview: preview_text_from_blocks(&blocks),
            created_at: now,
            updated_at: now,
        };
        state.prompts.insert(prompt.id, prompt.clone());
        state.prompt_blocks.insert(prompt.id, blocks.clone());
        if let Some(display_blocks) = display_blocks.as_ref() {
            state
                .prompt_display_blocks
                .insert(prompt.id, display_blocks.clone());
        }
        state.prompt_options.insert(
            prompt.id,
            PromptDispatchOptions {
                mode_override: mode_override.clone(),
                config_overrides: config_overrides.clone(),
            },
        );
        if cleared_prompt_suggestion {
            self.emit_locked(
                &mut state,
                workspace_id,
                connection_id,
                Some(session_id),
                AgentEvent::PromptSuggestionUpdated { suggestion: None },
            );
        }
        self.emit_locked(
            &mut state,
            workspace_id,
            connection_id,
            Some(session_id),
            AgentEvent::PromptStarted {
                snapshot: prompt.clone(),
            },
        );
        drop(state);

        if matches!(prompt.status, AgentPromptStatus::Running)
            && let Err(error) = self
                .connection_manager
                .send_prompt_with_display_blocks(
                    connection_id,
                    session_id,
                    prompt.id,
                    blocks,
                    display_blocks,
                    mode_override,
                    config_overrides,
                )
                .await
        {
            self.fail_prompt_after_send(connection_id, session_id, prompt.id, &error)
                .await;
            return Err(error);
        }

        Ok(prompt)
    }

    pub async fn cancel_prompt(&self, input: CancelAgentPromptInput) -> AgentResult<()> {
        let now = Utc::now();
        let mut state = self.state.write().await;
        let _workspace_id = state
            .connections
            .get(&input.connection_id)
            .map(|connection| connection.snapshot.workspace_id)
            .ok_or_else(|| AgentError::ConnectionNotFound(input.connection_id.to_string()))?;
        let (transition, was_active) = {
            let session = state
                .sessions
                .get_mut(&input.session_id)
                .ok_or_else(|| AgentError::SessionNotFound(input.session_id.to_string()))?;
            if session.snapshot.connection_id != input.connection_id {
                return Err(AgentError::SessionNotFound(input.session_id.to_string()));
            }
            let was_active = session.queue.active() == Some(input.prompt_id);
            if was_active {
                // Keep the cancelled prompt active until PromptFinished so the
                // event pump can dispatch the next queued prompt. Advancing the
                // queue here made `active_before != finished.prompt_id` and the
                // follow-up stayed Queued forever.
                session.snapshot.updated_at = now;
                (
                    QueueTransition::Cancelled {
                        cancelled: input.prompt_id,
                        next: session.queue.queued().first().copied(),
                    },
                    true,
                )
            } else {
                let transition = session.queue.cancel(input.prompt_id);
                session.snapshot.active_prompt_id = session.queue.active();
                session.snapshot.queued_prompt_ids = session.queue.queued();
                session.snapshot.status = if session.snapshot.active_prompt_id.is_some() {
                    AgentSessionStatus::Running
                } else {
                    AgentSessionStatus::Ready
                };
                session.snapshot.updated_at = now;
                (transition, false)
            }
        };

        match transition {
            QueueTransition::Cancelled { .. } => {
                if let Some(prompt) = state.prompts.get_mut(&input.prompt_id) {
                    prompt.status = if was_active {
                        AgentPromptStatus::Cancelling
                    } else {
                        AgentPromptStatus::Completed {
                            stop_reason: Some("cancelled".to_string()),
                        }
                    };
                    prompt.updated_at = now;
                }
                if was_active {
                    let activity = crate::request_status::RequestActivity::phase(
                        crate::request_status::RequestPhase::Cancelling,
                    );
                    state
                        .request_activity
                        .insert(input.prompt_id, (activity.clone(), now));
                    Self::emit_with_parts_locked(
                        &mut state,
                        &*self.event_sink,
                        &self.event_tx,
                        input.connection_id,
                        Some(input.session_id),
                        AgentEvent::RequestActivity {
                            prompt_id: input.prompt_id,
                            activity,
                        },
                    );
                }
                if !was_active {
                    state.prompt_blocks.remove(&input.prompt_id);
                    state.prompt_display_blocks.remove(&input.prompt_id);
                    state.prompt_options.remove(&input.prompt_id);
                    Self::emit_with_parts_locked(
                        &mut state,
                        &*self.event_sink,
                        &self.event_tx,
                        input.connection_id,
                        Some(input.session_id),
                        AgentEvent::PromptFinished {
                            finished: crate::AgentPromptFinished {
                                prompt_id: input.prompt_id,
                                stop_reason: Some("cancelled".to_string()),
                                usage: None,
                            },
                        },
                    );
                }
                drop(state);

                if was_active {
                    let connection_already_gone = match self
                        .connection_manager
                        .cancel_prompt(input.connection_id, input.session_id, input.prompt_id)
                        .await
                    {
                        Ok(()) => false,
                        Err(err)
                            if matches!(
                                err,
                                AgentError::ConnectionNotFound(_)
                                    | AgentError::SessionNotFound(_)
                                    | AgentError::AcpSessionNotBound
                            ) || err.is_connection_death() =>
                        {
                            tracing::debug!(
                                connection_id = %input.connection_id,
                                session_id = %input.session_id,
                                prompt_id = %input.prompt_id,
                                error = %err,
                                "cancel_prompt target connection already gone; settling cancelling prompt locally"
                            );
                            true
                        }
                        Err(err) => return Err(err),
                    };
                    let mut state = self.state.write().await;
                    let can_settle_now =
                        state
                            .sessions
                            .get(&input.session_id)
                            .is_some_and(|session| {
                                session.queue.active() == Some(input.prompt_id)
                                    && (connection_already_gone
                                        || session.queue.queued().is_empty())
                            });
                    if can_settle_now {
                        let now = Utc::now();
                        if let Some(prompt) = state.prompts.get_mut(&input.prompt_id)
                            && !matches!(prompt.status, AgentPromptStatus::Failed { .. })
                        {
                            prompt.status = AgentPromptStatus::Completed {
                                stop_reason: Some("cancelled".to_string()),
                            };
                            prompt.updated_at = now;
                        }
                        let mut cancelled_queued_ids = Vec::new();
                        if let Some(session) = state.sessions.get_mut(&input.session_id) {
                            let _ = session.queue.complete(input.prompt_id);
                            if connection_already_gone {
                                while let Some(queued_id) = session.queue.active() {
                                    let _ = session.queue.complete(queued_id);
                                    cancelled_queued_ids.push(queued_id);
                                }
                            }
                            session.snapshot.active_prompt_id = session.queue.active();
                            session.snapshot.queued_prompt_ids = session.queue.queued();
                            session.snapshot.status = if connection_already_gone {
                                AgentSessionStatus::Failed
                            } else if session.snapshot.active_prompt_id.is_some() {
                                AgentSessionStatus::Running
                            } else {
                                AgentSessionStatus::Ready
                            };
                            session.snapshot.updated_at = now;
                        }
                        for queued_id in cancelled_queued_ids {
                            if let Some(prompt) = state.prompts.get_mut(&queued_id) {
                                prompt.status = AgentPromptStatus::Failed {
                                    message: "Agent connection closed before the turn completed."
                                        .to_string(),
                                };
                                prompt.updated_at = now;
                            }
                            state.prompt_blocks.remove(&queued_id);
                            state.prompt_display_blocks.remove(&queued_id);
                            state.prompt_options.remove(&queued_id);
                            state.request_activity.remove(&queued_id);
                            state.background_compactions.remove(&queued_id);
                        }
                        state.prompt_blocks.remove(&input.prompt_id);
                        state.prompt_display_blocks.remove(&input.prompt_id);
                        state.prompt_options.remove(&input.prompt_id);
                        state.request_activity.remove(&input.prompt_id);
                        // The event pump drops a later PromptFinished once this
                        // prompt is no longer active. Emit it here so the
                        // workbench clears the stop button. A queued follow-up
                        // stays active until the runner's own PromptFinished.
                        Self::emit_with_parts_locked(
                            &mut state,
                            &*self.event_sink,
                            &self.event_tx,
                            input.connection_id,
                            Some(input.session_id),
                            AgentEvent::PromptFinished {
                                finished: crate::AgentPromptFinished {
                                    prompt_id: input.prompt_id,
                                    stop_reason: Some("cancelled".to_string()),
                                    usage: None,
                                },
                            },
                        );
                    }
                }

                Ok(())
            }
            QueueTransition::Missing { .. } => {
                Err(AgentError::PromptNotFound(input.prompt_id.to_string()))
            }
            _ => Err(AgentError::Runtime(
                "invalid prompt cancel transition".to_string(),
            )),
        }
    }

    pub async fn steer_prompt(
        &self,
        input: SteerAgentPromptInput,
    ) -> AgentResult<crate::AgentSteerReceipt> {
        self.steer_prompt_with_display_blocks(input, None).await
    }

    pub async fn steer_prompt_with_display_blocks(
        &self,
        input: SteerAgentPromptInput,
        display_blocks: Option<Vec<AgentContentBlock>>,
    ) -> AgentResult<crate::AgentSteerReceipt> {
        if input.blocks.is_empty() {
            return Err(AgentError::Runtime(
                "steering input must include at least one content block".to_string(),
            ));
        }
        let active_prompt_id = {
            let state = self.state.read().await;
            let session = state
                .sessions
                .get(&input.session_id)
                .ok_or_else(|| AgentError::SessionNotFound(input.session_id.to_string()))?;
            if session.snapshot.connection_id != input.connection_id {
                return Err(AgentError::SessionNotFound(input.session_id.to_string()));
            }
            session.queue.active()
        }
        .ok_or_else(|| AgentError::PromptNotFound(input.expected_prompt_id.to_string()))?;
        if active_prompt_id != input.expected_prompt_id {
            return Err(AgentError::PromptConflict {
                expected: input.expected_prompt_id.to_string(),
                active: active_prompt_id.to_string(),
            });
        }
        self.connection_manager
            .steer_prompt_with_display_blocks(
                input.connection_id,
                input.session_id,
                input.expected_prompt_id,
                input.blocks,
                display_blocks,
            )
            .await
    }

    pub async fn respond_permission(&self, input: RespondAgentPermissionInput) -> AgentResult<()> {
        self.connection_manager
            .respond_permission(input.connection_id, input.permission_id, input.response)
            .await
    }

    pub async fn respond_elicitation(
        &self,
        input: RespondAgentElicitationInput,
    ) -> AgentResult<()> {
        self.connection_manager
            .respond_elicitation(input.connection_id, input.elicitation_id, input.response)
            .await
    }
}
