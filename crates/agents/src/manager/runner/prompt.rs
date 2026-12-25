use super::*;

pub(super) const DEFAULT_TOOL_SILENCE_TIMEOUT_SECS: u64 = 900;
pub(super) const TOOL_SILENCE_TIMEOUT_ENV: &str = "DIMO_TOOL_SILENCE_TIMEOUT_SECS";
pub(super) const ACP_STEER_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const NATIVE_FAILED_INTERRUPT_DEADLINE: Duration = Duration::from_secs(5);
const WATCHDOG_TICK_INTERVAL: Duration = Duration::from_secs(2);

pub(super) fn tool_silence_timeout() -> Option<Duration> {
    tool_silence_timeout_from_env(std::env::var(TOOL_SILENCE_TIMEOUT_ENV).ok().as_deref())
}

pub(super) fn tool_silence_timeout_for_agent(
    agent_id: &AgentId,
    env: &HashMap<String, String>,
) -> Option<Duration> {
    if let Some(value) = env
        .get(TOOL_SILENCE_TIMEOUT_ENV)
        .map(String::as_str)
        .filter(|v| !v.trim().is_empty())
    {
        return positive_timeout_secs(Some(value));
    }
    if let Ok(value) = std::env::var(TOOL_SILENCE_TIMEOUT_ENV)
        && !value.trim().is_empty()
    {
        return positive_timeout_secs(Some(&value));
    }
    if AgentKind::Antigravity.matches_id(agent_id.as_str()) {
        return None;
    }
    Some(Duration::from_secs(DEFAULT_TOOL_SILENCE_TIMEOUT_SECS))
}

pub(super) fn tool_silence_timeout_from_env(value: Option<&str>) -> Option<Duration> {
    match value {
        Some(value) if !value.trim().is_empty() => positive_timeout_secs(Some(value)),
        _ => Some(Duration::from_secs(DEFAULT_TOOL_SILENCE_TIMEOUT_SECS)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WatchdogVerdict {
    /// Waiting on interactive user input (permission/elicitation) or a live
    /// hosted terminal; exempt from idle timeout and refreshes the clock.
    ExemptInteractive,
    /// Silence has not exceeded the active ceiling.
    Continue,
    /// Silence exceeded the applicable ceiling.
    TimedOut {
        timeout: Duration,
        is_tool_silence: bool,
    },
}

pub(super) fn evaluate_prompt_watchdog(
    elapsed: Duration,
    has_running_tools: bool,
    interactive_blocked: bool,
    idle_timeout: Option<Duration>,
    tool_silence_ceiling: Option<Duration>,
) -> WatchdogVerdict {
    if interactive_blocked {
        return WatchdogVerdict::ExemptInteractive;
    }
    if has_running_tools {
        let Some(ceiling) = tool_silence_ceiling else {
            return WatchdogVerdict::Continue;
        };
        if elapsed >= ceiling {
            return WatchdogVerdict::TimedOut {
                timeout: ceiling,
                is_tool_silence: true,
            };
        }
        return WatchdogVerdict::Continue;
    }
    let Some(idle) = idle_timeout else {
        return WatchdogVerdict::Continue;
    };
    if elapsed >= idle {
        return WatchdogVerdict::TimedOut {
            timeout: idle,
            is_tool_silence: false,
        };
    }
    WatchdogVerdict::Continue
}

pub(super) async fn await_steer_with_timeout<F>(
    timeout: Duration,
    fut: F,
) -> AgentResult<AgentSteerReceipt>
where
    F: Future<Output = Result<AcpSteerResponse, acp::Error>>,
{
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(response)) => map_steer_response(response),
        Ok(Err(error)) => Err(AgentError::Runtime(format!(
            "ACP steering failed: {error}"
        ))),
        Err(_) => Err(AgentError::Runtime(format!(
            "ACP steering timed out after {}s",
            timeout.as_secs().max(1)
        ))),
    }
}

impl AgentConnectionRunner {
    // Cohesive prompt-execution context (connection + session/prompt ids + blocks +
    // overrides + command channel); bundling into a struct adds indirection without
    // value, matching how the rest of the codebase handles this lint.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::manager) async fn run_prompt(
        &self,
        conn: &ConnectionTo<Agent>,
        request: RunPromptRequest,
        cmd_rx: &mut mpsc::Receiver<AgentConnectionCommand>,
    ) -> Result<RunPromptOutcome, acp::Error> {
        let RunPromptRequest {
            acp_session_id,
            session_id,
            prompt_id,
            blocks,
            display_blocks,
            mode_override,
            config_overrides,
        } = request;
        // Mark this prompt in flight and reset the idle clock. The cursor lets the
        // connection-death fallback in `run()` fail this exact turn; it is cleared
        // before every self-terminal `return` below so a terminal event is emitted
        // exactly once (never doubled, never dropped). A `?`-propagated error
        // (for example the cancel notification) deliberately leaves it set so
        // `run()` closes the turn.
        *self.active_prompt.lock().await = Some((session_id, prompt_id));
        *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        let cleared_suggestion =
            if let Some(stored) = self.session_controls.write().await.get_mut(&session_id) {
                stored.drift_retry_counts.clear();
                stored.last_turn_usage = None;
                stored.prompt_suggestion.take().is_some()
            } else {
                false
            };
        if cleared_suggestion {
            self.emit(
                Some(session_id),
                Some(prompt_id),
                AgentEvent::PromptSuggestionUpdated { suggestion: None },
            );
        }
        let confirmed_mode = mode_override.clone();
        let confirmed_config = config_overrides.clone();
        let idle_timeout =
            prompt_idle_timeout_for_agent(&self.snapshot.agent_id, &self.snapshot.env);

        // Start each turn with a clean streaming accumulator so snapshot dedup
        // scopes to this turn and never accretes text across turns.
        self.stream_dedup.lock().await.remove(&acp_session_id);
        let wire_blocks: Vec<ContentBlock> = blocks.into_iter().map(agent_block_to_acp).collect();
        let recorded_blocks: Vec<ContentBlock> = display_blocks
            .map(|blocks| blocks.into_iter().map(agent_block_to_acp).collect())
            .unwrap_or_else(|| wire_blocks.clone());
        // The message is already accepted. Reopening a conversation reads the
        // transcript, so write the prompt before session overrides: a rejected
        // model (or any other override error) must not erase it.
        self.record_prompt(&acp_session_id, &recorded_blocks).await;
        let override_timeout =
            session_prep_timeout_for_agent(&self.snapshot.agent_id, &self.snapshot.env);
        let override_result = {
            let override_fut = self.apply_session_overrides(
                conn,
                &acp_session_id,
                session_id,
                mode_override,
                config_overrides,
            );
            tokio::pin!(override_fut);
            let override_deadline = tokio::time::sleep(override_timeout);
            tokio::pin!(override_deadline);
            loop {
                tokio::select! {
                    result = &mut override_fut => break Ok(result),
                    _ = &mut override_deadline => {
                        break Err(RunPromptOutcome::RetireConnection);
                    }
                    command = cmd_rx.recv() => {
                        match command {
                            Some(AgentConnectionCommand::Cancel {
                                session_id: cancel_session,
                                prompt_id: cancel_prompt,
                                result_tx,
                            }) if cancel_session == session_id && cancel_prompt == prompt_id => {
                                self.cancel_pending_interactions(session_id).await;
                                let _ = conn.send_notification(CancelNotification::new(SessionId::new(
                                    acp_session_id.clone(),
                                )));
                                self.record_turn_end(&acp_session_id, session_id, "cancelled", 0, None)
                                    .await;
                                *self.active_prompt.lock().await = None;
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::PromptFinished {
                                        finished: AgentPromptFinished {
                                            prompt_id,
                                            stop_reason: Some("cancelled".to_string()),
                                            usage: None,
                                        },
                                    },
                                );
                                let _ = result_tx.send(true);
                                return Ok(RunPromptOutcome::RetireConnection);
                            }
                            Some(AgentConnectionCommand::Disconnect) | None => {
                                self.cancel_pending_interactions(session_id).await;
                                self.record_turn_end(&acp_session_id, session_id, "cancelled", 0, None)
                                    .await;
                                *self.active_prompt.lock().await = None;
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::PromptFinished {
                                        finished: AgentPromptFinished {
                                            prompt_id,
                                            stop_reason: Some("cancelled".to_string()),
                                            usage: None,
                                        },
                                    },
                                );
                                return Ok(RunPromptOutcome::Closed);
                            }
                            Some(AgentConnectionCommand::Prompt {
                                session_id: rejected_session,
                                prompt_id: rejected_prompt,
                                ..
                            }) => {
                                self.emit(
                                    Some(rejected_session),
                                    Some(rejected_prompt),
                                    AgentEvent::Error {
                                        error: AgentErrorEvent {
                                            message: "The agent connection was busy with another conversation's turn. Send again.".to_string(),
                                            code: Some("prompt_conflict".to_string()),
                                            raw: Some(serde_json::json!({
                                                "activePromptId": prompt_id.to_string(),
                                                "activeSessionId": session_id.to_string(),
                                            })),
                                        },
                                    },
                                );
                            }
                            Some(other) => {
                                self.handle_non_prompt_phase_command(
                                    other,
                                    session_id,
                                    prompt_id,
                                    "ignored_command_during_session_overrides",
                                );
                            }
                        }
                    }
                }
            }
        };
        let override_result = match override_result {
            Ok(result) => result,
            Err(outcome) => {
                let seconds = override_timeout.as_secs().max(1);
                self.record_turn_end(&acp_session_id, session_id, "error", 0, None)
                    .await;
                // Retire the wedged live connection without invalidating the
                // persisted thread binding so reconnect can resume context.
                self.session_map.write().await.remove(&session_id);
                self.fail_active_turn(
                    session_id,
                    prompt_id,
                    AgentError::Runtime(format!(
                        "ACP session overrides timed out after {seconds}s"
                    )),
                )
                .await;
                return Ok(outcome);
            }
        };
        if let Err(error) = override_result {
            self.record_turn_end(&acp_session_id, session_id, "error", 0, None)
                .await;
            let error_msg = error.to_string();
            if let Some(outcome) = self
                .maybe_handle_antigravity_recovery_failure(session_id, prompt_id, &error_msg)
                .await
            {
                return Ok(outcome);
            }
            if is_prompt_session_lost_error_message(&error_msg) {
                let error_event = format_acp_prompt_error(&error, &self.stderr_tail, 0);
                self.session_map.write().await.remove(&session_id);
                self.session_controls.write().await.remove(&session_id);
                self.emit_connection_status(
                    AgentConnectionStatus::Failed,
                    Some(error_event.message.clone()),
                    None,
                );
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::Error { error: error_event },
                );
                *self.active_prompt.lock().await = None;
                return Ok(RunPromptOutcome::Closed);
            }
            self.fail_active_turn(
                session_id,
                prompt_id,
                AgentError::Runtime(format!("ACP session overrides failed: {error}")),
            )
            .await;
            return Ok(RunPromptOutcome::Settled);
        }
        self.record_confirmed_controls(session_id, confirmed_mode.as_deref(), &confirmed_config)
            .await;
        let turn_started = Instant::now();
        let stderr_mark = self.stderr_tail.mark();
        let turn_probe = Arc::new(TurnOutputProbe::default());
        if let Ok(mut guard) = self.active_turn_probe.lock() {
            *guard = Some((session_id, Arc::clone(&turn_probe)));
        }
        let request = PromptRequest::new(SessionId::new(acp_session_id.clone()), wire_blocks);
        self.emit(
            Some(session_id),
            Some(prompt_id),
            AgentEvent::RequestActivity {
                prompt_id,
                activity: crate::request_status::RequestActivity::phase(
                    crate::request_status::RequestPhase::WaitingAgent,
                ),
            },
        );
        let prompt_future = conn.send_request(request).block_task();
        tokio::pin!(prompt_future);
        let tool_silence_ceiling =
            tool_silence_timeout_for_agent(&self.snapshot.agent_id, &self.snapshot.env);
        let mut watchdog_tick = tokio::time::interval_at(
            Instant::now() + WATCHDOG_TICK_INTERVAL,
            WATCHDOG_TICK_INTERVAL,
        );
        watchdog_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                result = &mut prompt_future => {
                    if let Ok(mut guard) = self.active_turn_probe.lock() {
                        *guard = None;
                    }
                    // A turn that ends (normally or with an error) must release any
                    // permission still pending in the in-memory map; otherwise its
                    // oneshot sender leaks and the runtime/DB state diverge. The
                    // cancel/disconnect arms below already do this.
                    self.cancel_pending_interactions(session_id).await;
                    match result {
                        Ok(response) => {
                            self.emit(Some(session_id), Some(prompt_id), AgentEvent::PromptAccepted { prompt_id });
                            let mut usage = response.usage.as_ref().map(agent_usage_from_end_turn);
                            if let Some(ref mut resolved_usage) = usage {
                                let mut controls = self.session_controls.write().await;
                                let state = controls.entry(session_id).or_default();
                                state.enrich_usage(resolved_usage);
                                state.merge_turn_usage(resolved_usage);
                                drop(controls);
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::Usage {
                                        usage: resolved_usage.clone(),
                                    },
                                );
                            }
                            let recorded_usage = self
                                .session_controls
                                .read()
                                .await
                                .get(&session_id)
                                .and_then(|state| state.last_turn_usage.clone())
                                .or_else(|| usage.clone());
                            let graceful_adapter_close = turn_probe
                                .adapter_turn_error()
                                .filter(|err| {
                                    is_graceful_adapter_turn_close(err) && turn_probe.has_output()
                                });
                            let turn_failure = turn_failure_error_event(
                                &response,
                                &turn_probe,
                                &self.stderr_tail,
                                stderr_mark,
                            );
                            let stop_label = if turn_probe.adapter_turn_error().is_some()
                                && graceful_adapter_close.is_none()
                            {
                                "error".to_string()
                            } else if turn_failure.is_some() {
                                finish_turn_reason(
                                    &response.stop_reason,
                                    turn_probe.has_output(),
                                    false,
                                )
                            } else {
                                acp_enum_label(&response.stop_reason)
                            };
                            self.record_turn_end(
                                &acp_session_id,
                                session_id,
                                &stop_label,
                                turn_started.elapsed().as_millis() as u64,
                                recorded_usage.as_ref(),
                            )
                            .await;
                            let had_turn_failure = turn_failure.is_some();
                            let retire_after_graceful_close = graceful_adapter_close.is_some();
                            if let Some(error) = turn_failure {
                                if let Some(outcome) = self
                                    .maybe_handle_antigravity_recovery_failure(
                                        session_id,
                                        prompt_id,
                                        &error.message,
                                    )
                                    .await
                                {
                                    return Ok(outcome);
                                }
                                if error.code.as_deref() == Some("agent_connection_lost") {
                                    self.session_map.write().await.remove(&session_id);
                                    self.session_controls.write().await.remove(&session_id);
                                    self.emit_connection_status(
                                        AgentConnectionStatus::Failed,
                                        Some(error.message.clone()),
                                        None,
                                    );
                                    self.emit(
                                        Some(session_id),
                                        Some(prompt_id),
                                        AgentEvent::Error { error },
                                    );
                                    *self.active_prompt.lock().await = None;
                                    return Ok(RunPromptOutcome::Closed);
                                }
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::Error { error },
                                );
                            } else if let Some(adapter_error) = graceful_adapter_close {
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::RawAcpDiagnostic {
                                        raw: serde_json::json!({
                                            "type": "graceful_adapter_turn_close",
                                            "message": format_adapter_turn_error(&adapter_error),
                                        }),
                                    },
                                );
                            } else if let Some(failure) =
                                extract_session_failure_from_meta(response.meta.as_ref())
                                    .filter(is_incomplete_tool_call_failure)
                            {
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::RawAcpDiagnostic {
                                        raw: serde_json::json!({
                                            "type": "incomplete_tool_call",
                                            "message": failure.format_message(),
                                            "meta": response.meta,
                                        }),
                                    },
                                );
                            }
                            if !had_turn_failure {
                                let served_model = recorded_usage
                                    .as_ref()
                                    .and_then(|u| u.model.clone())
                                    .or_else(|| usage.as_ref().and_then(|u| u.model.clone()));
                                let requested_model = if let Some(override_model) = confirmed_config
                                    .iter()
                                    .find(|opt| opt.key == "model")
                                    .map(|opt| opt.value.clone())
                                {
                                    Some(override_model)
                                } else if let Some(pref_model) = self
                                    .preferred_controls
                                    .read()
                                    .await
                                    .get(&session_id)
                                    .and_then(|prefs| {
                                        prefs
                                            .config
                                            .iter()
                                            .find(|opt| opt.key == "model")
                                            .map(|opt| opt.value.clone())
                                    })
                                {
                                    Some(pref_model)
                                } else {
                                    self.session_controls
                                        .read()
                                        .await
                                        .get(&session_id)
                                        .and_then(|s| s.asserted_config_values.get("model").cloned())
                                        .or_else(|| {
                                            self.snapshot.env.get("DIMO_DEFAULT_MODEL").cloned()
                                        })
                                };
                                let custom_base_url = ["ANTHROPIC_BASE_URL", "OPENAI_BASE_URL"]
                                    .into_iter()
                                    .filter_map(|k| {
                                        self.snapshot
                                            .env
                                            .get(k)
                                            .or_else(|| self.snapshot.launch_lock.env.get(k))
                                    })
                                    .map(|u| u.trim())
                                    .any(|u| {
                                        !u.is_empty()
                                            && !u.contains("api.anthropic.com")
                                            && !u.contains("api.openai.com")
                                    });
                                if let Some(mismatch) =
                                    crate::end_turn_usage::check_launch_vs_served_model(
                                        requested_model.as_deref(),
                                        served_model.as_deref(),
                                        custom_base_url,
                                    )
                                {
                                    self.emit(
                                        Some(session_id),
                                        Some(prompt_id),
                                        AgentEvent::SessionInfoUpdated {
                                            patch: serde_json::json!({
                                                "modelConsistencyWarning": mismatch,
                                            }),
                                        },
                                    );
                                }
                            }
                            self.emit(
                                Some(session_id),
                                Some(prompt_id),
                                AgentEvent::PromptFinished {
                                    finished: AgentPromptFinished {
                                        prompt_id,
                                        stop_reason: Some(format!("{:?}", response.stop_reason)),
                                        usage,
                                    },
                                },
                            );
                            if retire_after_graceful_close {
                                self.session_map.write().await.remove(&session_id);
                                self.session_controls.write().await.remove(&session_id);
                                self.emit_connection_status(
                                    AgentConnectionStatus::Disconnected,
                                    None,
                                    Some(session_id),
                                );
                                *self.active_prompt.lock().await = None;
                                return Ok(RunPromptOutcome::Closed);
                            }
                        }
                        Err(error) => {
                            let mut err_usage = crate::usage_from_error_data(error.data.as_ref());
                            if let Some(ref mut usage) = err_usage {
                                let mut controls = self.session_controls.write().await;
                                let state = controls.entry(session_id).or_default();
                                state.enrich_usage(usage);
                                state.merge_turn_usage(usage);
                                drop(controls);
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::Usage {
                                        usage: usage.clone(),
                                    },
                                );
                            }
                            let recorded_err_usage = self
                                .session_controls
                                .read()
                                .await
                                .get(&session_id)
                                .and_then(|state| state.last_turn_usage.clone())
                                .or(err_usage);
                            if is_incomplete_tool_call_acp_error(&error) && turn_probe.has_output()
                            {
                                self.record_turn_end(
                                    &acp_session_id,
                                    session_id,
                                    "end_turn",
                                    turn_started.elapsed().as_millis() as u64,
                                    recorded_err_usage.as_ref(),
                                )
                                .await;
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::RawAcpDiagnostic {
                                        raw: serde_json::json!({
                                            "type": "incomplete_tool_call",
                                            "message": format_incomplete_tool_call_message(&error.message),
                                            "data": error.data,
                                        }),
                                    },
                                );
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::PromptFinished {
                                        finished: AgentPromptFinished {
                                            prompt_id,
                                            stop_reason: Some("EndTurn".to_string()),
                                            usage: recorded_err_usage,
                                        },
                                    },
                                );
                                *self.active_prompt.lock().await = None;
                                return Ok(RunPromptOutcome::Settled);
                            }
                            self.record_turn_end(
                                &acp_session_id,
                                session_id,
                                "error",
                                turn_started.elapsed().as_millis() as u64,
                                recorded_err_usage.as_ref(),
                            )
                            .await;
                            let error_event = format_acp_prompt_error(
                                &error,
                                &self.stderr_tail,
                                stderr_mark,
                            );
                            if let Some(outcome) = self
                                .maybe_handle_antigravity_recovery_failure(
                                    session_id,
                                    prompt_id,
                                    &error_event.message,
                                )
                                .await
                            {
                                return Ok(outcome);
                            }
                            if error_event.code.as_deref() == Some("agent_connection_lost") {
                                self.session_map.write().await.remove(&session_id);
                                self.session_controls.write().await.remove(&session_id);
                                self.emit_connection_status(
                                    AgentConnectionStatus::Failed,
                                    Some(error_event.message.clone()),
                                    None,
                                );
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::Error { error: error_event },
                                );
                                *self.active_prompt.lock().await = None;
                                return Ok(RunPromptOutcome::Closed);
                            }
                            self.emit(
                                Some(session_id),
                                Some(prompt_id),
                                AgentEvent::Error { error: error_event },
                            );
                        }
                    }
                    *self.active_prompt.lock().await = None;
                    return Ok(RunPromptOutcome::Settled);
                }
                // Idle & silence-advisory watchdog. Uses a persistent interval so
                // noisy frames cannot starve ticks. Emits `WaitingModel` once per
                // 15s silence window when idle, exempts interactive waits, and
                // enforces a bounded `tool_silence_ceiling` even when tools are
                // marked running so a silent hung tool cannot hang a turn forever.
                _ = watchdog_tick.tick() => {
                    let interactive_blocked = prompt_idle_watchdog_blocked(
                        self.has_pending_permission_for(session_id).await,
                        self.has_pending_elicitation_for(session_id).await,
                        self.has_running_terminal_for(session_id).await
                            || self.has_running_async_tasks_for(session_id).await,
                    );
                    let has_running_tools = turn_probe.has_running_tools();
                    let elapsed = self
                        .last_activity
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .elapsed();
                    match evaluate_prompt_watchdog(
                        elapsed,
                        has_running_tools,
                        interactive_blocked,
                        idle_timeout,
                        tool_silence_ceiling,
                    ) {
                        WatchdogVerdict::ExemptInteractive => {
                            *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) =
                                Instant::now();
                            turn_probe.note_progress();
                            continue;
                        }
                        WatchdogVerdict::Continue => {
                            if !has_running_tools
                                && turn_probe
                                    .should_emit_waiting_model(SILENT_WAIT_ADVISORY_THRESHOLD)
                            {
                                turn_probe.mark_waiting_model_emitted();
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::RequestActivity {
                                        prompt_id,
                                        activity: crate::request_status::RequestActivity::phase(
                                            crate::request_status::RequestPhase::WaitingModel,
                                        ),
                                    },
                                );
                            }
                            continue;
                        }
                        WatchdogVerdict::TimedOut {
                            timeout,
                            is_tool_silence,
                        } => {
                            self.cancel_pending_interactions(session_id).await;
                            let _ = conn.send_notification(CancelNotification::new(
                                SessionId::new(acp_session_id.clone()),
                            ));
                            let reason = if is_tool_silence {
                                "tool_silence_timeout"
                            } else {
                                "idle_timeout"
                            };
                            // Unbind the retired live connection without emitting
                            // `SessionInvalidated` (which clears `external_session_id`
                            // and sets `resume_allowed = 0`), so reconnecting resumes
                            // the saved thread instead of starting a fresh one.
                            self.session_map.write().await.remove(&session_id);
                            self.record_turn_end(
                                &acp_session_id,
                                session_id,
                                reason,
                                turn_started.elapsed().as_millis() as u64,
                                None,
                            )
                            .await;
                            let message = if is_tool_silence {
                                format!(
                                    "Running tool produced no ACP activity for {}s. The request ended because the configured tool silence timeout elapsed.",
                                    elapsed.as_secs()
                                )
                            } else {
                                format!(
                                    "No ACP activity was received for {}s. The request ended because the configured idle timeout elapsed.",
                                    elapsed.as_secs()
                                )
                            };
                            self.emit(
                                Some(session_id),
                                Some(prompt_id),
                                AgentEvent::Error {
                                    error: AgentErrorEvent {
                                        message,
                                        code: Some(reason.to_string()),
                                        raw: Some(serde_json::json!({
                                            "elapsed_secs": elapsed.as_secs(),
                                            "timeout_secs": timeout.as_secs(),
                                            "running_tools": is_tool_silence,
                                        })),
                                    },
                                },
                            );
                            if let Ok(mut guard) = self.active_turn_probe.lock() {
                                *guard = None;
                            }
                            *self.active_prompt.lock().await = None;
                            return Ok(RunPromptOutcome::RetireConnection);
                        }
                    }
                }
                command = cmd_rx.recv() => {
                    match command {
                        Some(AgentConnectionCommand::Cancel {
                            session_id: cancel_session,
                            prompt_id: cancel_prompt,
                            result_tx,
                        }) if cancel_session == session_id && cancel_prompt == prompt_id => {
                            self.cancel_pending_interactions(session_id).await;
                            let mut extra_cancel_txs: Vec<oneshot::Sender<bool>> = Vec::new();
                            let acknowledged = if conn
                                .send_notification(CancelNotification::new(SessionId::new(
                                    acp_session_id.clone(),
                                )))
                                .is_ok()
                            {
                                // Hold the turn open until the agent acknowledges by
                                // answering `session/prompt`. Anything it streams in the
                                // meantime still belongs to *this* prompt. Disconnect
                                // must still be able to abort this wait — otherwise
                                // `run_prompt` owns `cmd_rx` for up to 10s and the
                                // outer loop never sees Closed.
                                let cancel_deadline =
                                    tokio::time::sleep(CANCEL_ACKNOWLEDGEMENT_TIMEOUT);
                                tokio::pin!(cancel_deadline);
                                loop {
                                    tokio::select! {
                                        _ = &mut prompt_future => break true,
                                        _ = &mut cancel_deadline => break false,
                                        command = cmd_rx.recv() => {
                                            match command {
                                                Some(AgentConnectionCommand::Disconnect) | None => {
                                                    self.session_map.write().await.remove(&session_id);
                                                    if let Ok(mut guard) = self.active_turn_probe.lock() {
                                                        *guard = None;
                                                    }
                                                    *self.active_prompt.lock().await = None;
                                                    self.record_turn_end(
                                                        &acp_session_id,
                                                        session_id,
                                                        "cancelled",
                                                        turn_started.elapsed().as_millis() as u64,
                                                        None,
                                                    )
                                                    .await;
                                                    self.emit(
                                                        Some(session_id),
                                                        Some(prompt_id),
                                                        AgentEvent::PromptFinished {
                                                            finished: AgentPromptFinished {
                                                                prompt_id,
                                                                stop_reason: Some("cancelled".to_string()),
                                                                usage: None,
                                                            },
                                                        },
                                                    );
                                                    let _ = result_tx.send(false);
                                                    for tx in extra_cancel_txs {
                                                        let _ = tx.send(false);
                                                    }
                                                    return Ok(RunPromptOutcome::Closed);
                                                }
                                                Some(AgentConnectionCommand::Cancel {
                                                    result_tx: extra_tx,
                                                    ..
                                                }) => {
                                                    extra_cancel_txs.push(extra_tx);
                                                }
                                                Some(AgentConnectionCommand::Prompt {
                                                    session_id: rejected_session,
                                                    prompt_id: rejected_prompt,
                                                    ..
                                                }) => {
                                                    self.emit(
                                                        Some(rejected_session),
                                                        Some(rejected_prompt),
                                                        AgentEvent::Error {
                                                            error: AgentErrorEvent {
                                                                message: "The agent connection was busy with another conversation's turn. Send again.".to_string(),
                                                                code: Some("prompt_conflict".to_string()),
                                                                raw: Some(serde_json::json!({
                                                                    "activePromptId": prompt_id.to_string(),
                                                                    "activeSessionId": session_id.to_string(),
                                                                })),
                                                            },
                                                        },
                                                    );
                                                }
                                                Some(other) => {
                                                    self.handle_non_prompt_phase_command(
                                                        other,
                                                        session_id,
                                                        prompt_id,
                                                        "ignored_command_during_cancel_handshake",
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            } else {
                                false
                            };
                            if !acknowledged {
                                // The prompt is still outstanding and the agent may
                                // keep emitting for it. Unbind the ACP session and
                                // retire the live process without wiping the persisted
                                // thread binding so the next turn resumes cleanly.
                                self.session_map.write().await.remove(&session_id);
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::RawAcpDiagnostic {
                                        raw: serde_json::json!({
                                            "kind": "cancel_not_acknowledged",
                                            "timeoutSecs": CANCEL_ACKNOWLEDGEMENT_TIMEOUT.as_secs(),
                                            "acpSessionId": acp_session_id,
                                        }),
                                    },
                                );
                            }
                            self.record_turn_end(
                                &acp_session_id,
                                session_id,
                                "cancelled",
                                turn_started.elapsed().as_millis() as u64,
                                None,
                            )
                            .await;
                            self.emit(
                                Some(session_id),
                                Some(prompt_id),
                                AgentEvent::PromptFinished {
                                    finished: AgentPromptFinished {
                                        prompt_id,
                                        stop_reason: Some("cancelled".to_string()),
                                        usage: None,
                                    },
                                },
                            );
                            if let Ok(mut guard) = self.active_turn_probe.lock() {
                                *guard = None;
                            }
                            *self.active_prompt.lock().await = None;
                            if !acknowledged {
                                // Leaving this process alive holds the agent's
                                // thread-writer lock. The next `session/new` or
                                // `session/resume` then either hangs every
                                // conversation or attaches to another session's
                                // context. Tear the connection down so follow-up
                                // resumes this conversation's stored ACP id on a
                                // fresh process.
                                tracing::warn!(
                                    session_id = %session_id.0,
                                    acp_session_id = %acp_session_id,
                                    timeout_secs = CANCEL_ACKNOWLEDGEMENT_TIMEOUT.as_secs(),
                                    "session/cancel was not acknowledged; relaunching the agent connection"
                                );
                            }
                            let _ = result_tx.send(acknowledged);
                            for tx in extra_cancel_txs {
                                let _ = tx.send(acknowledged);
                            }
                            return Ok(if acknowledged {
                                RunPromptOutcome::Settled
                            } else {
                                RunPromptOutcome::RetireConnection
                            });
                        }
                        Some(AgentConnectionCommand::Prompt {
                            session_id: rejected_session,
                            prompt_id: rejected_prompt,
                            ..
                        }) => {
                            // `run_prompt` owns the command loop until this turn
                            // settles, so a prompt for a *different* session sharing
                            // this connection cannot be served. Dropping it silently
                            // left that conversation's Turn `running` forever (its
                            // stop button never returned to send). Fail the Turn
                            // instead; the prompt queue is per session, so this is
                            // only reachable when a connection is shared.
                            self.emit(
                                Some(rejected_session),
                                Some(rejected_prompt),
                                AgentEvent::Error {
                                    error: AgentErrorEvent {
                                        message: "The agent connection was busy with another conversation's turn. Send again.".to_string(),
                                        code: Some("prompt_conflict".to_string()),
                                        raw: Some(serde_json::json!({
                                            "activePromptId": prompt_id.to_string(),
                                            "activeSessionId": session_id.to_string(),
                                        })),
                                    },
                                },
                            );
                        }
                        Some(AgentConnectionCommand::Steer {
                            session_id: steer_session,
                            expected_prompt_id,
                            blocks,
                            display_blocks,
                            result_tx,
                        }) => {
                            if steer_session != session_id || expected_prompt_id != prompt_id {
                                let _ = result_tx.send(Err(AgentError::PromptConflict {
                                    expected: expected_prompt_id.to_string(),
                                    active: prompt_id.to_string(),
                                }));
                                continue;
                            }
                            if !self.capabilities.read().await.steering {
                                let _ = result_tx.send(Err(AgentError::SteeringUnsupported));
                                continue;
                            }
                            let steer_blocks: Vec<ContentBlock> =
                                blocks.into_iter().map(agent_block_to_acp).collect();
                            let recorded_steer_blocks: Vec<ContentBlock> = display_blocks
                                .map(|blocks| blocks.into_iter().map(agent_block_to_acp).collect())
                                .unwrap_or_else(|| steer_blocks.clone());
                            if crate::native_steering::supports_concurrent_prompt_steering(
                                &self.snapshot.agent_id,
                            ) {
                                self.spawn_concurrent_prompt_steer(
                                    conn,
                                    acp_session_id.clone(),
                                    steer_blocks,
                                    recorded_steer_blocks,
                                    result_tx,
                                );
                                continue;
                            }
                            let request = AcpSteerRequest {
                                session_id: acp_session_id.clone(),
                                prompt: steer_blocks,
                                meta: serde_json::json!({
                                    "steering": { "idleBehavior": "promptRequired" }
                                }),
                            };
                            // Drive steer off the prompt select loop with an explicit timeout
                            // so a hung agent on `_session/steering` can never freeze
                            // `Cancel`, `Disconnect`, or the idle watchdog.
                            let steer_conn = conn.clone();
                            let steer_runner = self.clone();
                            let steer_acp_session_id = acp_session_id.clone();
                            tokio::spawn(async move {
                                let result = await_steer_with_timeout(
                                    ACP_STEER_TIMEOUT,
                                    steer_conn.send_request(request).block_task(),
                                )
                                .await;
                                if result.as_ref().is_ok_and(|receipt| {
                                    receipt.outcome == AgentSteerOutcome::Injected
                                }) {
                                    *steer_runner
                                        .last_activity
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner()) = Instant::now();
                                    steer_runner
                                        .record_steer(&steer_acp_session_id, &recorded_steer_blocks)
                                        .await;
                                }
                                let _ = result_tx.send(result);
                            });
                        }
                        Some(AgentConnectionCommand::Disconnect) | None => {
                            // The connection is going away mid-turn. Fail the turn
                            // so it doesn't hang at "生成中"; clear the cursor so
                            // run()'s fallback doesn't double-emit.
                            self.cancel_pending_interactions(session_id).await;
                            let _ = conn.send_notification(CancelNotification::new(SessionId::new(
                                acp_session_id.clone(),
                            )));
                            self.record_turn_end(
                                &acp_session_id,
                                session_id,
                                "cancelled",
                                turn_started.elapsed().as_millis() as u64,
                                None,
                            )
                            .await;
                            self.emit(
                                Some(session_id),
                                Some(prompt_id),
                                AgentEvent::Error {
                                    error: AgentErrorEvent {
                                        message: CONNECTION_CLOSED_TURN_MESSAGE.to_string(),
                                        code: Some("connection_closed".to_string()),
                                        raw: None,
                                    },
                                },
                            );
                            if let Ok(mut guard) = self.active_turn_probe.lock() {
                                *guard = None;
                            }
                            *self.active_prompt.lock().await = None;
                            return Ok(RunPromptOutcome::Closed);
                        }
                        Some(AgentConnectionCommand::RespondPermission { permission_id, response }) => {
                            // The user acted — treat as activity so the watchdog
                            // doesn't fire on the freshly-resumed turn.
                            *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                            turn_probe.note_progress();
                            self.respond_pending_permission(&permission_id, response).await;
                        }
                        Some(AgentConnectionCommand::SetAutoApproveMode { mode }) => {
                            *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                            turn_probe.note_progress();
                            self.set_connection_auto_approve_mode(mode).await;
                        }
                        Some(AgentConnectionCommand::RespondElicitation { elicitation_id, response }) => {
                            *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                            turn_probe.note_progress();
                            self.respond_pending_elicitation(&elicitation_id, response).await;
                        }
                        Some(
                            cmd @ (AgentConnectionCommand::ForkSession { .. }
                            | AgentConnectionCommand::ListSessions { .. }
                            | AgentConnectionCommand::DeleteSession { .. }
                            | AgentConnectionCommand::SetSessionMode { .. }
                            | AgentConnectionCommand::SetSessionConfigOption { .. }
                            | AgentConnectionCommand::PrepareSession { .. }
                            | AgentConnectionCommand::ResumeSession { .. }
                            | AgentConnectionCommand::DiscardSession { .. }
                            | AgentConnectionCommand::RollbackTurns { .. }),
                        ) => {
                            let _ = Self::reject_busy_turn_command(cmd);
                        }
                        Some(AgentConnectionCommand::GoalControl {
                            session_id: control_session,
                            action,
                            result_tx,
                        }) => {
                            *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                            let result = self
                                .execute_goal_control(
                                    conn,
                                    control_session,
                                    &action,
                                    control_session != session_id,
                                )
                                .await;
                            let _ = result_tx.send(result);
                        }
                        Some(AgentConnectionCommand::StopAsyncTask {
                            session_id: task_session,
                            task_id,
                            result_tx,
                        }) => {
                            *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                            let result = self
                                .execute_stop_async_task(conn, task_session, &task_id)
                                .await;
                            let _ = result_tx.send(result);
                        }
                        Some(AgentConnectionCommand::Cancel {
                            session_id: cancel_session,
                            prompt_id: cancel_prompt,
                            result_tx,
                        }) => {
                            let _ = result_tx.send(true);
                            self.emit(
                                Some(session_id),
                                Some(prompt_id),
                                AgentEvent::RawAcpDiagnostic {
                                    raw: serde_json::json!({
                                        "kind": "ignored_cancel_for_inactive_prompt",
                                        "cancel_session_id": cancel_session,
                                        "cancel_prompt_id": cancel_prompt,
                                    }),
                                },
                            );
                        }
                    }
                }
            }
        }
    }

    fn reject_busy_turn_command(command: AgentConnectionCommand) -> Option<AgentConnectionCommand> {
        match command {
            AgentConnectionCommand::ForkSession { result_tx, .. } => {
                // A fork can't be taken mid-turn: the session state is
                // actively mutating, so we'd branch a partial context.
                // Answer the waiting caller with an accurate error instead
                // of dropping result_tx (a dropped sender surfaces as the
                // misleading "connection closed before session fork").
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot fork the session while a turn is in progress; wait for it to finish"
                        .into(),
                )));
                None
            }
            AgentConnectionCommand::ListSessions { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot list sessions while a turn is in progress".into(),
                )));
                None
            }
            AgentConnectionCommand::DeleteSession { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot delete a session while a turn is in progress".into(),
                )));
                None
            }
            AgentConnectionCommand::SetSessionMode { result_tx, .. }
            | AgentConnectionCommand::SetSessionConfigOption { result_tx, .. } => {
                // Applying these mid-turn would block this loop on a
                // request the agent may not answer until the turn ends.
                // Reject; the caller keeps the choice as a next-turn
                // override instead.
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot change session settings while a turn is in progress; the choice will apply on the next turn"
                        .into(),
                )));
                None
            }
            AgentConnectionCommand::PrepareSession { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot prepare a session while a turn is in progress".into(),
                )));
                None
            }
            AgentConnectionCommand::ResumeSession { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot resume a session while a turn is in progress".into(),
                )));
                None
            }
            AgentConnectionCommand::DiscardSession { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot discard a session while a turn is in progress".into(),
                )));
                None
            }
            AgentConnectionCommand::RollbackTurns { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot rollback turns while a turn is in progress".into(),
                )));
                None
            }
            other => Some(other),
        }
    }

    pub(crate) fn handle_non_prompt_phase_command(
        &self,
        command: AgentConnectionCommand,
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        diagnostic_kind: &str,
    ) {
        match command {
            cmd @ (AgentConnectionCommand::ForkSession { .. }
            | AgentConnectionCommand::ListSessions { .. }
            | AgentConnectionCommand::DeleteSession { .. }
            | AgentConnectionCommand::SetSessionMode { .. }
            | AgentConnectionCommand::SetSessionConfigOption { .. }
            | AgentConnectionCommand::PrepareSession { .. }
            | AgentConnectionCommand::ResumeSession { .. }
            | AgentConnectionCommand::DiscardSession { .. }
            | AgentConnectionCommand::RollbackTurns { .. }) => {
                let _ = Self::reject_busy_turn_command(cmd);
            }
            AgentConnectionCommand::Steer { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot steer while a turn is in progress".into(),
                )));
            }
            AgentConnectionCommand::GoalControl { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot control session goals while a turn is in progress".into(),
                )));
            }
            AgentConnectionCommand::StopAsyncTask { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "cannot stop an async task while a turn is in progress".into(),
                )));
            }
            AgentConnectionCommand::Cancel {
                session_id: cancel_session,
                prompt_id: cancel_prompt,
                result_tx,
            } => {
                let _ = result_tx.send(true);
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::RawAcpDiagnostic {
                        raw: serde_json::json!({
                            "kind": "ignored_cancel_for_inactive_prompt",
                            "cancel_session_id": cancel_session,
                            "cancel_prompt_id": cancel_prompt,
                        }),
                    },
                );
            }
            other @ (AgentConnectionCommand::Prompt { .. }
            | AgentConnectionCommand::Disconnect
            | AgentConnectionCommand::RespondPermission { .. }
            | AgentConnectionCommand::SetAutoApproveMode { .. }
            | AgentConnectionCommand::RespondElicitation { .. }) => {
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::RawAcpDiagnostic {
                        raw: serde_json::json!({
                            "kind": diagnostic_kind,
                            "command": format!("{other:?}"),
                        }),
                    },
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
