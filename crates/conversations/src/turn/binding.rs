use std::path::PathBuf;

use agents::{
    AgentId, AgentSessionConfigOverride, AgentSessionControlsSnapshot, AgentSessionId,
    EnsureAgentSessionInput, ResumeAgentSessionInput, SessionControlPreferences,
};
use db::models::{
    agent_management::SessionDefaultRepository,
    conversation::{
        BindingStatus, ConversationAgentBindingRecord, ConversationRecord,
        CreateConversationAgentBinding,
    },
    conversation_turn::ConversationTurnRecord,
    session::Session,
    workspace::Workspace,
    workspace_repo::WorkspaceRepo,
};
use sqlx::SqlitePool;
use uuid::Uuid;

pub(super) use super::binding_controls::*;
use super::{
    ConversationSessionService, is_in_flight_turn_status,
    recover::{known_acp_session_id, restorable_agent_binding, resume_external_session_id},
};
use crate::ConversationServiceError;

impl ConversationSessionService {
    pub(super) async fn commit_native_binding(
        &self,
        conversation_id: Uuid,
        agent_id: &AgentId,
        working_dir: &str,
        native_id: &str,
        connection_id: agents::AgentConnectionId,
        provider_instance_id: Option<&str>,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let effective_working_dir = if !working_dir.trim().is_empty() {
            working_dir.to_string()
        } else {
            ConversationAgentBindingRecord::active_for_conversation(pool, conversation_id)
                .await?
                .filter(|b| !b.working_dir.trim().is_empty())
                .map(|b| b.working_dir)
                .or(
                    ConversationAgentBindingRecord::latest_for_conversation(pool, conversation_id)
                        .await?
                        .filter(|b| b.agent_id == *agent_id && !b.working_dir.trim().is_empty())
                        .map(|b| b.working_dir),
                )
                .unwrap_or_default()
        };
        let key = super::continuation::continuation_key(
            agent_id.as_str(),
            &effective_working_dir,
            provider_instance_id,
        );
        let result: Result<(), sqlx::Error> = async {
            let binding =
                ConversationAgentBindingRecord::prepare_native_session_with_continuation_key(
                    pool,
                    conversation_id,
                    agent_id,
                    &effective_working_dir,
                    native_id,
                    &connection_id.to_string(),
                    Some(&key),
                )
                .await?;
            ConversationAgentBindingRecord::activate(pool, conversation_id, binding.id).await
        }
        .await;
        if let Err(error) = result {
            self.drop_live_agent_connection(conversation_id).await;
            return Err(error.into());
        }
        // Always set continuation key and resume head for the active binding.
        sqlx::query("UPDATE conversation_agent_bindings SET is_resume_head = 0 WHERE conversation_id = ? AND continuation_key = ?")
            .bind(conversation_id).bind(&key).execute(pool).await?;
        let _ = sqlx::query("UPDATE conversation_agent_bindings SET continuation_key = ?, is_resume_head = 1 WHERE id = (SELECT active_agent_binding_id FROM sessions WHERE id = ?)")
            .bind(&key).bind(conversation_id).execute(pool).await?;
        crate::linked_directories::clear_linked_projects_fingerprint(conversation_id);
        let controls = self
            .ctx
            .agent_runtime
            .session_controls_snapshot(AgentSessionId(conversation_id))
            .await?;
        if let Some(capabilities) = controls.capabilities {
            self.append_event(
                conversation_id,
                None,
                "runtime",
                agents::conversation::ConversationEvent::AgentBindingReady {
                    acp_session_id: native_id.to_string(),
                    capabilities,
                },
                None,
            )
            .await?;
        }
        Ok(())
    }

    /// Immediately switch the conversation's live session mode, or durably
    /// persist and project the selection when the runtime connection is not yet
    /// bound or was swept idle.
    pub async fn set_session_mode(
        &self,
        conversation_id: Uuid,
        mode_id: String,
    ) -> Result<(), ConversationServiceError> {
        let preparation = crate::continuation::preparation_lock(conversation_id);
        let _preparation_guard = preparation.lock().await;
        match self
            .ctx
            .agent_runtime
            .set_session_mode(AgentSessionId(conversation_id), mode_id.clone())
            .await
        {
            Ok(snapshot) => {
                let effective_mode = snapshot
                    .current_mode
                    .as_deref()
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .unwrap_or(mode_id.as_str());
                self.persist_session_controls_selection_strict(
                    conversation_id,
                    Some(effective_mode),
                    &[],
                )
                .await?;
                Ok(())
            }
            Err(error) if is_offline_controls_fallback_error(&error) => {
                let controls = self
                    .persist_offline_session_controls_selection(
                        conversation_id,
                        Some(&mode_id),
                        &[],
                    )
                    .await?;
                self.append_event(
                    conversation_id,
                    None,
                    "runtime",
                    agents::conversation::ConversationEvent::SessionModeUpdated {
                        current: controls.current_mode.or(Some(mode_id)),
                        modes: controls.modes,
                    },
                    None,
                )
                .await?;
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Immediately change one agent-advertised session config option, or
    /// durably persist and project the selection when the runtime connection is
    /// not yet bound or was swept idle.
    pub async fn set_session_config_option(
        &self,
        conversation_id: Uuid,
        key: String,
        value: serde_json::Value,
    ) -> Result<(), ConversationServiceError> {
        let preparation = crate::continuation::preparation_lock(conversation_id);
        let _preparation_guard = preparation.lock().await;
        let string_value = value
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string());
        let overrides = [AgentSessionConfigOverride {
            key,
            value: string_value,
        }];
        match self
            .ctx
            .agent_runtime
            .set_session_config_option(
                AgentSessionId(conversation_id),
                overrides[0].key.clone(),
                value,
            )
            .await
        {
            Ok(snapshot) => {
                if overrides[0].key == "mode" {
                    let effective_mode = snapshot
                        .current_mode
                        .as_deref()
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .unwrap_or(overrides[0].value.as_str());
                    self.persist_session_controls_selection_strict(
                        conversation_id,
                        Some(effective_mode),
                        &[],
                    )
                    .await?;
                } else {
                    let effective_value = snapshot
                        .config_options
                        .iter()
                        .find(|opt| opt.key == overrides[0].key)
                        .and_then(|opt| opt.value.as_ref())
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .unwrap_or(overrides[0].value.as_str());
                    let settled = [AgentSessionConfigOverride {
                        key: overrides[0].key.clone(),
                        value: effective_value.to_string(),
                    }];
                    self.persist_session_controls_selection_strict(conversation_id, None, &settled)
                        .await?;
                }
                Ok(())
            }
            Err(error) if is_offline_controls_fallback_error(&error) => {
                if overrides[0].key == "mode" {
                    let mode_value = overrides[0].value.clone();
                    let controls = self
                        .persist_offline_session_controls_selection(
                            conversation_id,
                            Some(mode_value.as_str()),
                            &[],
                        )
                        .await?;
                    self.append_event(
                        conversation_id,
                        None,
                        "runtime",
                        agents::conversation::ConversationEvent::SessionModeUpdated {
                            current: controls.current_mode.or(Some(mode_value)),
                            modes: controls.modes,
                        },
                        None,
                    )
                    .await?;
                    if !controls.config_options.is_empty() {
                        self.append_event(
                            conversation_id,
                            None,
                            "runtime",
                            agents::conversation::ConversationEvent::SessionConfigOptionsUpdated {
                                options: controls.config_options,
                            },
                            None,
                        )
                        .await?;
                    }
                    return Ok(());
                }
                let controls = self
                    .persist_offline_session_controls_selection(conversation_id, None, &overrides)
                    .await?;
                self.append_event(
                    conversation_id,
                    None,
                    "runtime",
                    agents::conversation::ConversationEvent::SessionConfigOptionsUpdated {
                        options: controls.config_options,
                    },
                    None,
                )
                .await?;
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn persist_offline_session_controls_selection(
        &self,
        conversation_id: Uuid,
        mode: Option<&str>,
        config_overrides: &[AgentSessionConfigOverride],
    ) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let persisted_session = Session::find_by_id(pool, conversation_id)
            .await?
            .ok_or_else(|| {
                ConversationServiceError::NotFound(format!(
                    "Conversation session {conversation_id} was not found"
                ))
            })?;
        let agent_id = match persisted_session.agent_id.clone() {
            Some(agent_id) => agent_id,
            None => {
                let resolved =
                    resolve_agent_id_from_executor(persisted_session.executor.as_deref())
                        .ok_or_else(|| {
                            ConversationServiceError::BadRequest(format!(
                                "Conversation {conversation_id} has no supported coding agent"
                            ))
                        })?;
                let _ = Session::update_agent_metadata(
                    pool,
                    conversation_id,
                    persisted_session.external_session_id.as_deref(),
                    Some(&resolved),
                )
                .await;
                resolved
            }
        };
        self.persist_session_controls_selection_strict(conversation_id, mode, config_overrides)
            .await?;
        let bindings =
            ConversationAgentBindingRecord::list_for_conversation(pool, conversation_id).await?;
        let mut controls = self
            .synthesized_offline_controls_snapshot(
                pool,
                &bindings,
                &agent_id,
                persisted_session.provider_instance_id.as_deref(),
            )
            .await;
        if let Some(mode) = mode.map(str::trim).filter(|m| !m.is_empty()) {
            controls.current_mode = Some(mode.to_string());
            if let Some(mode_option) = controls
                .config_options
                .iter_mut()
                .find(|opt| opt.key == "mode")
            {
                mode_option.value = Some(serde_json::Value::String(mode.to_string()));
            }
        }
        for ovr in config_overrides {
            let value = serde_json::Value::String(ovr.value.clone());
            if let Some(existing) = controls
                .config_options
                .iter_mut()
                .find(|opt| opt.key == ovr.key)
            {
                existing.value = Some(value);
            } else {
                controls
                    .config_options
                    .push(agents::AgentSessionConfigOption {
                        key: ovr.key.clone(),
                        label: ovr.key.clone(),
                        description: None,
                        category: None,
                        value: Some(value),
                        choices: Vec::new(),
                        dependency: None,
                    });
            }
        }
        Ok(controls)
    }

    pub(super) async fn synthesized_offline_controls_snapshot(
        &self,
        pool: &SqlitePool,
        bindings: &[ConversationAgentBindingRecord],
        agent_id: &AgentId,
        provider_instance_id: Option<&str>,
    ) -> AgentSessionControlsSnapshot {
        let requested_instance =
            db::models::session::normalize_provider_instance_id(provider_instance_id);
        let effective_instance = crate::resolve_effective_provider_instance_id(
            pool,
            agent_id,
            requested_instance.as_deref(),
        )
        .await
        .ok()
        .flatten()
        .or(requested_instance);
        let remembered = bindings.iter().rev().find(|binding| {
            super::continuation::binding_matches_target_instance(
                binding,
                agent_id,
                effective_instance.as_deref(),
            )
        });
        let preferences = self
            .resolved_session_control_preferences(pool, agent_id, remembered)
            .await;
        let launch_instance_id = effective_instance
            .as_deref()
            .unwrap_or(db::models::provider_instance::LOCAL_PROVIDER_INSTANCE_ID);
        let mut controls = crate::resolve_instant_capability_catalog_for_provider_instance(
            pool,
            agent_id,
            Some(launch_instance_id),
        )
        .await
        .ok()
        .and_then(|resolved| resolved.snapshot)
        .unwrap_or_default();
        if controls.modes.is_empty()
            && let Some(binding) = remembered
            && let Ok(modes) = serde_json::from_str(&binding.modes_json)
        {
            controls.modes = modes;
        }
        if controls.config_options.is_empty()
            && let Some(binding) = remembered
            && let Ok(options) = serde_json::from_str(&binding.config_options_json)
        {
            controls.config_options = options;
        }
        apply_preferences_to_controls_snapshot(&mut controls, &preferences);
        controls
    }

    /// Durably persist an explicit user mode/config selection onto the
    /// conversation's active binding, failing loudly if the binding write fails.
    pub(super) async fn persist_session_controls_selection_strict(
        &self,
        conversation_id: Uuid,
        mode: Option<&str>,
        config_overrides: &[AgentSessionConfigOverride],
    ) -> Result<(), ConversationServiceError> {
        persist_confirmed_session_controls_strict(
            &self.ctx.deployment.db().pool,
            conversation_id,
            mode,
            config_overrides,
        )
        .await
        .map_err(ConversationServiceError::from)
    }

    /// Record the conversation's effective session-control selection on its binding so
    /// a later `session/resume` (or the first `session/new` of a new conversation)
    /// can replay it. Best-effort for background callers where the turn already succeeded.
    pub(super) async fn remember_session_controls_selection(
        &self,
        conversation_id: Uuid,
        mode: Option<&str>,
        config_overrides: &[AgentSessionConfigOverride],
    ) {
        persist_confirmed_session_controls(
            &self.ctx.deployment.db().pool,
            conversation_id,
            mode,
            config_overrides,
        )
        .await;
    }

    pub(super) async fn resolved_session_control_preferences(
        &self,
        pool: &SqlitePool,
        agent_id: &AgentId,
        binding: Option<&ConversationAgentBindingRecord>,
    ) -> SessionControlPreferences {
        let agent_defaults = SessionDefaultRepository::new(pool.clone())
            .list_for_agent(agent_id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter_map(|record| match serde_json::from_str(&record.value_json) {
                Ok(value) => Some((record.option_id, value)),
                Err(error) => {
                    tracing::warn!(
                        agent_id = %agent_id,
                        option_id = %record.option_id,
                        %error,
                        "invalid session default value_json; ignoring"
                    );
                    None
                }
            })
            .collect::<Vec<_>>();
        let member_config = match binding {
            Some(binding) => crate::collaboration::load_conversation_member_session_config(
                pool,
                binding.conversation_id,
            )
            .await
            .ok()
            .flatten(),
            None => None,
        };
        if let (Some(binding), Some(cfg)) = (binding, member_config.as_ref()) {
            prune_stale_seat_inherited_model(pool, binding, cfg).await;
        }
        session_control_preferences_for_member(binding, &agent_defaults, member_config.as_ref())
    }

    /// Belt-and-suspenders after establish: preferred controls are already applied
    /// before the first broadcast (ADR-0071 §4). This only sends genuine diffs
    /// (in-memory driver, rejected remembered values).
    ///
    /// Best-effort and skip-if-current. A remembered value the agent no longer
    /// advertises is logged and dropped rather than failing session setup. This
    /// is not a new user choice, so it must not rewrite the binding.
    pub(super) async fn replay_remembered_session_controls(
        &self,
        conversation_id: Uuid,
        runtime_session_id: AgentSessionId,
        binding: Option<&ConversationAgentBindingRecord>,
    ) {
        let remembered_mode = binding_mode_selection(binding);
        let mut remembered_config = binding_config_selection(binding);
        if remembered_config.iter().any(|item| item.key == "model") {
            let pool = &self.ctx.deployment.db().pool;
            if let Ok(Some(member_cfg)) =
                crate::collaboration::load_conversation_member_session_config(pool, conversation_id)
                    .await
                && !seat_has_explicit_config_key(&member_cfg, "model")
            {
                remembered_config.retain(|item| item.key != "model");
            }
        }
        if remembered_mode.is_none() && remembered_config.is_empty() {
            return;
        }
        let Ok(current) = self
            .ctx
            .agent_runtime
            .session_controls_snapshot(runtime_session_id)
            .await
        else {
            return;
        };
        let plan = session_control_replay_plan(remembered_mode, remembered_config, &current);

        if let Some(mode) = plan.mode
            && let Err(error) = self
                .ctx
                .agent_runtime
                .set_session_mode(runtime_session_id, mode.clone())
                .await
        {
            tracing::warn!(
                %conversation_id,
                %mode,
                %error,
                "remembered session mode was rejected by the re-established session"
            );
        }

        for selection in plan.config_overrides {
            if let Err(error) = self
                .ctx
                .agent_runtime
                .set_session_config_option(
                    runtime_session_id,
                    selection.key.clone(),
                    serde_json::Value::String(selection.value.clone()),
                )
                .await
            {
                tracing::warn!(
                    %conversation_id,
                    option_id = %selection.key,
                    %error,
                    "remembered session config option was rejected by the re-established session"
                );
            }
        }
    }

    /// Ensure an existing conversation has a concrete ACP session and return
    /// its authoritative controls without sending a prompt. Default is
    /// reuse-first; `reload=true` drops the live connection first.
    pub async fn ensure_session_controls(
        &self,
        conversation_id: Uuid,
    ) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
        self.ensure_session_controls_with_reload(conversation_id, false)
            .await
    }

    pub async fn ensure_session_controls_with_reload(
        &self,
        conversation_id: Uuid,
        reload: bool,
    ) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
        let controls = {
            let preparation = crate::continuation::preparation_lock(conversation_id);
            let _preparation_guard = preparation.lock().await;
            self.interrupt_orphaned_turn(conversation_id).await?;
            let live_turn_active = self
                .has_live_in_flight_turn_on_ready_connection(conversation_id)
                .await?;
            if live_turn_active
                && let Ok(controls) = self
                    .ctx
                    .agent_runtime
                    .session_controls_snapshot(AgentSessionId(conversation_id))
                    .await
            {
                if reload {
                    tracing::info!(
                        %conversation_id,
                        "skipping session reload drop while a turn is actively running on a live connection"
                    );
                }
                controls
            } else {
                if reload && !live_turn_active {
                    self.drop_live_agent_connection(conversation_id).await;
                }
                self.ensure_session_controls_locked(conversation_id, None)
                    .await?
            }
        };
        self.spawn_dispatch_queued_after_bind(conversation_id);
        Ok(controls)
    }

    async fn has_live_in_flight_turn_on_ready_connection(
        &self,
        conversation_id: Uuid,
    ) -> Result<bool, ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let has_in_flight_turn = if let Some(conversation) =
            ConversationRecord::find_by_id(pool, conversation_id).await?
            && let Some(turn_id) = conversation.active_turn_id
            && let Some(turn) = ConversationTurnRecord::find_by_id(pool, turn_id).await?
        {
            is_in_flight_turn_status(&turn.status)
        } else {
            false
        };
        let session_id = AgentSessionId(conversation_id);
        let has_active_prompt = self
            .ctx
            .agent_runtime
            .live_cancel_target(session_id)
            .await
            .is_some();
        if !has_in_flight_turn && !has_active_prompt {
            return Ok(false);
        }
        Ok(self
            .ctx
            .agent_runtime
            .session_has_ready_connection(session_id)
            .await
            && self
                .ctx
                .agent_runtime
                .has_bound_acp_session(session_id)
                .await)
    }

    /// Bind ACP for an existing conversation, optionally using a subdirectory
    /// already validated against the parent working root.
    pub async fn ensure_session_controls_with_working_dir(
        &self,
        conversation_id: Uuid,
        working_dir: Option<PathBuf>,
    ) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
        let controls = {
            let preparation = crate::continuation::preparation_lock(conversation_id);
            let _preparation_guard = preparation.lock().await;
            self.ensure_session_controls_locked(conversation_id, working_dir)
                .await?
        };
        self.spawn_dispatch_queued_after_bind(conversation_id);
        Ok(controls)
    }

    /// Start or resume the ACP process without sending a prompt or opening a
    /// turn. Returns `true` when the process was already running.
    pub async fn warmup_session_process(
        &self,
        conversation_id: Uuid,
    ) -> Result<bool, ConversationServiceError> {
        let session_id = AgentSessionId(conversation_id);
        if self
            .ctx
            .agent_runtime
            .session_has_ready_connection(session_id)
            .await
        {
            let _ = self.touch_session(conversation_id).await;
            return Ok(true);
        }
        self.ensure_session_controls(conversation_id).await?;
        let _ = self.touch_session(conversation_id).await;
        Ok(false)
    }

    pub async fn touch_session(
        &self,
        conversation_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        self.ctx
            .agent_runtime
            .touch_session(AgentSessionId(conversation_id))
            .await
            .map_err(Into::into)
    }

    /// `watch` registers the on-screen surface. The runtime repeats the bump.
    /// Forgetting the id does not disconnect the agent.
    pub async fn set_session_keepalive(
        &self,
        conversation_id: Uuid,
        watch: bool,
    ) -> Result<(), ConversationServiceError> {
        self.ctx
            .agent_runtime
            .set_session_keepalive(AgentSessionId(conversation_id), watch)
            .await
            .map_err(Into::into)
    }

    pub(super) async fn ensure_session_controls_locked(
        &self,
        conversation_id: Uuid,
        working_dir_override: Option<PathBuf>,
    ) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
        self.ensure_session_controls_locked_with_provider_instance(
            conversation_id,
            working_dir_override,
            None,
        )
        .await
    }

    pub(super) async fn ensure_session_controls_locked_with_provider_instance(
        &self,
        conversation_id: Uuid,
        working_dir_override: Option<PathBuf>,
        provider_instance_id: Option<&str>,
    ) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
        self.interrupt_orphaned_turn(conversation_id).await?;
        let runtime_session_id = AgentSessionId(conversation_id);

        let pool = &self.ctx.deployment.db().pool;
        let mut persisted_session = Session::find_by_id(pool, conversation_id)
            .await?
            .ok_or_else(|| {
                ConversationServiceError::NotFound(format!(
                    "Conversation session {conversation_id} was not found"
                ))
            })?;
        let mut agent_id = persisted_session
            .agent_id
            .clone()
            .or_else(|| resolve_agent_id_from_executor(persisted_session.executor.as_deref()))
            .ok_or_else(|| {
                ConversationServiceError::BadRequest(format!(
                    "Conversation {conversation_id} has no supported coding agent"
                ))
            })?;
        let requested_or_session = provider_instance_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                persisted_session
                    .provider_instance_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
            });
        let effective_instance =
            crate::resolve_effective_provider_instance_id(pool, &agent_id, requested_or_session)
                .await?;
        let launch_instance_id = effective_instance
            .as_deref()
            .unwrap_or(db::models::provider_instance::LOCAL_PROVIDER_INSTANCE_ID);

        let bound_acp_session_id = self
            .ctx
            .agent_runtime
            .bound_acp_session_id(runtime_session_id)
            .await;
        let has_live_bound_session = bound_acp_session_id.is_some()
            || self
                .ctx
                .agent_runtime
                .has_bound_acp_session(runtime_session_id)
                .await;
        if has_live_bound_session {
            let live_agent_id = self
                .ctx
                .agent_runtime
                .session_agent_id(runtime_session_id)
                .await;
            let active_for_live =
                ConversationAgentBindingRecord::active_for_conversation(pool, conversation_id)
                    .await?;
            let live_matches_instance = active_for_live.as_ref().is_none_or(|binding| {
                super::continuation::binding_matches_target_instance(
                    binding,
                    &agent_id,
                    effective_instance.as_deref(),
                )
            });
            let config_stale = self
                .ctx
                .agent_runtime
                .session_connection_config_stale(runtime_session_id)
                .await;
            let live_turn_active = if config_stale
                || live_agent_id.as_ref() != Some(&agent_id)
                || !live_matches_instance
            {
                self.has_live_in_flight_turn_on_ready_connection(conversation_id)
                    .await?
            } else {
                false
            };
            if config_stale && !live_turn_active {
                self.drop_live_agent_connection(conversation_id).await;
            } else if live_agent_id.as_ref() == Some(&agent_id)
                && live_matches_instance
                && let Ok(controls) = self
                    .ctx
                    .agent_runtime
                    .session_controls_snapshot(runtime_session_id)
                    .await
            {
                let connection_id = self
                    .ctx
                    .agent_runtime
                    .live_connection_id(runtime_session_id)
                    .await
                    .ok_or(agents::AgentError::AcpSessionNotBound)?;
                if active_for_live.as_ref().is_some_and(|binding| {
                    super::continuation::binding_matches_target_instance(
                        binding,
                        &agent_id,
                        effective_instance.as_deref(),
                    ) && binding.resume_allowed
                        && !binding.working_dir.is_empty()
                        && binding.connection_id.as_deref()
                            == Some(connection_id.to_string().as_str())
                }) {
                    return Ok(controls);
                }
                if let Some(bound_acp_session_id) = bound_acp_session_id {
                    let fast_working_dir = if let Some(ref override_path) = working_dir_override {
                        utils::path::normalize_windows_extended_path_prefix(override_path.clone())
                            .to_string_lossy()
                            .into_owned()
                    } else if let Some(existing) = active_for_live
                        .as_ref()
                        .map(|binding| binding.working_dir.as_str())
                        .filter(|dir| !dir.is_empty())
                    {
                        existing.to_string()
                    } else {
                        self.resolve_session_working_dir_fallback(
                            pool,
                            conversation_id,
                            persisted_session.workspace_id,
                        )
                        .await
                        .unwrap_or_default()
                    };
                    self.commit_native_binding(
                        conversation_id,
                        &agent_id,
                        &fast_working_dir,
                        &bound_acp_session_id,
                        connection_id,
                        effective_instance.as_deref(),
                    )
                    .await?;
                    self.ctx
                        .agent_runtime
                        .commit_prepared_session(runtime_session_id)
                        .await;
                    return Ok(controls);
                }
            } else if live_agent_id.is_some() && !live_turn_active {
                // Live connection belongs to a previous Agent or provider instance before a switch;
                // release it so we never return stale controls or overwrite the target binding.
                self.drop_live_agent_connection(conversation_id).await;
            }
        }

        let bindings =
            ConversationAgentBindingRecord::list_for_conversation(pool, conversation_id).await?;
        let active_binding_any_agent =
            ConversationAgentBindingRecord::active_for_conversation(pool, conversation_id).await?;
        if active_binding_any_agent.as_ref().is_some_and(|binding| {
            !super::continuation::binding_matches_target_instance(
                binding,
                &agent_id,
                effective_instance.as_deref(),
            ) && binding.resume_allowed
        }) && conversation_has_recorded_turns(pool, conversation_id).await?
        {
            // Pending cross-Agent or cross-instance handoff boundary: keep `sessions.active_agent_binding_id`
            // pointing at the previous turn's Agent until `prepare_turn_continuation` runs on
            // the next prompt (so Stage B/C portable history & delta calculation remain intact),
            // while returning the target Agent/instance controls + saved defaults for the composer UI.
            return Ok(self
                .synthesized_offline_controls_snapshot(
                    pool,
                    &bindings,
                    &agent_id,
                    Some(launch_instance_id),
                )
                .await);
        }
        if restorable_agent_binding(&bindings, &agent_id).is_none()
            && let Some(ext) = persisted_session
                .external_session_id
                .clone()
                .filter(|id| !is_placeholder_acp_session_id(id))
            && let Some(linked_agent) =
                linked_agent_for_external_session(pool, conversation_id, &ext, &bindings).await
            && linked_agent != agent_id
        {
            let member_prefers_linked_agent =
                crate::collaboration::load_conversation_member_session_config(
                    pool,
                    conversation_id,
                )
                .await
                .ok()
                .flatten()
                .and_then(|cfg| cfg.agent_id)
                .and_then(|raw| AgentId::parse(&raw).ok())
                .is_some_and(|member_agent| member_agent == linked_agent);
            if member_prefers_linked_agent {
                agent_id = linked_agent;
                persisted_session.agent_id = Some(agent_id.clone());
                if let Err(error) = Session::update_agent_metadata(
                    pool,
                    conversation_id,
                    Some(&ext),
                    Some(&agent_id),
                )
                .await
                {
                    tracing::warn!(
                        %conversation_id,
                        agent_id = %agent_id,
                        %error,
                        "failed to update session agent metadata for linked agent"
                    );
                }
            } else {
                crate::flush_conversation_persistence(conversation_id).await;
                self.ctx
                    .event_publisher
                    .flush_conversation(conversation_id)
                    .await;
                persisted_session.external_session_id = None;
                if let Err(error) = sqlx::query(
                    r#"UPDATE sessions
                       SET external_session_id = NULL,
                           updated_at = datetime('now', 'subsec')
                       WHERE id = ?"#,
                )
                .bind(conversation_id)
                .execute(pool)
                .await
                {
                    tracing::warn!(
                        %conversation_id,
                        %error,
                        "failed to clear stale external_session_id during agent switch"
                    );
                }
            }
        }
        let execution_workspace_id = crate::isolated_workspace::execution_workspace_id(
            &self.ctx,
            conversation_id,
            persisted_session.workspace_id,
        )
        .await
        .map_err(|error| ConversationServiceError::Internal(error.message))?;
        let workspace = match Workspace::find_by_id(pool, execution_workspace_id).await? {
            Some(workspace) => workspace,
            None if execution_workspace_id != persisted_session.workspace_id => {
                Workspace::find_by_id(pool, persisted_session.workspace_id)
                    .await?
                    .ok_or_else(|| {
                        ConversationServiceError::NotFound(format!(
                            "Workspace {} for conversation {conversation_id} was not found",
                            persisted_session.workspace_id
                        ))
                    })?
            }
            None => {
                return Err(ConversationServiceError::NotFound(format!(
                    "Workspace {} for conversation {conversation_id} was not found",
                    persisted_session.workspace_id
                )));
            }
        };
        let container_ref = self
            .ctx
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await?;
        let members =
            WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id).await?;
        let working_dir = working_dir_override
            .map(|path| {
                utils::path::normalize_windows_extended_path_prefix(path)
                    .to_string_lossy()
                    .into_owned()
            })
            .or_else(|| {
                self.ctx
                    .host
                    .resolve_working_dir_for_members(&workspace, &container_ref, &members)
            })
            .unwrap_or_else(|| container_ref.clone());
        let (additional_directories, _) = self
            .resolve_session_linked_directories_for_members(
                Some(&workspace),
                Some(&container_ref),
                &members,
                &working_dir,
                conversation_id,
            )
            .await;
        if active_binding_any_agent.as_ref().is_some_and(|binding| {
            binding.resume_allowed
                && !binding.working_dir.trim().is_empty()
                && !super::continuation::working_dirs_equal(&binding.working_dir, &working_dir)
        }) && conversation_has_recorded_turns(pool, conversation_id).await?
        {
            // Pending cross-workspace handoff boundary: keep `sessions.active_agent_binding_id`
            // pointing at the previous workspace's native generation until `prepare_turn_continuation`
            // runs on the next prompt (enabling Stage C resume or portable handoff).
            return Ok(self
                .synthesized_offline_controls_snapshot(
                    pool,
                    &bindings,
                    &agent_id,
                    Some(launch_instance_id),
                )
                .await);
        }
        let launch_settings = self
            .ctx
            .host
            .launch_settings_with_provider_instance(pool, &agent_id, Some(launch_instance_id))
            .await?;
        let latest_binding =
            ConversationAgentBindingRecord::active_for_conversation(pool, conversation_id)
                .await?
                .filter(|binding| {
                    super::continuation::binding_matches_target_instance(
                        binding,
                        &agent_id,
                        effective_instance.as_deref(),
                    )
                });
        let restorable_binding = latest_binding.as_ref().filter(|binding| {
            binding.resume_allowed
                && binding
                    .acp_session_id
                    .as_deref()
                    .is_some_and(|id| !is_placeholder_acp_session_id(id))
        });
        let mut preferences = self
            .resolved_session_control_preferences(
                pool,
                &agent_id,
                restorable_binding.or(latest_binding.as_ref()),
            )
            .await;
        preferences.wants_prompt_suggestions =
            session_wants_prompt_suggestions(pool, &persisted_session).await;
        let external_session_id = resume_external_session_id(
            restorable_binding
                .and_then(|binding| binding.acp_session_id.clone())
                .or_else(|| {
                    if active_binding_any_agent.as_ref().is_some_and(|binding| {
                        !super::continuation::binding_matches_target_instance(
                            binding,
                            &agent_id,
                            effective_instance.as_deref(),
                        )
                    }) {
                        None
                    } else {
                        known_acp_session_id(
                            latest_binding.as_ref(),
                            Some(&persisted_session),
                            &agent_id,
                        )
                    }
                }),
            false,
        );

        let previous_acp_session_id = external_session_id.clone();
        let restored_existing_session = external_session_id.is_some();
        let mut restore_strategy = None;
        let runtime_snapshot = if let Some(external_session_id) = external_session_id {
            let resume_outcome = self
                .ctx
                .agent_runtime
                .resume_session(ResumeAgentSessionInput {
                    agent_id: agent_id.clone(),
                    launch_lock: launch_settings.launch_lock.clone(),
                    workspace_id: workspace.id,
                    working_dir: PathBuf::from(&working_dir),
                    additional_directories: additional_directories.clone(),
                    session_id: runtime_session_id,
                    external_session_id: external_session_id.clone(),
                    auto_approve_mode: launch_settings.auto_approve_mode,
                    env: launch_settings.env.clone(),
                    preferences: preferences.clone(),
                })
                .await;
            let (snapshot, strategy) = match resume_outcome {
                Ok(pair) => pair,
                Err(agents::AgentError::SessionLoadFailed(reason))
                    if matches!(
                        reason,
                        agents::SessionLoadFailureReason::ResourceNotFound
                            | agents::SessionLoadFailureReason::SessionUnavailable
                    ) && !conversation_has_recorded_turns(pool, conversation_id).await? =>
                {
                    tracing::info!(
                        %conversation_id,
                        %agent_id,
                        %external_session_id,
                        "unprompted pre-bound ACP session was not persisted by agent; opening a fresh session"
                    );
                    let prepared = self
                        .ctx
                        .agent_runtime
                        .prepare_session(EnsureAgentSessionInput {
                            agent_id: agent_id.clone(),
                            launch_lock: launch_settings.launch_lock.clone(),
                            workspace_id: workspace.id,
                            working_dir: PathBuf::from(&working_dir),
                            additional_directories,
                            session_id: runtime_session_id,
                            acp_session_id: String::new(),
                            auto_approve_mode: launch_settings.auto_approve_mode,
                            env: launch_settings.env.clone(),
                            preferences,
                        })
                        .await?;
                    (
                        prepared.session,
                        Some(agents::SessionRecoveryStrategy::CreatedNewSession),
                    )
                }
                Err(error) => return Err(error.into()),
            };
            if matches!(
                strategy,
                Some(agents::SessionRecoveryStrategy::CreatedNewSession)
            ) {
                crate::flush_conversation_persistence(conversation_id).await;
                self.ctx
                    .event_publisher
                    .flush_conversation(conversation_id)
                    .await;
            }
            restore_strategy = strategy;
            snapshot
        } else {
            if restorable_binding.is_some() {
                return Err(ConversationServiceError::Conflict(
                    "conversation already has a restorable ACP session; resume instead of session/new"
                        .into(),
                ));
            }
            if persisted_session
                .agent_id
                .as_ref()
                .is_some_and(|prev| prev != &agent_id)
                || latest_binding
                    .as_ref()
                    .is_some_and(|binding| binding.agent_id != agent_id)
            {
                crate::flush_conversation_persistence(conversation_id).await;
                self.ctx
                    .event_publisher
                    .flush_conversation(conversation_id)
                    .await;
            }
            let prepared = self
                .ctx
                .agent_runtime
                .prepare_session(EnsureAgentSessionInput {
                    agent_id: agent_id.clone(),
                    launch_lock: launch_settings.launch_lock.clone(),
                    workspace_id: workspace.id,
                    working_dir: PathBuf::from(&working_dir),
                    additional_directories,
                    session_id: runtime_session_id,
                    acp_session_id: String::new(),
                    auto_approve_mode: launch_settings.auto_approve_mode,
                    env: launch_settings.env.clone(),
                    preferences,
                })
                .await?;
            prepared.session
        };

        // Preferred controls are applied before the first broadcast. Replay is
        // skip-if-current, so it only fires when that apply was rejected or the
        // in-memory driver never ran it.
        self.replay_remembered_session_controls(
            conversation_id,
            runtime_session_id,
            latest_binding.as_ref(),
        )
        .await;

        let controls = match self
            .ctx
            .agent_runtime
            .session_controls_snapshot(runtime_session_id)
            .await
        {
            Ok(controls) => controls,
            Err(agents::AgentError::ConnectionNotFound(connection_id)) => {
                tracing::warn!(
                    %conversation_id,
                    %connection_id,
                    "session controls snapshot missed a live bind; using retained controls"
                );
                self.ctx
                    .agent_runtime
                    .retained_session_controls(runtime_session_id)
                    .await
                    .unwrap_or_default()
            }
            Err(error) => return Err(error.into()),
        };
        if let Err(error) =
            crate::record_open_capability_catalog(pool, &agent_id, &launch_settings, &controls)
                .await
        {
            tracing::warn!(
                %error,
                agent_id = %agent_id,
                "failed to record live capability catalog"
            );
        }
        self.commit_native_binding(
            conversation_id,
            &agent_id,
            &working_dir,
            &runtime_snapshot.acp_session_id,
            runtime_snapshot.connection_id,
            effective_instance.as_deref(),
        )
        .await?;
        self.ctx
            .agent_runtime
            .commit_prepared_session(runtime_session_id)
            .await;
        if let Err(error) =
            crate::collaboration::invalidate_space_delivery_prompt_injections(pool, conversation_id)
                .await
        {
            tracing::warn!(
                error = %error.message,
                %conversation_id,
                "failed to reset collaboration prompt injection after session bind"
            );
        }
        self.update_runtime_state(conversation_id, |state| {
            state.conversation_id = Some(conversation_id);
            state.acp_session_id = Some(runtime_snapshot.acp_session_id.clone());
            state.connection_id = Some(runtime_snapshot.connection_id.to_string());
            state.connection_status = Some("ready".to_string());
        })
        .await;
        let should_record_recovery = restore_strategy.as_ref().is_some_and(|strategy| {
            matches!(strategy, agents::SessionRecoveryStrategy::CreatedNewSession)
        }) || latest_binding
            .as_ref()
            .is_some_and(|binding| binding.status == "failed");
        if should_record_recovery {
            let strategy = restore_strategy.unwrap_or(if restored_existing_session {
                agents::SessionRecoveryStrategy::Resumed
            } else {
                agents::SessionRecoveryStrategy::CreatedNewSession
            });
            let continues_from = match &strategy {
                agents::SessionRecoveryStrategy::CreatedNewSession => {
                    previous_acp_session_id.filter(|old| *old != runtime_snapshot.acp_session_id)
                }
                _ => None,
            };
            self.record_agent_binding_recovered(conversation_id, strategy, continues_from)
                .await?;
        }
        Ok(controls)
    }

    async fn resolve_session_working_dir_fallback(
        &self,
        pool: &SqlitePool,
        conversation_id: Uuid,
        session_workspace_id: Uuid,
    ) -> Result<String, ConversationServiceError> {
        let execution_workspace_id = crate::isolated_workspace::execution_workspace_id(
            &self.ctx,
            conversation_id,
            session_workspace_id,
        )
        .await
        .map_err(|error| ConversationServiceError::Internal(error.message))?;
        let workspace = match Workspace::find_by_id(pool, execution_workspace_id).await? {
            Some(workspace) => workspace,
            None if execution_workspace_id != session_workspace_id => {
                Workspace::find_by_id(pool, session_workspace_id)
                    .await?
                    .ok_or_else(|| {
                        ConversationServiceError::NotFound(format!(
                            "Workspace {session_workspace_id} for conversation {conversation_id} was not found"
                        ))
                    })?
            }
            None => {
                return Err(ConversationServiceError::NotFound(format!(
                    "Workspace {session_workspace_id} for conversation {conversation_id} was not found"
                )));
            }
        };
        let container_ref = self
            .ctx
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await?;
        let members =
            WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id).await?;
        Ok(self
            .ctx
            .host
            .resolve_working_dir_for_members(&workspace, &container_ref, &members)
            .unwrap_or(container_ref))
    }
}

/// Record the controls chosen while creating a conversation, before that
/// conversation is shown. Session establishment prefers this binding over the
/// agent's last-used defaults, so the create-form mode is the mode the new ACP
/// session opens with and later resumes with.
pub async fn remember_creation_session_controls(
    pool: &SqlitePool,
    conversation_id: Uuid,
    mode: Option<&str>,
    config_overrides: impl IntoIterator<Item = AgentSessionConfigOverride>,
) {
    let mode = mode.map(str::trim).filter(|mode| !mode.is_empty());
    let config_overrides = config_overrides
        .into_iter()
        .filter(|item| !item.key.trim().is_empty() && !item.value.trim().is_empty())
        .map(|item| AgentSessionConfigOverride {
            key: item.key.trim().to_string(),
            value: item.value.trim().to_string(),
        })
        .collect::<Vec<_>>();
    if mode.is_none() && config_overrides.is_empty() {
        return;
    }
    persist_confirmed_session_controls(pool, conversation_id, mode, &config_overrides).await;
}

async fn prune_stale_seat_inherited_model(
    pool: &SqlitePool,
    binding: &ConversationAgentBindingRecord,
    member_config: &crate::collaboration::MemberSessionConfig,
) {
    if seat_has_explicit_config_key(member_config, "model") {
        return;
    }
    let Some(updated_json) =
        remove_config_selection_keys(&binding.config_selection_json, &["model"])
    else {
        return;
    };
    if let Err(error) = sqlx::query(
        r#"UPDATE conversation_agent_bindings
           SET config_selection_json = ?,
               updated_at = datetime('now', 'subsec')
           WHERE id = ?"#,
    )
    .bind(&updated_json)
    .bind(binding.id)
    .execute(pool)
    .await
    {
        tracing::warn!(
            binding_id = %binding.id,
            conversation_id = %binding.conversation_id,
            %error,
            "failed to prune stale inherited model from collaboration seat binding"
        );
    }
}

/// Persist a confirmed mode / config selection onto the conversation's active
/// binding, returning any SQLite error on the conversation-scoped binding write.
/// Global per-agent `agent_session_defaults` (only used as initial default for
/// brand-new conversations) stays best-effort.
pub(super) async fn persist_confirmed_session_controls_strict(
    pool: &SqlitePool,
    conversation_id: Uuid,
    mode: Option<&str>,
    config_overrides: &[AgentSessionConfigOverride],
) -> Result<(), sqlx::Error> {
    persist_confirmed_session_controls_inner(pool, conversation_id, mode, config_overrides, true)
        .await
}

async fn persist_confirmed_session_controls_inner(
    pool: &SqlitePool,
    conversation_id: Uuid,
    mode: Option<&str>,
    config_overrides: &[AgentSessionConfigOverride],
    update_agent_defaults: bool,
) -> Result<(), sqlx::Error> {
    let config_selection_json = (!config_overrides.is_empty())
        .then(|| {
            serde_json::to_string(
                &config_overrides
                    .iter()
                    .map(|ovr| {
                        (
                            ovr.key.clone(),
                            serde_json::Value::String(ovr.value.clone()),
                        )
                    })
                    .collect::<serde_json::Map<_, _>>(),
            )
            .ok()
        })
        .flatten();
    if mode.is_none() && config_selection_json.is_none() {
        return Ok(());
    }

    let resolved_target =
        resolve_conversation_target_agent_and_instance(pool, conversation_id).await?;
    let active_binding =
        ConversationAgentBindingRecord::active_for_conversation(pool, conversation_id).await?;
    let pending_handoff =
        resolved_target
            .as_ref()
            .is_some_and(|(target_agent_id, effective_instance)| {
                active_binding.as_ref().is_some_and(|binding| {
                    !super::continuation::binding_matches_target_instance(
                        binding,
                        target_agent_id,
                        effective_instance.as_deref(),
                    ) && binding.resume_allowed
                })
            })
            && conversation_has_recorded_turns(pool, conversation_id).await?;

    let defaults_agent_id = if pending_handoff {
        // Pending cross-agent or cross-instance handoff: never overwrite
        // `sessions.active_agent_binding_id` (which anchors the handoff source)
        // and never mutate the previous agent's binding. If the target already
        // has a prior inactive binding on this conversation, update it in place
        // without activating it.
        if let Some((target_agent_id, effective_instance)) = resolved_target.as_ref() {
            let bindings =
                ConversationAgentBindingRecord::list_for_conversation(pool, conversation_id)
                    .await?;
            if let Some(existing_target) = bindings.iter().rev().find(|binding| {
                super::continuation::binding_matches_target_instance(
                    binding,
                    target_agent_id,
                    effective_instance.as_deref(),
                )
            }) {
                let merged = config_selection_json.as_deref().map(|incoming| {
                    merge_config_selection_json(&existing_target.config_selection_json, incoming)
                });
                sqlx::query(
                    "UPDATE conversation_agent_bindings \
                     SET current_mode = COALESCE(?, current_mode), \
                         config_selection_json = COALESCE(?, config_selection_json), \
                         updated_at = datetime('now', 'subsec') \
                     WHERE id = ?",
                )
                .bind(mode)
                .bind(merged)
                .bind(existing_target.id)
                .execute(pool)
                .await?;
            }
            Some(target_agent_id.clone())
        } else {
            None
        }
    } else {
        // Live sessions are not given a binding until import or fork. Without a row,
        // the update below matches nothing and a cold resume replays only the agent
        // default (Antigravity: Default + Gemini 3.8 Flash).
        ensure_conversation_binding_for_controls(pool, conversation_id).await?;
        ConversationAgentBindingRecord::update_session_controls_selection(
            pool,
            conversation_id,
            mode,
            config_selection_json.as_deref(),
        )
        .await?;
        ConversationAgentBindingRecord::active_for_conversation(pool, conversation_id)
            .await
            .ok()
            .flatten()
            .map(|binding| binding.agent_id)
            .or_else(|| resolved_target.map(|(agent_id, _)| agent_id))
    };

    if !update_agent_defaults {
        return Ok(());
    }
    // Last-used per Agent, same store new sessions already read (CodeG
    // `selector-prefs` per agentType). A rejected upsert must not fail the pick.
    if let Some(agent_id) = defaults_agent_id {
        let repo = SessionDefaultRepository::new(pool.clone());
        if let Some(mode) = mode.filter(|mode| !mode.is_empty())
            && let Err(error) = repo
                .upsert(
                    &agent_id,
                    "mode",
                    &serde_json::Value::String(mode.to_string()).to_string(),
                )
                .await
        {
            tracing::warn!(
                %conversation_id,
                agent_id = %agent_id,
                %error,
                "failed to remember the agent's last-used session mode"
            );
        }
        for override_item in config_overrides {
            let value_json = serde_json::Value::String(override_item.value.clone()).to_string();
            if let Err(error) = repo
                .upsert(&agent_id, &override_item.key, &value_json)
                .await
            {
                tracing::warn!(
                    %conversation_id,
                    agent_id = %agent_id,
                    option_id = %override_item.key,
                    %error,
                    "failed to remember the agent's last-used session config"
                );
            }
        }
    }
    Ok(())
}

/// Best-effort wrapper around `persist_confirmed_session_controls_strict` for
/// background callers (e.g. turn start or conversation creation metadata) where
/// failing to remember a selection must not fail an already-accepted action.
///
/// For collaboration seats (`collaboration_members`), background turn-start or
/// creation syncs must not persist an inherited/observed `"model"` when the
/// member has no explicit `"model"` override, and must not overwrite global
/// `agent_session_defaults`.
pub(super) async fn persist_confirmed_session_controls(
    pool: &SqlitePool,
    conversation_id: Uuid,
    mode: Option<&str>,
    config_overrides: &[AgentSessionConfigOverride],
) {
    let member_config =
        crate::collaboration::load_conversation_member_session_config(pool, conversation_id)
            .await
            .ok()
            .flatten();
    let (filtered_overrides, update_agent_defaults) = match member_config.as_ref() {
        Some(cfg) => {
            let keep_model = seat_has_explicit_config_key(cfg, "model");
            let filtered: Vec<AgentSessionConfigOverride> = config_overrides
                .iter()
                .filter(|item| keep_model || item.key != "model")
                .cloned()
                .collect();
            (filtered, false)
        }
        None => (config_overrides.to_vec(), true),
    };
    if let Err(error) = persist_confirmed_session_controls_inner(
        pool,
        conversation_id,
        mode,
        &filtered_overrides,
        update_agent_defaults,
    )
    .await
    {
        tracing::warn!(
            %conversation_id,
            %error,
            "failed to remember the conversation's session-control selection"
        );
    }
}

pub(crate) async fn conversation_has_recorded_turns(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let _ = crate::ensure_legacy_jsonl_migrated_on_pool(pool, conversation_id).await?;
    let has_recorded: i64 = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM conversation_turns
                WHERE conversation_id = ?1
                  AND NOT (status = 'pending' AND prompt_id IS NULL)
           ) OR EXISTS(
               SELECT 1 FROM conversation_events
                WHERE conversation_id = ?1
                  AND event_kind IN (
                      'assistant_text_delta',
                      'assistant_reasoning_delta',
                      'assistant_content_appended',
                      'tool_call_upsert',
                      'turn_completed'
                  )
           )"#,
    )
    .bind(conversation_id)
    .fetch_one(pool)
    .await?;
    Ok(has_recorded != 0)
}

async fn linked_agent_for_external_session(
    pool: &SqlitePool,
    conversation_id: Uuid,
    external_session_id: &str,
    bindings: &[ConversationAgentBindingRecord],
) -> Option<AgentId> {
    if let Some(agent_id) = bindings
        .iter()
        .rev()
        .find(|binding| binding.acp_session_id.as_deref() == Some(external_session_id))
        .map(|binding| binding.agent_id.clone())
    {
        return Some(agent_id);
    }
    let raw_rows: Vec<String> = sqlx::query_scalar(
        r#"SELECT raw_json
           FROM conversation_events
           WHERE conversation_id = ?
             AND event_kind = 'agent_binding_ready'
             AND raw_json IS NOT NULL
           ORDER BY sequence DESC
           LIMIT 8"#,
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
    .ok()?;
    for raw in raw_rows {
        let value = match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(value) => value,
            Err(error) => {
                tracing::warn!(
                    %conversation_id,
                    %error,
                    "invalid agent_binding_ready raw_json; ignoring"
                );
                continue;
            }
        };
        if value
            .get("acp_session_id")
            .and_then(serde_json::Value::as_str)
            == Some(external_session_id)
            && let Some(raw_agent) = value.get("agent_id").and_then(serde_json::Value::as_str)
            && let Ok(agent_id) = AgentId::parse(raw_agent)
        {
            return Some(agent_id);
        }
    }
    None
}

/// Open the conversation's binding when a confirmed selection arrives before any
/// other writer. Resume resolves the workspace itself, so this row only has to
/// carry the agent and the ACP id the session already stored.
async fn ensure_conversation_binding_for_controls(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<(), sqlx::Error> {
    let Some(session) = Session::find_by_id(pool, conversation_id).await? else {
        return Ok(());
    };
    let Some((agent_id, target_instance)) =
        resolve_conversation_target_agent_and_instance(pool, conversation_id).await?
    else {
        return Ok(());
    };
    if ConversationAgentBindingRecord::active_for_conversation(pool, conversation_id)
        .await?
        .is_some_and(|latest| {
            super::continuation::binding_matches_target_instance(
                &latest,
                &agent_id,
                target_instance.as_deref(),
            )
        })
    {
        return Ok(());
    }
    let acp_session_id = session
        .external_session_id
        .filter(|id| !is_placeholder_acp_session_id(id));
    let restored = acp_session_id.is_some();
    let continuation_key =
        super::continuation::continuation_key(agent_id.as_str(), "", target_instance.as_deref());
    // A missing binding shows agent mentions. Recording an empty MCP list would
    // look like a session that started before delegation was delivered and hide
    // them (ADR-0065). This row does not decide which servers the process gets.
    let mcp_servers_json = r#"["dimo-delegation-mcp"]"#;
    ConversationAgentBindingRecord::create(
        pool,
        Uuid::new_v4(),
        CreateConversationAgentBinding {
            conversation_id,
            agent_id: &agent_id,
            working_dir: "",
            acp_session_id: acp_session_id.as_deref(),
            continuation_key: Some(&continuation_key),
            acp_protocol_version: None,
            runtime_version: None,
            acp_version: None,
            load_supported: restored,
            resume_supported: restored,
            close_supported: false,
            terminal_supported: false,
            additional_directories_supported: false,
            prompt_capabilities_json: "{}",
            session_capabilities_json: "{}",
            client_capabilities_json: "{}",
            mcp_servers_json,
            modes_json: "[]",
            config_options_json: "[]",
            current_mode: None,
            config_selection_json: "{}",
            status: if restored {
                BindingStatus::Ready
            } else {
                BindingStatus::Connecting
            },
        },
    )
    .await?;
    Ok(())
}

fn is_offline_controls_fallback_error(error: &agents::AgentError) -> bool {
    matches!(
        error,
        agents::AgentError::SessionNotFound(_)
            | agents::AgentError::ConnectionNotFound(_)
            | agents::AgentError::AcpSessionNotBound
            | agents::AgentError::ConnectionClosed(_)
    ) || error.is_connection_death()
}

async fn resolve_conversation_target_agent_and_instance(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<Option<(AgentId, Option<String>)>, sqlx::Error> {
    let Some(session) = Session::find_by_id(pool, conversation_id).await? else {
        return Ok(None);
    };
    let agent_id = match session.agent_id {
        Some(agent_id) => agent_id,
        None => {
            let Some(resolved) = resolve_agent_id_from_executor(session.executor.as_deref()) else {
                return Ok(None);
            };
            let _ = Session::update_agent_metadata(
                pool,
                conversation_id,
                session.external_session_id.as_deref(),
                Some(&resolved),
            )
            .await;
            resolved
        }
    };
    let requested_instance = db::models::session::normalize_provider_instance_id(
        session.provider_instance_id.as_deref(),
    );
    let effective_instance = crate::resolve_effective_provider_instance_id(
        pool,
        &agent_id,
        requested_instance.as_deref(),
    )
    .await
    .ok()
    .flatten()
    .or(requested_instance);
    Ok(Some((agent_id, effective_instance)))
}

fn merge_config_selection_json(existing_json: &str, incoming_json: &str) -> String {
    let mut merged =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(existing_json)
            .unwrap_or_default();
    if let Ok(incoming) =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(incoming_json)
    {
        for (key, value) in incoming {
            merged.insert(key, value);
        }
    }
    serde_json::Value::Object(merged).to_string()
}
