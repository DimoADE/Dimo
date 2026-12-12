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

}

mod ensure_and_persist;
pub use ensure_and_persist::*;
