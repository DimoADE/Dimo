use std::time::Duration;

use super::*;

const SESSION_CONTENTION_RETRIES: u32 = 4;
const SESSION_CONTENTION_BACKOFF: Duration = Duration::from_millis(400);

impl AgentConnectionRunner {
    pub(in crate::manager) async fn ensure_acp_session(
        &self,
        conn: &ConnectionTo<Agent>,
        working_dir: &Path,
        session_id: AgentSessionId,
        companion_capabilities: CompanionCapabilities,
    ) -> Result<String, acp::Error> {
        if let Some(existing) = self.session_map.read().await.get(&session_id).cloned()
            && crate::is_restorable_acp_session_id(&existing)
        {
            self.emit_session_bind_ready(session_id, existing.clone());
            return Ok(existing);
        }

        // session/new is only for PrepareSession (a conversation that does not
        // yet own a thread) and for fork, which creates a new Conversation.
        // Prompt must never reach here: that would stuff a new Codex thread
        // into an existing Dimo Conversation.
        let acp_session_id = self
            .new_acp_session(conn, working_dir, session_id, companion_capabilities, None)
            .await?;
        Ok(acp_session_id)
    }

    pub(in crate::manager) async fn load_or_new_acp_session(
        &self,
        conn: &ConnectionTo<Agent>,
        working_dir: &Path,
        session_id: AgentSessionId,
        external_session_id: String,
        support: SessionRestoreSupport,
        companion_capabilities: CompanionCapabilities,
    ) -> AgentResult<(String, Option<crate::conversation::SessionRecoveryStrategy>)> {
        crate::session_bind_metrics::record_connect_start(
            session_id.0,
            &self.snapshot.agent_id,
            true,
            if support.resume {
                "resume"
            } else if support.load {
                "load"
            } else {
                "new"
            },
        );
        let mapped = self.session_map.read().await.get(&session_id).cloned();
        match mapped_resume_action(mapped.as_deref(), &external_session_id) {
            MappedResume::Reuse(existing) => {
                self.maybe_rebind_acp_session_for_additional_directories(
                    conn,
                    working_dir,
                    session_id,
                    &existing,
                    companion_capabilities,
                )
                .await;
                self.emit_session_bind_ready(session_id, existing.clone());
                return Ok((existing, None));
            }
            MappedResume::LoadRequested { unbind_stale } => {
                if unbind_stale {
                    tracing::warn!(
                        session_id = %session_id.0,
                        bound = %mapped.as_deref().unwrap_or(""),
                        requested = %external_session_id,
                        "ACP session map pointed at a different external id; restoring the conversation's stored session"
                    );
                    self.session_map.write().await.remove(&session_id);
                    self.clear_bound_additional_directories(session_id).await;
                }
            }
        }

        let session_working_dir = self
            .resolve_session_working_dir(working_dir, &external_session_id)
            .await;
        let mut resume_auth_error: Option<acp::Error> = None;
        if support.resume {
            *self.pending_session_id.lock().await = Some(session_id);
            self.emit_connection_status(AgentConnectionStatus::Recovering, None, Some(session_id));
            let resume_result = self
                .send_resume_session_rpc(
                    conn,
                    &session_working_dir,
                    session_id,
                    &external_session_id,
                    companion_capabilities,
                )
                .await;
            match resume_result {
                Ok((response, raw_models, applied_dirs)) => {
                    self.record_session_header(session_id, &external_session_id);
                    self.session_map
                        .write()
                        .await
                        .insert(session_id, external_session_id.clone());
                    self.record_bound_additional_directories(session_id, applied_dirs)
                        .await;
                    self.emit_session_linked(session_id, external_session_id.clone())
                        .await;
                    let raw_wire_mode = raw_wire_mode_from_acp(
                        response.modes.as_ref(),
                        response.config_options.as_deref(),
                    );
                    let (modes, config_options, vendor_config) =
                        session_controls_with_models_and_vendor_fallback(
                            response.modes,
                            response.config_options,
                            response.meta.as_ref(),
                            raw_models.as_ref(),
                            self.snapshot.agent_id.as_str(),
                        );
                    self.emit_session_controls(
                        conn,
                        &external_session_id,
                        session_id,
                        modes,
                        config_options,
                        vendor_config,
                        response.meta.as_ref(),
                        raw_models.as_ref(),
                        session_model_ids(raw_models.as_ref()),
                        raw_wire_mode,
                        false,
                    )
                    .await;
                    *self.pending_session_id.lock().await = None;
                    return Ok((
                        external_session_id,
                        Some(crate::conversation::SessionRecoveryStrategy::Resumed),
                    ));
                }
                Err(error) => {
                    *self.pending_session_id.lock().await = None;
                    crate::session_bind_metrics::record_resume_fell_through_to_load(
                        session_id.0,
                        &error.to_string(),
                    );
                    if matches!(
                        classify_session_load_error(&error),
                        SessionLoadFailureReason::AuthenticationRequired { .. }
                    ) {
                        resume_auth_error = Some(error);
                    }
                }
            }
        }

        // Always try load after resume misses. Some agents implement load
        // without advertising it; falling through to session/new would stitch a
        // cold thread into this conversation.
        let attempted_load = true;
        let load_result = if attempted_load {
            *self.pending_session_id.lock().await = Some(session_id);
            self.begin_load_replay(session_id, &external_session_id)
                .await;
            self.emit_connection_status(AgentConnectionStatus::Recovering, None, Some(session_id));
            let result = self
                .send_load_session_rpc(
                    conn,
                    &session_working_dir,
                    session_id,
                    &external_session_id,
                    companion_capabilities,
                )
                .await;
            self.end_load_replay(session_id, &external_session_id, result.is_ok())
                .await;
            result
        } else if let Some(error) = resume_auth_error {
            Err(error)
        } else {
            Err(acp::Error::method_not_found())
        };

        match load_result {
            Ok((response, raw_models, applied_dirs)) => {
                self.record_session_header(session_id, &external_session_id);
                self.session_map
                    .write()
                    .await
                    .insert(session_id, external_session_id.clone());
                self.record_bound_additional_directories(session_id, applied_dirs)
                    .await;
                self.emit_session_linked(session_id, external_session_id.clone())
                    .await;
                let raw_wire_mode = raw_wire_mode_from_acp(
                    response.modes.as_ref(),
                    response.config_options.as_deref(),
                );
                let (modes, config_options, vendor_config) =
                    session_controls_with_models_and_vendor_fallback(
                        response.modes,
                        response.config_options,
                        response.meta.as_ref(),
                        raw_models.as_ref(),
                        self.snapshot.agent_id.as_str(),
                    );
                self.emit_session_controls(
                    conn,
                    &external_session_id,
                    session_id,
                    modes,
                    config_options,
                    vendor_config,
                    response.meta.as_ref(),
                    raw_models.as_ref(),
                    session_model_ids(raw_models.as_ref()),
                    raw_wire_mode,
                    false,
                )
                .await;
                *self.pending_session_id.lock().await = None;
                Ok((
                    external_session_id,
                    Some(crate::conversation::SessionRecoveryStrategy::Loaded),
                ))
            }
            Err(error) => {
                *self.pending_session_id.lock().await = None;
                self.resolve_session_load_failure(
                    conn,
                    working_dir,
                    session_id,
                    &external_session_id,
                    companion_capabilities,
                    error,
                    attempted_load,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::manager) async fn resolve_session_load_failure(
        &self,
        conn: &ConnectionTo<Agent>,
        working_dir: &Path,
        session_id: AgentSessionId,
        failed_sid: &str,
        companion_capabilities: CompanionCapabilities,
        error: acp::Error,
        attempted_load: bool,
    ) -> AgentResult<(String, Option<crate::conversation::SessionRecoveryStrategy>)> {
        let a_level = classify_session_load_error(&error);
        let classified = classified_load_failure_reason(&a_level, &error.to_string(), failed_sid);
        let action = decide_session_load_failure(
            &self.snapshot.agent_id,
            &a_level,
            classified.as_ref(),
            attempted_load,
            is_method_not_found_error(&error),
        );
        tracing::info!(
            session_id = %session_id.0,
            failed_sid,
            code = classified.as_ref().map(|reason| reason.code()).unwrap_or("none"),
            ?action,
            attempted_load,
            "ACP session/load classified"
        );

        match action {
            SessionLoadFailureAction::StopForAuth { message } => {
                return self.stop_connect_for_auth(session_id, message).await;
            }
            SessionLoadFailureAction::Banner(reason) => {
                self.emit_session_load_failed(session_id, reason.clone());
                self.emit_connection_status(
                    AgentConnectionStatus::Failed,
                    Some(error.to_string()),
                    Some(session_id),
                );
                return Err(AgentError::SessionLoadFailed(reason));
            }
            SessionLoadFailureAction::ToastThenNew => {
                self.emit(
                    Some(session_id),
                    None,
                    AgentEvent::Error {
                        error: AgentErrorEvent {
                            message: format!("Failed to load session, starting new: {error}"),
                            code: None,
                            raw: None,
                        },
                    },
                );
            }
            SessionLoadFailureAction::SilentNew => {}
        }

        // Last-resort session/new on THIS conversation's connection only.
        // The previous sid is not passed to the agent (that would mix threads);
        // the Conversation event log records continues_from for UI continuity.
        let acp_session_id = self
            .new_acp_session(
                conn,
                working_dir,
                session_id,
                companion_capabilities,
                Some(failed_sid),
            )
            .await
            .map_err(|error| map_acp_session_error("ACP session/new after load failed", error))?;
        Ok((
            acp_session_id,
            Some(crate::conversation::SessionRecoveryStrategy::CreatedNewSession),
        ))
    }

    pub(in crate::manager) async fn stop_connect_for_auth(
        &self,
        session_id: AgentSessionId,
        message: String,
    ) -> AgentResult<(String, Option<crate::conversation::SessionRecoveryStrategy>)> {
        self.emit_connection_status(
            AgentConnectionStatus::Failed,
            Some(message.clone()),
            Some(session_id),
        );
        self.emit(
            Some(session_id),
            None,
            AgentEvent::Error {
                error: AgentErrorEvent {
                    message: message.clone(),
                    code: Some("auth_required".into()),
                    raw: None,
                },
            },
        );
        Err(AgentError::AuthenticationRequired(message))
    }

    /// When `additional_directories` changes on a live ACP connection whose
    /// server advertised `additionalDirectories`, rebind the active ACP session
    /// via `session/resume` (falling back to `session/load` with replay
    /// suppression) so the server receives the updated directory list before
    /// the next prompt turn. Never falls back to `session/new`.
    pub(in crate::manager) async fn maybe_rebind_acp_session_for_additional_directories(
        &self,
        conn: &ConnectionTo<Agent>,
        working_dir: &Path,
        session_id: AgentSessionId,
        acp_session_id: &str,
        companion_capabilities: CompanionCapabilities,
    ) {
        if !self.capabilities.read().await.additional_directories {
            return;
        }
        let current_dirs = self.current_additional_directories().await;
        let bound_dirs = self
            .bound_additional_directories
            .read()
            .await
            .get(&session_id)
            .cloned();
        if bound_dirs
            .as_deref()
            .is_some_and(|bound| additional_directories_equal(bound, &current_dirs))
        {
            self.last_failed_additional_directories
                .write()
                .await
                .remove(&session_id);
            return;
        }
        let last_failed_dirs = self
            .last_failed_additional_directories
            .read()
            .await
            .get(&session_id)
            .cloned();
        if let Some(failed) = last_failed_dirs.as_deref() {
            if additional_directories_equal(failed, &current_dirs) {
                return;
            }
            self.last_failed_additional_directories
                .write()
                .await
                .remove(&session_id);
        }

        let session_working_dir = self
            .resolve_session_working_dir(working_dir, acp_session_id)
            .await;
        let supports_resume = self.capabilities.read().await.resume_session;
        *self.pending_session_id.lock().await = Some(session_id);
        let resume_err = if supports_resume {
            match self
                .send_resume_session_rpc(
                    conn,
                    &session_working_dir,
                    session_id,
                    acp_session_id,
                    companion_capabilities,
                )
                .await
            {
                Ok((response, raw_models, applied_dirs)) => {
                    self.record_bound_additional_directories(session_id, applied_dirs)
                        .await;
                    self.reconcile_rebound_session_controls(
                        conn,
                        acp_session_id,
                        session_id,
                        response.modes,
                        response.config_options,
                        response.meta.as_ref(),
                        raw_models.as_ref(),
                    )
                    .await;
                    *self.pending_session_id.lock().await = None;
                    tracing::info!(
                        session_id = %session_id.0,
                        acp_session_id,
                        "rebound ACP session via session/resume after additional_directories update"
                    );
                    return;
                }
                Err(err) => Some(err),
            }
        } else {
            None
        };

        self.begin_load_replay(session_id, acp_session_id).await;
        let load_result = self
            .send_load_session_rpc(
                conn,
                &session_working_dir,
                session_id,
                acp_session_id,
                companion_capabilities,
            )
            .await;
        self.end_load_replay(session_id, acp_session_id, load_result.is_ok())
            .await;

        match load_result {
            Ok((response, raw_models, applied_dirs)) => {
                self.record_bound_additional_directories(session_id, applied_dirs)
                    .await;
                self.reconcile_rebound_session_controls(
                    conn,
                    acp_session_id,
                    session_id,
                    response.modes,
                    response.config_options,
                    response.meta.as_ref(),
                    raw_models.as_ref(),
                )
                .await;
                *self.pending_session_id.lock().await = None;
                tracing::info!(
                    session_id = %session_id.0,
                    acp_session_id,
                    "rebound ACP session via session/load after additional_directories update"
                );
            }
            Err(load_err) => {
                *self.pending_session_id.lock().await = None;
                self.last_failed_additional_directories
                    .write()
                    .await
                    .insert(session_id, normalize_additional_directories(&current_dirs));
                tracing::warn!(
                    session_id = %session_id.0,
                    acp_session_id,
                    resume_err = ?resume_err,
                    %load_err,
                    "failed to rebind ACP session after additional_directories update; continuing with existing bound session"
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn reconcile_rebound_session_controls(
        &self,
        conn: &ConnectionTo<Agent>,
        acp_session_id: &str,
        session_id: AgentSessionId,
        modes: Option<SessionModeState>,
        config_options: Option<Vec<AcpSessionConfigOption>>,
        meta: Option<&serde_json::Map<String, serde_json::Value>>,
        raw_models: Option<&serde_json::Value>,
    ) {
        let raw_wire_mode = raw_wire_mode_from_acp(modes.as_ref(), config_options.as_deref());
        let (modes, config_options, vendor_config) =
            session_controls_with_models_and_vendor_fallback(
                modes,
                config_options,
                meta,
                raw_models,
                self.snapshot.agent_id.as_str(),
            );
        let has_returned_controls = modes.is_some()
            || config_options
                .as_ref()
                .is_some_and(|options| !options.is_empty());
        if !has_returned_controls {
            if let Some(title) = acp_meta_session_title(meta) {
                self.emit(
                    Some(session_id),
                    None,
                    AgentEvent::SessionInfoUpdated {
                        patch: serde_json::json!({ "title": title }),
                    },
                );
            }
            return;
        }

        // Preserve previously confirmed mode/config picks across a mid-session
        // rebind while letting any explicit caller-queued overrides take precedence.
        let retained_asserted = self
            .session_controls
            .read()
            .await
            .get(&session_id)
            .map(|state| state.asserted_config_values.clone())
            .unwrap_or_default();
        if !retained_asserted.is_empty() {
            let mut prefs = self.preferred_controls.write().await;
            let entry = prefs.entry(session_id).or_default();
            if entry.mode.as_deref().is_none_or(str::is_empty)
                && let Some(mode) = retained_asserted.get("mode")
            {
                entry.mode = Some(mode.clone());
            }
            for (key, value) in retained_asserted {
                if key == "mode" {
                    continue;
                }
                if !entry.config.iter().any(|item| item.key == key) {
                    entry.config.push(AgentSessionConfigOverride { key, value });
                }
            }
        }

        self.emit_session_controls(
            conn,
            acp_session_id,
            session_id,
            modes,
            config_options,
            vendor_config,
            meta,
            raw_models,
            session_model_ids(raw_models),
            raw_wire_mode,
            false,
        )
        .await;
    }

    /// Fork the live ACP session for `session_id`, returning the new (forked)
    /// external session id the agent created (branched from the original's
    /// context). Requires the agent to have advertised `session/fork`.
    pub(in crate::manager) async fn fork_acp_session(
        &self,
        conn: &ConnectionTo<Agent>,
        working_dir: &Path,
        session_id: AgentSessionId,
        companion_capabilities: CompanionCapabilities,
        fork_point: Option<crate::ForkPoint>,
    ) -> Result<String, acp::Error> {
        let acp_session_id = self
            .ensure_acp_session(conn, working_dir, session_id, companion_capabilities)
            .await?;
        let additional_directories = if self.capabilities.read().await.additional_directories {
            self.current_additional_directories().await
        } else {
            Vec::new()
        };
        let request = AcpForkSessionRequest {
            session_id: acp_session_id,
            cwd: working_dir.to_path_buf(),
            additional_directories,
            meta: crate::session_meta::session_request_meta(fork_point.as_ref())
                .map(serde_json::Value::Object),
        };
        let response = conn.send_request(request).block_task().await?;
        Ok(response.session_id.0.to_string())
    }

    pub(in crate::manager) async fn new_acp_session(
        &self,
        conn: &ConnectionTo<Agent>,
        working_dir: &Path,
        session_id: AgentSessionId,
        companion_capabilities: CompanionCapabilities,
        continues_from: Option<&str>,
    ) -> Result<String, acp::Error> {
        *self.pending_session_id.lock().await = Some(session_id);
        self.emit_connection_status(AgentConnectionStatus::Connecting, None, Some(session_id));
        let response = self
            .send_new_session_rpc(conn, working_dir, session_id, companion_capabilities)
            .await;
        let (response, raw_models, applied_dirs) = match response {
            Ok(response) => response,
            Err(error) => {
                *self.pending_session_id.lock().await = None;
                *self.status.lock().unwrap_or_else(|e| e.into_inner()) =
                    AgentConnectionStatus::Ready;
                return Err(error);
            }
        };
        let acp_session_id = response.session_id.0.to_string();
        if let Some(previous_sid) = continues_from {
            self.record_continuation_header(session_id, &acp_session_id, previous_sid);
        } else {
            self.record_session_header(session_id, &acp_session_id);
        }
        self.session_map
            .write()
            .await
            .insert(session_id, acp_session_id.clone());
        self.record_bound_additional_directories(session_id, applied_dirs)
            .await;
        self.emit_session_linked(session_id, acp_session_id.clone())
            .await;
        let raw_wire_mode = raw_wire_mode_from_acp(
            response.modes.as_ref(),
            response.config_options.as_deref(),
        );
        let (modes, config_options, vendor_config) =
            session_controls_with_models_and_vendor_fallback(
                response.modes,
                response.config_options,
                response.meta.as_ref(),
                raw_models.as_ref(),
                self.snapshot.agent_id.as_str(),
            );
        // `emit_session_controls` consumes the saved preferences. Snapshot them
        // first so ZCode can still confirm the mode that creates its backend.
        let zcode_preferences = if self.snapshot.agent_id.as_str() == "zcode" {
            self.preferred_controls
                .read()
                .await
                .get(&session_id)
                .cloned()
        } else {
            None
        };
        self.emit_session_controls(
            conn,
            &acp_session_id,
            session_id,
            modes,
            config_options,
            vendor_config,
            response.meta.as_ref(),
            raw_models.as_ref(),
            session_model_ids(raw_models.as_ref()),
            raw_wire_mode,
            true,
        )
        .await;
        if self.snapshot.agent_id.as_str() == "zcode"
            && let Err(error) = self
                .confirm_zcode_backend_session(
                    conn,
                    &acp_session_id,
                    session_id,
                    zcode_preferences.as_ref(),
                )
                .await
        {
            self.session_map.write().await.remove(&session_id);
            self.clear_bound_additional_directories(session_id).await;
            *self.pending_session_id.lock().await = None;
            self.emit_connection_status(
                AgentConnectionStatus::Failed,
                Some(error.to_string()),
                Some(session_id),
            );
            return Err(error);
        }
        *self.pending_session_id.lock().await = None;
        Ok(acp_session_id)
    }

    async fn send_new_session_rpc(
        &self,
        conn: &ConnectionTo<Agent>,
        working_dir: &Path,
        session_id: AgentSessionId,
        companion_capabilities: CompanionCapabilities,
    ) -> Result<(NewSessionResponse, Option<serde_json::Value>, Vec<PathBuf>), acp::Error> {
        let mut last_contention = None;
        for attempt in 0..=SESSION_CONTENTION_RETRIES {
            if attempt > 0 {
                tracing::info!(
                    attempt,
                    session_id = %session_id.0,
                    "ACP session/new retry after contention"
                );
                self.emit(
                    Some(session_id),
                    None,
                    AgentEvent::RawAcpDiagnostic {
                        raw: serde_json::json!({
                            "kind": crate::session_notice::SESSION_RECONNECT_PROGRESS_KIND,
                            "attempt": attempt,
                            "max_attempts": SESSION_CONTENTION_RETRIES,
                            "stage": "session/new",
                        }),
                    },
                );
                tokio::time::sleep(SESSION_CONTENTION_BACKOFF).await;
            }
            let current_dirs = self.current_additional_directories().await;
            let mut request = NewSessionRequest::new(working_dir.to_path_buf());
            if self.capabilities.read().await.additional_directories {
                request = request.additional_directories(current_dirs.clone());
            }
            request.mcp_servers = self
                .session_mcp_servers_with_companion(working_dir, session_id, companion_capabilities)
                .await;
            match conn
                .send_request(RawNewSessionRequest(request))
                .block_task()
                .await
                .and_then(deserialize_raw_session_response::<NewSessionResponse>)
            {
                Ok((response, raw_models)) => {
                    if self.snapshot.agent_id.as_str() == "antigravity"
                        && !response
                            .config_options
                            .as_deref()
                            .unwrap_or_default()
                            .iter()
                            .any(has_model_choices)
                        && session_model_ids(raw_models.as_ref()).is_empty()
                    {
                        return Err(acp::Error::into_internal_error(std::io::Error::other(
                            "Antigravity returned no models. Check the active account or gateway in Settings.",
                        )));
                    }
                    return Ok((response, raw_models, current_dirs));
                }
                Err(error) if is_session_contention_error(&error.to_string()) => {
                    last_contention = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_contention.expect("new_session contention retry records an error"))
    }

    async fn send_resume_session_rpc(
        &self,
        conn: &ConnectionTo<Agent>,
        working_dir: &Path,
        session_id: AgentSessionId,
        external_session_id: &str,
        companion_capabilities: CompanionCapabilities,
    ) -> Result<(ResumeSessionResponse, Option<serde_json::Value>, Vec<PathBuf>), acp::Error> {
        let mut last_contention = None;
        for attempt in 0..=SESSION_CONTENTION_RETRIES {
            if attempt > 0 {
                tracing::info!(
                    attempt,
                    session_id = %session_id.0,
                    "ACP session/resume retry after contention"
                );
                self.emit(
                    Some(session_id),
                    None,
                    AgentEvent::RawAcpDiagnostic {
                        raw: serde_json::json!({
                            "kind": crate::session_notice::SESSION_RECONNECT_PROGRESS_KIND,
                            "attempt": attempt,
                            "max_attempts": SESSION_CONTENTION_RETRIES,
                            "stage": "session/resume",
                        }),
                    },
                );
                tokio::time::sleep(SESSION_CONTENTION_BACKOFF).await;
            }
            let current_dirs = self.current_additional_directories().await;
            let mut request = ResumeSessionRequest::new(
                SessionId::new(external_session_id.to_string()),
                working_dir.to_path_buf(),
            );
            if self.capabilities.read().await.additional_directories {
                request = request.additional_directories(current_dirs.clone());
            }
            request = request.mcp_servers(
                self.session_mcp_servers_with_companion(
                    working_dir,
                    session_id,
                    companion_capabilities,
                )
                .await,
            );
            match conn
                .send_request(RawResumeSessionRequest(request))
                .block_task()
                .await
                .and_then(deserialize_raw_session_response::<ResumeSessionResponse>)
            {
                Ok((response, raw_models)) => return Ok((response, raw_models, current_dirs)),
                Err(error) if is_session_contention_error(&error.to_string()) => {
                    last_contention = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_contention.expect("resume contention retry records an error"))
    }

    async fn send_load_session_rpc(
        &self,
        conn: &ConnectionTo<Agent>,
        working_dir: &Path,
        session_id: AgentSessionId,
        external_session_id: &str,
        companion_capabilities: CompanionCapabilities,
    ) -> Result<(LoadSessionResponse, Option<serde_json::Value>, Vec<PathBuf>), acp::Error> {
        let mut last_contention = None;
        for attempt in 0..=SESSION_CONTENTION_RETRIES {
            if attempt > 0 {
                tracing::info!(
                    attempt,
                    session_id = %session_id.0,
                    "ACP session/load retry after contention"
                );
                self.emit(
                    Some(session_id),
                    None,
                    AgentEvent::RawAcpDiagnostic {
                        raw: serde_json::json!({
                            "kind": crate::session_notice::SESSION_RECONNECT_PROGRESS_KIND,
                            "attempt": attempt,
                            "max_attempts": SESSION_CONTENTION_RETRIES,
                            "stage": "session/load",
                        }),
                    },
                );
                tokio::time::sleep(SESSION_CONTENTION_BACKOFF).await;
            }
            let current_dirs = self.current_additional_directories().await;
            let mut request = LoadSessionRequest::new(
                SessionId::new(external_session_id.to_string()),
                working_dir.to_path_buf(),
            );
            if self.capabilities.read().await.additional_directories {
                request = request.additional_directories(current_dirs.clone());
            }
            request = request.mcp_servers(
                self.session_mcp_servers_with_companion(
                    working_dir,
                    session_id,
                    companion_capabilities,
                )
                .await,
            );
            match conn
                .send_request(RawLoadSessionRequest(request))
                .block_task()
                .await
                .and_then(deserialize_raw_session_response::<LoadSessionResponse>)
            {
                Ok((response, raw_models)) => return Ok((response, raw_models, current_dirs)),
                Err(error) if is_session_contention_error(&error.to_string()) => {
                    last_contention = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_contention.expect("load contention retry records an error"))
    }

    async fn resolve_session_working_dir(
        &self,
        default_working_dir: &Path,
        external_session_id: &str,
    ) -> PathBuf {
        let default_working_dir = default_working_dir.to_path_buf();
        let external_session_id = external_session_id.to_string();
        match self.snapshot.agent_id.as_str() {
            "grok" => {
                let grok_home = self
                    .snapshot
                    .env
                    .get("GROK_HOME")
                    .map(String::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
                    .or_else(crate::grok_usage::grok_home_dir);
                let fallback = default_working_dir.clone();
                tokio::task::spawn_blocking(move || {
                    resolve_grok_session_working_dir_in_home(
                        grok_home.as_deref(),
                        &default_working_dir,
                        &external_session_id,
                    )
                })
                .await
                .unwrap_or(fallback)
            }
            _ => default_working_dir,
        }
    }
}

pub(in crate::manager) fn resolve_grok_session_working_dir_in_home(
    grok_home: Option<&Path>,
    default_working_dir: &Path,
    external_session_id: &str,
) -> PathBuf {
    let trimmed = external_session_id.trim();
    if trimmed.is_empty() {
        return default_working_dir.to_path_buf();
    }
    let Some(sessions_dir) = grok_home.map(|home| home.join("sessions")) else {
        return default_working_dir.to_path_buf();
    };
    let Ok(entries) = std::fs::read_dir(sessions_dir) else {
        return default_working_dir.to_path_buf();
    };
    let mut existing_dir_fallback: Option<PathBuf> = None;
    let mut any_recorded_fallback: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let summary_path = entry.path().join(trimmed).join("summary.json");
        if !summary_path.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&summary_path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(cwd_str) = value
            .get("info")
            .and_then(|info| info.get("cwd"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty())
        else {
            continue;
        };
        let candidate = PathBuf::from(cwd_str);
        if candidate == default_working_dir {
            return default_working_dir.to_path_buf();
        }
        if existing_dir_fallback.is_none() && candidate.is_dir() {
            existing_dir_fallback = Some(candidate.clone());
        }
        if any_recorded_fallback.is_none() {
            any_recorded_fallback = Some(candidate);
        }
    }
    existing_dir_fallback
        .or(any_recorded_fallback)
        .unwrap_or_else(|| default_working_dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_grok_session_working_dir_uses_recorded_cwd_when_session_lives_elsewhere() {
        let tmp = tempfile::tempdir().unwrap();
        let grok_home = tmp.path().join(".grok");
        let worktree_cwd = tmp.path().join("worktree-repo");
        let parent_cwd = tmp.path().join("parent-repo");
        std::fs::create_dir_all(&worktree_cwd).unwrap();
        std::fs::create_dir_all(&parent_cwd).unwrap();

        let sid = "01a18b38-1111-2222-3333-444444444444";
        let encoded_dir = grok_home
            .join("sessions")
            .join("encoded-worktree")
            .join(sid);
        std::fs::create_dir_all(&encoded_dir).unwrap();
        std::fs::write(
            encoded_dir.join("summary.json"),
            serde_json::json!({
                "info": {
                    "id": sid,
                    "cwd": worktree_cwd.to_string_lossy(),
                }
            })
            .to_string(),
        )
        .unwrap();

        let resolved = resolve_grok_session_working_dir_in_home(Some(&grok_home), &parent_cwd, sid);
        assert_eq!(resolved, worktree_cwd);
    }

    #[test]
    fn read_chain_in_falls_back_across_agents_and_releases_empty_failed_replay_claim() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let s1 = "a1096fb6-7a70-4bb7-85c1-f7217f751b52";
        let s2 = "01a18b38-10cb-77b1-9951-3efe7341ae44";

        let h1 = crate::acp_transcript::TranscriptHeader::new("antigravity", s1, "/repo", 100);
        crate::acp_transcript::claim_replay_transcript_in(root, "antigravity", s1, &h1);
        crate::acp_transcript::append_line_in(
            root,
            "antigravity",
            s1,
            &serde_json::to_string(&crate::acp_transcript::TranscriptEntry {
                t: 101,
                k: crate::acp_transcript::EntryKind::Prompt,
                p: serde_json::json!([{"type": "text", "text": "turn 1"}]),
                steer: false,
            })
            .unwrap(),
        );

        // Simulate a failed session/load replay claim in `grok` for `s1`.
        let h1_grok = crate::acp_transcript::TranscriptHeader::new("grok", s1, "/repo", 200);
        assert!(crate::acp_transcript::claim_replay_transcript_in(
            root, "grok", s1, &h1_grok
        ));
        let h2 =
            crate::acp_transcript::TranscriptHeader::new("grok", s2, "/repo", 201).continuing(s1);
        crate::acp_transcript::claim_replay_transcript_in(root, "grok", s2, &h2);
        crate::acp_transcript::append_line_in(
            root,
            "grok",
            s2,
            &serde_json::to_string(&crate::acp_transcript::TranscriptEntry {
                t: 202,
                k: crate::acp_transcript::EntryKind::Prompt,
                p: serde_json::json!([{"type": "text", "text": "turn 2"}]),
                steer: false,
            })
            .unwrap(),
        );

        // Even while the 0-entry claim exists in `grok`, `read_chain_in` finds `antigravity/s1.jsonl`.
        let chain = crate::acp_transcript::read_chain_in(root, "grok", s2);
        assert_eq!(chain.entries.len(), 2);

        // Releasing the failed replay claim removes `grok/s1.jsonl` but preserves `antigravity/s1.jsonl`.
        crate::acp_transcript::release_unrecorded_replay_claim_in(root, "grok", s1);
        assert!(
            !crate::acp_transcript::transcript_path_in(root, "grok", s1)
                .unwrap()
                .exists()
        );
        assert!(
            crate::acp_transcript::transcript_path_in(root, "antigravity", s1)
                .unwrap()
                .exists()
        );
    }

    fn test_acp_runner(
        working_dir: PathBuf,
        initial_dirs: Vec<PathBuf>,
        event_tx: ManagerEventSender,
    ) -> AgentConnectionRunner {
        let agent_id = AgentId::parse("test.rebind").unwrap();
        AgentConnectionRunner::new(
            ManagedAgentConnectionSnapshot {
                connection_id: AgentConnectionId::new(),
                agent_id: agent_id.clone(),
                launch_lock: SessionLaunchLock {
                    agent_id,
                    absolute_acp_program: PathBuf::from("test-acp"),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    runtime_version: "1.0.0".to_string(),
                    acp_version: "1.0.0".to_string(),
                },
                workspace_id: uuid::Uuid::nil(),
                working_dir,
                additional_directories: initial_dirs,
                auto_approve_mode: AgentAutoApproveMode::Off,
                env: HashMap::new(),
            },
            event_tx,
            None,
        )
    }

    #[tokio::test]
    async fn rebind_reconciles_returned_session_controls_and_reapplies_asserted_selections() {
        use tokio::io::{AsyncBufReadExt, BufReader};

        for (use_load_fallback, legacy_modes_only) in [(false, false), (true, true)] {
            let tmp = tempfile::tempdir().unwrap();
            let (event_tx, mut event_rx) = manager_event_channel();
            let runner = test_acp_runner(
                tmp.path().to_path_buf(),
                vec![PathBuf::from("/linked/a")],
                event_tx,
            );
            runner.capabilities.write().await.additional_directories = true;
            runner.capabilities.write().await.resume_session = !use_load_fallback;
            let session_id = AgentSessionId::new();
            runner
                .session_map
                .write()
                .await
                .insert(session_id, "acp-rebind-1".to_string());
            runner
                .record_bound_additional_directories(session_id, vec![PathBuf::from("/linked/a")])
                .await;
            {
                let mut controls = runner.session_controls.write().await;
                let state = controls.entry(session_id).or_default();
                state
                    .asserted_config_values
                    .insert("mode".to_string(), "plan".to_string());
                if !legacy_modes_only {
                    state
                        .asserted_config_values
                        .insert("model".to_string(), "opus".to_string());
                }
            }
            *runner.additional_directories.write().await =
                vec![PathBuf::from("/linked/a"), PathBuf::from("/linked/b")];

            let (client_to_agent, agent_from_client) = tokio::io::duplex(64 * 1024);
            let (agent_to_client, client_from_agent) = tokio::io::duplex(64 * 1024);
            let recorded_rpcs = Arc::new(std::sync::Mutex::new(
                Vec::<(String, serde_json::Value)>::new(),
            ));
            let recorded_for_agent = Arc::clone(&recorded_rpcs);

            let agent_task = tokio::spawn(async move {
                let mut reader = BufReader::new(agent_from_client).lines();
                let mut writer = agent_to_client;
                let mut current_mode = "default".to_string();
                let mut current_model = "sonnet".to_string();
                let mut current_effort = "medium".to_string();
                while let Ok(Some(line)) = reader.next_line().await {
                    let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let id = req.get("id").cloned();
                    let method = req
                        .get("method")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    let params = req
                        .get("params")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    recorded_for_agent
                        .lock()
                        .unwrap()
                        .push((method.to_string(), params.clone()));

                    let make_config_options = |mode: &str, model: &str, effort: &str| {
                        serde_json::json!([
                            {
                                "id": "mode",
                                "name": "Mode",
                                "category": "mode",
                                "type": "select",
                                "currentValue": mode,
                                "options": [
                                    { "value": "default", "name": "Default" },
                                    { "value": "plan", "name": "Plan" }
                                ]
                            },
                            {
                                "id": "model",
                                "name": "Model",
                                "category": "model",
                                "type": "select",
                                "currentValue": model,
                                "options": [
                                    { "value": "sonnet", "name": "Sonnet" },
                                    { "value": "opus", "name": "Opus" }
                                ]
                            },
                            {
                                "id": "effort",
                                "name": "Effort",
                                "category": "thought_level",
                                "type": "select",
                                "currentValue": effort,
                                "options": [
                                    { "value": "low", "name": "Low" },
                                    { "value": "medium", "name": "Medium" },
                                    { "value": "high", "name": "High" }
                                ]
                            }
                        ])
                    };

                    let resp = match method {
                        "session/resume" if use_load_fallback => serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": { "code": -32601, "message": "Method not found" }
                        }),
                        "session/resume" | "session/load" if legacy_modes_only => {
                            serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "modes": {
                                        "currentModeId": current_mode,
                                        "availableModes": [
                                            { "id": "default", "name": "Default" },
                                            { "id": "plan", "name": "Plan" }
                                        ]
                                    }
                                }
                            })
                        }
                        "session/resume" | "session/load" => serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "configOptions": make_config_options(
                                    &current_mode,
                                    &current_model,
                                    &current_effort
                                )
                            }
                        }),
                        "session/set_mode" => {
                            if let Some(mode_id) =
                                params.get("modeId").and_then(serde_json::Value::as_str)
                            {
                                current_mode = mode_id.to_string();
                            }
                            serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {}
                            })
                        }
                        "session/set_config_option" => {
                            let config_id = params
                                .get("configId")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("");
                            let value = params
                                .get("value")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("");
                            match config_id {
                                "mode" => current_mode = value.to_string(),
                                "model" => current_model = value.to_string(),
                                "effort" => current_effort = value.to_string(),
                                _ => {}
                            }
                            serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "configOptions": make_config_options(
                                        &current_mode,
                                        &current_model,
                                        &current_effort
                                    )
                                }
                            })
                        }
                        _ => serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": { "code": -32601, "message": "Method not found" }
                        }),
                    };
                    writer
                        .write_all(format!("{resp}\n").as_bytes())
                        .await
                        .unwrap();
                    writer.flush().await.unwrap();
                }
            });

            let transport =
                acp::ByteStreams::new(client_to_agent.compat_write(), client_from_agent.compat());
            let runner_for_conn = runner.clone();
            let working_dir = tmp.path().to_path_buf();
            acp::Client
                .builder()
                .name("test-rebind")
                .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
                    runner_for_conn
                        .maybe_rebind_acp_session_for_additional_directories(
                            &conn,
                            &working_dir,
                            session_id,
                            "acp-rebind-1",
                            CompanionCapabilities::default(),
                        )
                        .await;
                    Ok(())
                })
                .await
                .expect("connect_with");
            agent_task.abort();

            let snapshot = runner.session_controls_snapshot(session_id).await;
            let rpcs = recorded_rpcs.lock().unwrap();
            assert_eq!(snapshot.current_mode.as_deref(), Some("plan"));

            if legacy_modes_only {
                assert!(
                    rpcs.iter()
                        .any(|(m, p)| m == "session/set_mode" && p["modeId"] == "plan"),
                    "legacy-modes rebind should re-apply retained mode=plan via session/set_mode, saw {rpcs:?}"
                );
            } else {
                assert!(
                    rpcs.iter().any(|(m, p)| m == "session/set_config_option"
                        && p["configId"] == "mode"
                        && p["value"] == "plan"),
                    "configOptions rebind should re-apply retained mode=plan, saw {rpcs:?}"
                );
                assert!(
                    rpcs.iter().any(|(m, p)| m == "session/set_config_option"
                        && p["configId"] == "model"
                        && p["value"] == "opus"),
                    "configOptions rebind should re-apply retained model=opus, saw {rpcs:?}"
                );
                assert!(
                    snapshot.config_options.iter().any(|opt| {
                        opt.key == "model"
                            && opt.value.as_ref().and_then(serde_json::Value::as_str)
                                == Some("opus")
                    }),
                    "rebound controls should settle model=opus, got {:?}",
                    snapshot.config_options
                );
                assert!(
                    snapshot
                        .config_options
                        .iter()
                        .any(|opt| opt.key == "effort"),
                    "rebound controls should include newly returned effort option, got {:?}",
                    snapshot.config_options
                );
            }

            let mut saw_modes = false;
            let mut saw_config = false;
            while let Ok(env) = event_rx.try_recv() {
                match env.event {
                    AgentEvent::SessionModes { current, .. }
                        if current.as_deref() == Some("plan") =>
                    {
                        saw_modes = true;
                    }
                    AgentEvent::SessionConfigOptions { options }
                        if legacy_modes_only || options.iter().any(|opt| opt.key == "effort") =>
                    {
                        saw_config = true;
                    }
                    _ => {}
                }
            }
            assert!(saw_modes, "expected SessionModes event with current=plan");
            assert!(saw_config, "expected SessionConfigOptions event");
        }
    }

    #[tokio::test]
    async fn load_or_new_skips_session_resume_when_capability_not_advertised() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let tmp = tempfile::tempdir().unwrap();
        let (event_tx, _event_rx) = manager_event_channel();
        let runner = test_acp_runner(tmp.path().to_path_buf(), Vec::new(), event_tx);
        let session_id = AgentSessionId::new();

        let (client_to_agent, agent_from_client) = tokio::io::duplex(64 * 1024);
        let (mut agent_to_client, client_from_agent) = tokio::io::duplex(64 * 1024);
        let recorded_methods = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let recorded_for_agent = Arc::clone(&recorded_methods);

        let agent_task = tokio::spawn(async move {
            let mut reader = BufReader::new(agent_from_client).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                let id = req.get("id").cloned();
                let method = req
                    .get("method")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string();
                recorded_for_agent
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(method.clone());
                let resp = match method.as_str() {
                    "session/load" => serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {}
                    }),
                    _ => serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": "Method not found" }
                    }),
                };
                let _ = agent_to_client
                    .write_all(format!("{resp}\n").as_bytes())
                    .await;
                let _ = agent_to_client.flush().await;
            }
        });

        let transport =
            acp::ByteStreams::new(client_to_agent.compat_write(), client_from_agent.compat());
        let runner_for_conn = runner.clone();
        let working_dir = tmp.path().to_path_buf();
        let result = acp::Client
            .builder()
            .name("test-skip-resume")
            .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
                let outcome = runner_for_conn
                    .load_or_new_acp_session(
                        &conn,
                        &working_dir,
                        session_id,
                        "ext-session-123".to_string(),
                        SessionRestoreSupport {
                            load: true,
                            resume: false,
                        },
                        CompanionCapabilities::default(),
                    )
                    .await;
                Ok::<_, acp::Error>(outcome)
            })
            .await
            .expect("connect_with")
            .expect("load_or_new_acp_session succeeds via session/load");
        agent_task.abort();

        assert_eq!(result.0, "ext-session-123");
        assert_eq!(
            result.1,
            Some(crate::conversation::SessionRecoveryStrategy::Loaded)
        );
        let methods = recorded_methods.lock().unwrap_or_else(|e| e.into_inner());
        assert!(
            !methods.iter().any(|m| m == "session/resume"),
            "session/resume must be skipped when unadvertised; saw {methods:?}"
        );
        assert_eq!(methods.as_slice(), &["session/load".to_string()]);
    }
}
