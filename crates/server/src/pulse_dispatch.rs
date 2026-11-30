//! Rich Target dispatch execution (`Session`, `Bot`, `Group`, `User`, `Workflow`),
//! `ThreadKeyed` session reuse & isolation, `BotTurnMailbox` serial/coalescing drain loop,
//! and busy-target detection for `skip_if_busy` temporal rules.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::Path,
    sync::Arc,
};

use agents::{AgentId, AgentSessionConfigOverride, ConversationInputPayload};
use api_types::{
    bot_v2::{
        BotAutomationRecord, BotHostEvent, BotItemPriority, BotItemRecord, BotItemSourceKind,
        BotItemStatus, BotWorkerRunRecord, CreateBotItemRequest, MemoryTidyRunRecord,
        WorkspaceTopologySnapshot,
    },
    pulse::{
        BotConversationScope, EventEnvelope, GroupDispatchMode, PulseTargetSpec, PulseTemporalSpec,
        PulseWorkspaceIsolation, SessionDeliveryStrategy, SessionTargetMode,
    },
};
use application::{
    ConversationExecutionPort, ConversationSessionExecutionPort, Principal, StartWorkflowRequest,
    WorkflowExecutionPort, WorkflowStoreExecutionPort,
};
use async_trait::async_trait;
use bots::{
    error::{BotError, BotResult},
    items::{
        BotItemService, DefaultBotWorkerOrchestrator, SqliteBotItemService, WorkerExecutionAdapter,
        WorkerLaunchHandle, WorkerLaunchSpec, WorkerRespondOutcome,
    },
    memory::{
        DefaultBotMemoryService, MemoryTidyTriggerRequest, MemoryTidyUpRunner,
        RuleBasedMemoryTidyModel, ToolFreeMemoryTidyModel,
    },
};
use chrono::{DateTime, SecondsFormat, Utc};
use conversations::{
    ConversationContext, ConversationSteerInput, SubmitConversationInput, collaboration,
    isolated_workspace::create_isolated_workspace,
};
use db::models::{
    bot_v2::{BotDb, ensure_bot_v2_schema},
    collaboration_identity::resolve_pulse_bot_session,
    conversation_turn::ConversationTurnRecord,
    pulse::{ensure_pulse_schema, pulse_outbox_wake},
    session::{CreateSession, Session},
    task::{CreateTask, Task, TaskStatus},
    workspace::{CreateWorkspace, Workspace},
};
use pulse::{
    BUILTIN_LOOK_AROUND_ID, BuiltinBotRuleBinding, LOOK_AROUND_AUTOMATION_REL_PATH,
    LookAroundAutomationConfig, LookAroundExecutionContext, LookAroundFailureOutcome,
    LookAroundRuntimeState, MEMORY_TIDY_UP_AUTOMATION_REL_PATH, PulseDispatchAction,
    PulseDispatchPlan, PulseEngine, SuggestionCandidate, classify_builtin_bot_rule,
    render_callback_payload_text,
};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use uuid::Uuid;
use workflows::{WorkflowCore, WorkflowStore, notify_workflow_work};

pub(crate) use crate::host::events::BOT_V2_HOST_EVENT;
use crate::{COLLABORATION_SPACE_CHANGED_EVENT, domains::ServerApplicationDomains};

impl ServerApplicationDomains {
    pub(crate) async fn resume_waiting_workflows(&self, envelope: &EventEnvelope) {
        let wf_core = WorkflowCore::new(WorkflowStore::new(self.pool.clone()));
        if let Ok(resumed) = wf_core
            .dispatch_event_to_waiting_runs(envelope, Uuid::new_v4())
            .await
            && !resumed.is_empty()
        {
            notify_workflow_work();
        }
    }

    pub(crate) async fn execute_pulse_dispatch_plan(&self, plan: &PulseDispatchPlan) {
        let trigger_envelope = if plan.event_id.is_empty() {
            None
        } else {
            self.pulse_engine
                .store()
                .get_envelope_by_event_id(&plan.event_id)
                .await
                .ok()
                .flatten()
        };

        let mut matched_rule_ids = BTreeSet::new();
        for action in &plan.actions {
            if let Some(rule_id) = action_rule_id(action) {
                matched_rule_ids.insert(rule_id.to_string());
            }
        }

        // Run rule-matched actions before subscription follow-ups so newly spawned
        // `ThreadKeyed` sessions bind their UUIDs into `pulse_thread_subscriptions`
        // and deduplicate cleanly within the same event dispatch plan.
        let mut ordered_actions: Vec<&PulseDispatchAction> = plan.actions.iter().collect();
        ordered_actions.sort_by_key(|action| match action {
            PulseDispatchAction::SpawnOrSendSession { rule_id, .. } => {
                usize::from(rule_id.is_none())
            }
            _ => 0,
        });

        let mut dispatched_sessions = HashSet::new();
        let mut saw_outbox = false;
        let mut rule_errors: BTreeMap<String, String> = BTreeMap::new();

        for action in ordered_actions {
            if matches!(action, PulseDispatchAction::EnqueueOutbox { .. }) {
                saw_outbox = true;
            }
            if let Err(error) = Box::pin(self.execute_pulse_dispatch_action(
                action,
                trigger_envelope.as_ref(),
                &mut dispatched_sessions,
            ))
            .await
            {
                if let Some(rule_id) = action_rule_id(action) {
                    rule_errors
                        .entry(rule_id.to_string())
                        .or_insert_with(|| error.clone());
                }
                tracing::debug!(
                    ?error,
                    "Pulse dispatch action completed in best-effort mode"
                );
            }
        }

        let now_iso = Utc::now().to_rfc3339();
        let store = self.pulse_engine.store();
        for rule_id in &matched_rule_ids {
            let Ok(Some(rule)) = store.get_rule(rule_id).await else {
                continue;
            };
            let has_enabled_callback = if let Some(cb) = rule.spec.callback.as_ref()
                && cb.enabled
                && !cb.destination.trim().is_empty()
            {
                if let Some(env) = trigger_envelope.as_ref() {
                    let rendered_text = render_callback_payload_text(cb, &rule.spec.name, env);
                    let target_kind = cb.kind.as_str().to_string();
                    let dedupe_key = format!("rule-callback:{}:{}", rule.id, env.event_id);
                    let payload = json!({
                        "ruleId": rule.id,
                        "ruleName": rule.spec.name,
                        "destination": cb.destination.trim(),
                        "headers": cb.headers,
                        "renderedText": rendered_text,
                        "eventId": env.event_id,
                        "eventType": env.event_type,
                        "threadKey": env.thread_key,
                        "replyChannel": env.reply_channels.first(),
                        "payload": env.payload,
                    });
                    let _ = store
                        .enqueue_outbox(
                            &Uuid::new_v4().to_string(),
                            &dedupe_key,
                            &target_kind,
                            &payload,
                            &now_iso,
                        )
                        .await;
                    saw_outbox = true;
                }
                true
            } else {
                false
            };

            if !has_enabled_callback {
                let (status, summary) = if let Some(err) = rule_errors.get(rule_id) {
                    ("failed", err.clone())
                } else if let Some(env) = trigger_envelope.as_ref() {
                    (
                        "succeeded",
                        format!("Dispatched `{}` ({})", env.event_type, env.event_id),
                    )
                } else {
                    ("succeeded", "Dispatched Pulse targets".to_string())
                };
                let _ = store
                    .record_rule_task_run(rule_id, status, &summary, &now_iso)
                    .await;
            }
        }

        if saw_outbox {
            pulse_outbox_wake().notify_one();
            Box::pin(self.drain_pulse_outbox()).await;
        }
    }

    async fn execute_pulse_dispatch_action(
        &self,
        action: &PulseDispatchAction,
        trigger_envelope: Option<&EventEnvelope>,
        dispatched_sessions: &mut HashSet<Uuid>,
    ) -> Result<(), String> {
        match action {
            PulseDispatchAction::SpawnOrSendSession {
                rule_id,
                mode,
                agent_id,
                model_override,
                workspace_isolation,
                project_id,
                existing_session_id,
                delivery_strategy,
                subscribe_thread,
                thread_key,
                prompt,
                ..
            } => {
                let base_workspace = self
                    .resolve_default_workspace(project_id.as_deref())
                    .await?
                    .ok_or_else(|| "no workspace available for Pulse session target".to_string())?;
                let parsed_agent = resolve_fallback_agent_id(agent_id)?;

                let (conversation_id, target_workspace_id, created_new) = match mode {
                    SessionTargetMode::ExistingSession => {
                        if let Some(id) = existing_session_id
                            .as_deref()
                            .and_then(|raw| Uuid::parse_str(raw).ok())
                            && let Ok(Some(existing)) = Session::find_by_id(&self.pool, id).await
                        {
                            (existing.id, existing.workspace_id, false)
                        } else if let Some(tk) = thread_key.as_deref()
                            && let Some(bound) = self.find_bound_thread_session(tk).await
                        {
                            (bound.id, bound.workspace_id, false)
                        } else {
                            let (new_id, ws_id) = self
                                .create_pulse_session(
                                    &base_workspace,
                                    &parsed_agent,
                                    *workspace_isolation,
                                    rule_id.as_deref(),
                                    thread_key.as_deref(),
                                    prompt,
                                )
                                .await?;
                            (new_id, ws_id, true)
                        }
                    }
                    SessionTargetMode::ThreadKeyed => {
                        if let Some(tk) = thread_key.as_deref()
                            && let Some(bound) = self.find_bound_thread_session(tk).await
                        {
                            (bound.id, bound.workspace_id, false)
                        } else {
                            let (new_id, ws_id) = self
                                .create_pulse_session(
                                    &base_workspace,
                                    &parsed_agent,
                                    *workspace_isolation,
                                    rule_id.as_deref(),
                                    thread_key.as_deref(),
                                    prompt,
                                )
                                .await?;
                            (new_id, ws_id, true)
                        }
                    }
                    SessionTargetMode::EphemeralFresh => {
                        let (new_id, ws_id) = self
                            .create_pulse_session(
                                &base_workspace,
                                &parsed_agent,
                                *workspace_isolation,
                                rule_id.as_deref(),
                                thread_key.as_deref(),
                                prompt,
                            )
                            .await?;
                        (new_id, ws_id, true)
                    }
                };

                let had_placeholder = existing_session_id
                    .as_deref()
                    .is_some_and(|raw| raw.starts_with("session:"));
                if let Some(tk) = thread_key.as_deref().filter(|s| !s.trim().is_empty())
                    && (*subscribe_thread
                        || *mode == SessionTargetMode::ThreadKeyed
                        || (created_new && had_placeholder))
                {
                    let _ = self
                        .pulse_engine
                        .store()
                        .bind_session_thread_subscription(
                            tk,
                            &conversation_id.to_string(),
                            &Utc::now().to_rfc3339(),
                        )
                        .await;
                }

                if !dispatched_sessions.insert(conversation_id) {
                    return Ok(());
                }

                let mut config_overrides = Vec::new();
                if let Some(model) = model_override.as_deref().filter(|s| !s.trim().is_empty()) {
                    config_overrides.push(AgentSessionConfigOverride {
                        key: "model".to_string(),
                        value: model.to_string(),
                    });
                }

                let port = ConversationSessionExecutionPort::new(self.conversations.clone());
                if *delivery_strategy == SessionDeliveryStrategy::Steer {
                    let active_turn_id = find_active_turn_id(&self.pool, conversation_id).await;
                    if let Some(expected_turn_id) = active_turn_id
                        && port
                            .steer(ConversationSteerInput {
                                conversation_id,
                                expected_turn_id,
                                operation_id: Uuid::new_v4(),
                                text: prompt.clone(),
                                display_text: None,
                                images: Vec::new(),
                                file_refs: Vec::new(),
                                mode_override: None,
                                config_overrides: config_overrides.clone(),
                                principal: json!({ "source": "pulse_session_steer" }),
                                promoted_input_id: None,
                                promoted_input_expected_revision: None,
                                allow_interrupt_restart: false,
                            })
                            .await
                            .is_ok()
                    {
                        return Ok(());
                    }
                }

                port.submit_input(SubmitConversationInput {
                    conversation_id,
                    operation_id: Uuid::new_v4(),
                    payload: ConversationInputPayload {
                        continuation_policy: None,
                        expected_binding_revision: None,
                        agent_id: parsed_agent,
                        workspace_id: target_workspace_id,
                        executor_profile_id: None,
                        provider_instance_id: None,
                        text: prompt.clone(),
                        display_text: None,
                        images: Vec::new(),
                        mode_override: None,
                        config_overrides,
                        workflow_refs: Vec::new(),
                        file_refs: Vec::new(),
                        internal_prompt_contributions: Vec::new(),
                        collaboration_origin: None,
                    },
                    principal: json!({
                        "source": "pulse_session_dispatch",
                        "ruleId": rule_id,
                    }),
                })
                .await
                .map_err(|err| err.to_string())?;
                Ok(())
            }
            PulseDispatchAction::EnqueueBotMailbox {
                rule_id,
                mailbox_item_id,
                member_id,
                ..
            } => {
                if let Some(rid) = rule_id.as_deref()
                    && let Some(binding) = self.resolve_builtin_bot_rule_binding(rid).await
                {
                    let _ = self
                        .pulse_engine
                        .store()
                        .complete_bot_turn(mailbox_item_id)
                        .await;
                    return self
                        .execute_builtin_bot_binding(rid, binding, Utc::now())
                        .await;
                }
                self.drain_bot_mailbox(member_id).await.map(|_| ())
            }
            PulseDispatchAction::DispatchGroupStage {
                space_id,
                dispatch_mode,
                message,
                ..
            } => {
                let to = match dispatch_mode {
                    GroupDispatchMode::SpecificSeat { member_id } => vec![member_id.clone()],
                    GroupDispatchMode::MentionSeats { member_id_list, .. } => {
                        member_id_list.clone()
                    }
                    GroupDispatchMode::ModeratorTriage {
                        moderator_member_id,
                    } => vec![moderator_member_id.clone()],
                    // An empty audience routes a user post to the default agent.
                    GroupDispatchMode::BroadcastLogOnly => vec!["User".to_string()],
                };
                collaboration::post_to_space_delayed_with(
                    &self.pool,
                    collaboration::PostToSpace {
                        caller_id: None,
                        space_id: space_id.clone(),
                        content: message.clone(),
                        summary: Some("Pulse Event".to_string()),
                        to,
                        in_reply_to: None,
                        operation_id: Uuid::new_v4(),
                    },
                    None,
                    &conversations::ScopedConversationControl::new(self.conversations.clone())
                        .delivery_context(),
                )
                .await
                .map_err(|err| err.to_string())?;
                self.events.emit(
                    COLLABORATION_SPACE_CHANGED_EVENT,
                    json!({ "spaceId": space_id }),
                );
                Ok(())
            }
            PulseDispatchAction::CreateUserInteraction { .. }
            | PulseDispatchAction::EnqueueOutbox { .. } => {
                self.emit_pulse_deck_changed();
                Ok(())
            }
            PulseDispatchAction::StartOrResumeWorkflow {
                rule_id,
                workflow_id,
                pinned_version,
                inputs,
                thread_key,
                ..
            } => {
                let wf_uuid = Uuid::parse_str(workflow_id).map_err(|err| err.to_string())?;
                let wf_core = WorkflowCore::new(WorkflowStore::new(self.pool.clone()));
                let versions = wf_core
                    .versions(wf_uuid, 50)
                    .await
                    .map_err(|err| err.to_string())?;
                let target_version = versions
                    .iter()
                    .find(|v| v.version == i64::from(*pinned_version))
                    .or_else(|| versions.first())
                    .ok_or_else(|| format!("workflow `{wf_uuid}` has no published versions"))?;
                let workspace = self
                    .resolve_workflow_workspace(rule_id.as_deref(), trigger_envelope)
                    .await?
                    .ok_or_else(|| "no workspace available for workflow target".to_string())?;
                let mut input_obj = serde_json::Map::new();
                for (k, v) in inputs {
                    input_obj.insert(k.clone(), Value::String(v.clone()));
                }
                if let Some(tk) = thread_key
                    && !input_obj.contains_key("threadKey")
                {
                    input_obj.insert("threadKey".to_string(), Value::String(tk.clone()));
                }
                if let Some(env) = trigger_envelope {
                    let env_json = serde_json::to_value(env).unwrap_or(Value::Null);
                    input_obj
                        .entry("eventId".to_string())
                        .or_insert_with(|| Value::String(env.event_id.clone()));
                    input_obj
                        .entry("eventType".to_string())
                        .or_insert_with(|| Value::String(env.event_type.clone()));
                    input_obj
                        .entry("occurredAt".to_string())
                        .or_insert_with(|| Value::String(env.occurred_at.clone()));
                    input_obj
                        .entry("source".to_string())
                        .or_insert_with(|| env_json.get("source").cloned().unwrap_or(Value::Null));
                    input_obj
                        .entry("actor".to_string())
                        .or_insert_with(|| env_json.get("actor").cloned().unwrap_or(Value::Null));
                    if let Some(tk) = &env.thread_key {
                        input_obj
                            .entry("threadKey".to_string())
                            .or_insert_with(|| Value::String(tk.clone()));
                    }
                    input_obj
                        .entry("correlations".to_string())
                        .or_insert_with(|| json!(env.correlations));
                    input_obj
                        .entry("replyChannels".to_string())
                        .or_insert_with(|| json!(env.reply_channels));
                    if let Some(first_rc) = env.reply_channels.first() {
                        input_obj
                            .entry("replyChannel".to_string())
                            .or_insert_with(|| json!(first_rc));
                        input_obj
                            .entry("replyTo".to_string())
                            .or_insert_with(|| Value::String(first_rc.channel_id.clone()));
                    }
                    input_obj
                        .entry("payload".to_string())
                        .or_insert_with(|| env.payload.clone());
                    input_obj
                        .entry("rootEventId".to_string())
                        .or_insert_with(|| Value::String(env.trace.root_event_id.clone()));
                    input_obj
                        .entry("parentHopCount".to_string())
                        .or_insert_with(|| Value::Number(env.trace.hop_count.into()));
                }
                let port = WorkflowStoreExecutionPort::with_conversations(
                    self.pool.clone(),
                    self.conversations.clone(),
                );
                port.start(
                    &Principal::local_desktop(),
                    Uuid::new_v4(),
                    StartWorkflowRequest {
                        definition_version_id: target_version.id,
                        workspace_id: workspace.id,
                        input: Value::Object(input_obj),
                        policy_override: None,
                        debug_step_id: None,
                    },
                )
                .await
                .map_err(|err| err.to_string())?;
                notify_workflow_work();
                Ok(())
            }
        }
    }

    async fn find_bound_thread_session(&self, thread_key: &str) -> Option<Session> {
        let subs = self
            .pulse_engine
            .store()
            .list_active_subscriptions_for_thread(thread_key)
            .await
            .ok()?;
        for sub in subs {
            if sub.subscriber_kind == "session"
                && let Ok(session_uuid) = Uuid::parse_str(&sub.subscriber_id)
                && let Ok(Some(found)) = Session::find_by_id(&self.pool, session_uuid).await
            {
                return Some(found);
            }
        }
        None
    }

    async fn create_pulse_session(
        &self,
        base_workspace: &Workspace,
        parsed_agent: &AgentId,
        isolation: PulseWorkspaceIsolation,
        rule_id: Option<&str>,
        thread_key: Option<&str>,
        prompt: &str,
    ) -> Result<(Uuid, Uuid), String> {
        let new_id = Uuid::new_v4();
        let label = match (thread_key, rule_id) {
            (Some(tk), _) => format!("Pulse · {tk}"),
            (None, Some(rid)) => format!("Pulse · {rid}"),
            (None, None) => "Pulse Session".to_string(),
        };

        let target_workspace_id = self
            .prepare_pulse_session_workspace(base_workspace, new_id, isolation, &label)
            .await;

        Session::create(
            &self.pool,
            &CreateSession {
                executor: Some(parsed_agent.as_str().to_string()),
                agent_id: Some(parsed_agent.clone()),
                provider_instance_id: None,
                task_id: Some(base_workspace.task_id),
                name: Some(label),
                initial_prompt: Some(prompt.to_string()),
                status: None,
            },
            new_id,
            target_workspace_id,
        )
        .await
        .map_err(|err| err.to_string())?;

        Ok((new_id, target_workspace_id))
    }

    async fn prepare_pulse_session_workspace(
        &self,
        base_workspace: &Workspace,
        conversation_id: Uuid,
        isolation: PulseWorkspaceIsolation,
        label: &str,
    ) -> Uuid {
        match isolation {
            PulseWorkspaceIsolation::ProjectRoot => base_workspace.id,
            PulseWorkspaceIsolation::Scratch => {
                let scratch_dir = std::env::temp_dir()
                    .join("vibex-pulse-scratch")
                    .join(conversation_id.to_string());
                let _ = tokio::fs::create_dir_all(&scratch_dir).await;
                let dir_str = scratch_dir.to_string_lossy().into_owned();

                let Ok(task) = Task::create(
                    &self.pool,
                    &CreateTask {
                        project_id: base_workspace.project_id,
                        title: label.to_string(),
                        description: None,
                        status: Some(TaskStatus::Todo),
                        parent_workspace_id: Some(base_workspace.id),
                        image_ids: None,
                    },
                    Uuid::new_v4(),
                )
                .await
                else {
                    return base_workspace.id;
                };

                match Workspace::create(
                    &self.pool,
                    &CreateWorkspace {
                        project_id: base_workspace.project_id,
                        parent_workspace_id: Some(base_workspace.id),
                        branch: base_workspace.branch.clone(),
                        container_ref: Some(dir_str.clone()),
                        use_worktree: false,
                        agent_working_dir: Some(dir_str),
                    },
                    Uuid::new_v4(),
                    task.id,
                )
                .await
                {
                    Ok(ws) => ws.id,
                    Err(_) => base_workspace.id,
                }
            }
            PulseWorkspaceIsolation::IsolatedWorktree => {
                let short_id = &conversation_id.simple().to_string()[..12];
                match create_isolated_workspace(
                    &self.conversations,
                    base_workspace.id,
                    Uuid::new_v4(),
                    format!("pulse/{short_id}"),
                    label.to_string(),
                    "pulse-session",
                )
                .await
                {
                    Ok((isolated_id, _)) => isolated_id,
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            workspace_id = %base_workspace.id,
                            "Pulse isolated worktree creation unavailable; falling back to default workspace"
                        );
                        base_workspace.id
                    }
                }
            }
        }
    }

    /// Drains queued `PulseBotMailbox` items for a single `member_id` while honoring
    /// active in-flight turns (`fifo_serial` and `coalesce_batch`).
    pub(crate) async fn drain_bot_mailbox(&self, member_id: &str) -> Result<usize, String> {
        let mut drained = 0usize;
        let store = self.pulse_engine.store();

        for _ in 0..32 {
            let Some(peeked) = store
                .peek_next_bot_turn(member_id)
                .await
                .map_err(|err| err.to_string())?
            else {
                break;
            };

            // Workflow-owned Bot steps (`wf-bot:*`) must be claimed by `WorkflowAgentDispatcher`
            // so `workflow_step_runs.turn_id` is bound atomically.
            if peeked.id.starts_with("wf-bot:") {
                notify_workflow_work();
                break;
            }

            if let Some(rid) = peeked.rule_id.as_deref()
                && let Some(binding) = self.resolve_builtin_bot_rule_binding(rid).await
            {
                let Some(claimed) = self
                    .pulse_engine
                    .claim_next_bot_turn(member_id, Utc::now())
                    .await
                    .map_err(|err| err.to_string())?
                else {
                    break;
                };
                match self
                    .execute_builtin_bot_binding(rid, binding, Utc::now())
                    .await
                {
                    Ok(()) => {
                        let _ = store.complete_bot_turn(&claimed.primary.id).await;
                        drained += 1;
                        continue;
                    }
                    Err(err) => {
                        let _ = store.fail_bot_turn(&claimed.primary.id).await;
                        return Err(err);
                    }
                }
            }

            // Prefer Bot v2 Bots first so mailbox turns dispatch directly through the Bot's
            // durable Coordinator conversation (honoring `home_path`, `default_agent_id`,
            // `default_model`, and Coordinator session registration) instead of falling back
            // to legacy `resolve_pulse_bot_session` that synthesizes a fake `codex` member.
            if let Ok(bot) =
                bots::BotHomeService::get_bot(self.bots.homes.as_ref(), member_id).await
            {
                let ensured = match self.bots.ensure_bot_chat(&bot.id).await {
                    Ok(ensured) => ensured,
                    Err(err) => {
                        if let Ok(Some(claimed)) = self
                            .pulse_engine
                            .claim_next_bot_turn(member_id, Utc::now())
                            .await
                        {
                            let _ = store.fail_bot_turn(&claimed.primary.id).await;
                        }
                        return Err(err.to_string());
                    }
                };
                if let Ok(conv_uuid) = Uuid::parse_str(&ensured.conversation_id)
                    && find_active_turn_id(&self.pool, conv_uuid).await.is_some()
                {
                    // Keep queued items in `queued` status while the Bot turn is running so
                    // concurrent arrivals coalesce cleanly under `coalesce_batch` or wait FIFO.
                    break;
                }
                let Some(claimed) = self
                    .pulse_engine
                    .claim_next_bot_turn(member_id, Utc::now())
                    .await
                    .map_err(|err| err.to_string())?
                else {
                    break;
                };
                match self
                    .bots
                    .send_bot_chat_message(&bot.id, &claimed.combined_prompt, "pulse_bot_mailbox")
                    .await
                {
                    Ok(_) => {
                        let _ = store.complete_bot_turn(&claimed.primary.id).await;
                        drained += 1;
                        continue;
                    }
                    Err(err) => {
                        let _ = store.fail_bot_turn(&claimed.primary.id).await;
                        return Err(err.to_string());
                    }
                }
            }

            let trigger_envelope = if peeked.event_id.is_empty() {
                None
            } else {
                store
                    .get_envelope_by_event_id(&peeked.event_id)
                    .await
                    .ok()
                    .flatten()
            };
            let Some(workspace) = self
                .resolve_workflow_workspace(peeked.rule_id.as_deref(), trigger_envelope.as_ref())
                .await?
            else {
                break;
            };
            let topic_key = match peeked.conversation_scope {
                BotConversationScope::FixedPrimary => None,
                BotConversationScope::PerThreadTopic => peeked.thread_key.as_deref(),
            };
            let bot_session =
                match resolve_pulse_bot_session(&self.pool, member_id, topic_key, workspace.id)
                    .await
                {
                    Ok(session) => session,
                    Err(err) => {
                        if let Ok(Some(claimed)) = self
                            .pulse_engine
                            .claim_next_bot_turn(member_id, Utc::now())
                            .await
                        {
                            let _ = store.fail_bot_turn(&claimed.primary.id).await;
                        }
                        return Err(err.to_string());
                    }
                };

            if find_active_turn_id(&self.pool, bot_session.conversation_id)
                .await
                .is_some()
            {
                // Keep queued items in `queued` status while the Bot turn is running so
                // concurrent arrivals coalesce cleanly under `coalesce_batch` or wait FIFO.
                break;
            }

            let Some(claimed) = self
                .pulse_engine
                .claim_next_bot_turn(member_id, Utc::now())
                .await
                .map_err(|err| err.to_string())?
            else {
                break;
            };

            let agent_id = resolve_fallback_agent_id(&bot_session.agent)?;
            let mut config_overrides = Vec::new();
            if let Some(model) = bot_session.model.as_deref() {
                config_overrides.push(AgentSessionConfigOverride {
                    key: "model".to_string(),
                    value: model.to_string(),
                });
            }
            let submitted = ConversationSessionExecutionPort::new(self.conversations.clone())
                .submit_input(SubmitConversationInput {
                    conversation_id: bot_session.conversation_id,
                    operation_id: Uuid::new_v4(),
                    payload: ConversationInputPayload {
                        continuation_policy: None,
                        expected_binding_revision: None,
                        agent_id,
                        workspace_id: bot_session.workspace_id,
                        executor_profile_id: None,
                        provider_instance_id: None,
                        text: claimed.combined_prompt,
                        display_text: None,
                        images: Vec::new(),
                        mode_override: None,
                        config_overrides,
                        workflow_refs: Vec::new(),
                        file_refs: Vec::new(),
                        internal_prompt_contributions: Vec::new(),
                        collaboration_origin: None,
                    },
                    principal: json!({
                        "source": "pulse_bot_mailbox",
                        "memberId": member_id,
                        "mailboxItemId": claimed.primary.id,
                    }),
                })
                .await;

            match submitted {
                Ok(_) => {
                    let _ = store.complete_bot_turn(&claimed.primary.id).await;
                    drained += 1;
                }
                Err(err) => {
                    let _ = store.fail_bot_turn(&claimed.primary.id).await;
                    return Err(err.to_string());
                }
            }
        }

        Ok(drained)
    }

    pub(crate) async fn drain_all_queued_bot_mailboxes(&self) {
        if ensure_pulse_schema(&self.pool).await.is_err() {
            return;
        }
        let Ok(member_ids) = self.pulse_engine.store().list_queued_bot_member_ids().await else {
            return;
        };
        for member_id in member_ids {
            let _ = self.drain_bot_mailbox(&member_id).await;
        }
    }

    /// Computes rule IDs whose targets currently have active in-flight turns/runs
    /// so `TemporalScheduleSpec.skip_if_busy` suppresses overlapping timer fires.
    pub(crate) async fn compute_busy_pulse_rule_ids(&self) -> HashSet<String> {
        let mut busy_rules = HashSet::new();
        let store = self.pulse_engine.store();

        let Ok(rules) = store.list_enabled_rules().await else {
            return busy_rules;
        };
        let temporal_rules: Vec<_> = rules
            .into_iter()
            .filter(|r| {
                matches!(
                    r.spec.temporal,
                    Some(PulseTemporalSpec::Interval {
                        skip_if_busy: true,
                        ..
                    })
                )
            })
            .collect();
        if temporal_rules.is_empty() {
            return busy_rules;
        }

        let in_flight_convs: HashSet<Uuid> = ConversationTurnRecord::list_in_flight(&self.pool)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|t| t.conversation_id)
            .collect();
        let claimed_bots: HashSet<String> = store
            .list_claimed_bot_member_ids()
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        let default_ws = self.resolve_default_workspace(None).await.ok().flatten();

        for rule in temporal_rules {
            let mut is_busy = false;
            for target in &rule.spec.targets {
                match target {
                    PulseTargetSpec::Session {
                        existing_session_id,
                        ..
                    } => {
                        if let Some(id) = existing_session_id
                            .as_deref()
                            .and_then(|s| Uuid::parse_str(s).ok())
                            && in_flight_convs.contains(&id)
                        {
                            is_busy = true;
                        }
                        if !is_busy && !in_flight_convs.is_empty() {
                            let tag = format!("Pulse · {}", rule.id);
                            for &conv_id in &in_flight_convs {
                                if let Ok(Some(sess)) =
                                    Session::find_by_id(&self.pool, conv_id).await
                                    && sess.name.as_deref() == Some(tag.as_str())
                                {
                                    is_busy = true;
                                    break;
                                }
                            }
                        }
                    }
                    PulseTargetSpec::Bot { member_id, .. } => {
                        if claimed_bots.contains(member_id) {
                            is_busy = true;
                        } else if !in_flight_convs.is_empty()
                            && let Some(ws) = &default_ws
                            && let Ok(bot_sess) =
                                resolve_pulse_bot_session(&self.pool, member_id, None, ws.id).await
                            && in_flight_convs.contains(&bot_sess.conversation_id)
                        {
                            is_busy = true;
                        }
                    }
                    PulseTargetSpec::Workflow { workflow_id, .. } => {
                        if let Ok(wf_uuid) = Uuid::parse_str(workflow_id) {
                            let active_count: i64 = sqlx::query_scalar(
                                "SELECT COUNT(*) FROM workflow_runs
                                 WHERE definition_id = ? AND status IN ('running', 'waiting')",
                            )
                            .bind(wf_uuid)
                            .fetch_one(&self.pool)
                            .await
                            .unwrap_or(0);
                            if active_count > 0 {
                                is_busy = true;
                            }
                        }
                    }
                    _ => {}
                }
                if is_busy {
                    break;
                }
            }
            if is_busy {
                busy_rules.insert(rule.id);
            }
        }

        busy_rules
    }

    pub(crate) async fn resolve_workflow_workspace(
        &self,
        rule_id: Option<&str>,
        envelope: Option<&EventEnvelope>,
    ) -> Result<Option<Workspace>, String> {
        let mut project_id_hint = None;
        if let Some(rid) = rule_id
            && let Ok(Some(rule)) = self.pulse_engine.store().get_rule(rid).await
        {
            if let Some(raw_ws) = rule.spec.workspace_id.as_deref()
                && let Ok(ws_id) = Uuid::parse_str(raw_ws)
                && let Ok(Some(ws)) = Workspace::find_by_id(&self.pool, ws_id).await
                && !ws.archived
            {
                return Ok(Some(ws));
            }
            project_id_hint = rule.spec.project_id;
        }
        if project_id_hint.is_none()
            && let Some(env) = envelope
            && let Some(repo_slug) = env.payload.get("repository").and_then(Value::as_str)
        {
            let repo_short = repo_slug
                .trim()
                .rsplit('/')
                .next()
                .unwrap_or(repo_slug.trim());
            if !repo_short.is_empty() {
                let by_ws_repo = sqlx::query_as::<_, Workspace>(
                    "SELECT w.* FROM workspaces w
                     JOIN workspace_repos wr ON wr.workspace_id = w.id
                     JOIN repos r ON r.id = wr.repo_id
                     WHERE w.archived = 0
                       AND (lower(r.name) = lower(?) OR lower(r.display_name) = lower(?))
                     ORDER BY w.updated_at DESC LIMIT 1",
                )
                .bind(repo_short)
                .bind(repo_short)
                .fetch_optional(&self.pool)
                .await
                .map_err(|err| err.to_string())?;
                if by_ws_repo.is_some() {
                    return Ok(by_ws_repo);
                }
                let by_project_repo = sqlx::query_as::<_, Workspace>(
                    "SELECT w.* FROM workspaces w
                     JOIN project_repos pr ON pr.project_id = w.project_id
                     JOIN repos r ON r.id = pr.repo_id
                     WHERE w.archived = 0
                       AND (lower(r.name) = lower(?) OR lower(r.display_name) = lower(?))
                     ORDER BY w.updated_at DESC LIMIT 1",
                )
                .bind(repo_short)
                .bind(repo_short)
                .fetch_optional(&self.pool)
                .await
                .map_err(|err| err.to_string())?;
                if by_project_repo.is_some() {
                    return Ok(by_project_repo);
                }
            }
        }
        self.resolve_default_workspace(project_id_hint.as_deref())
            .await
    }

    pub(crate) async fn resolve_default_workspace(
        &self,
        project_id_hint: Option<&str>,
    ) -> Result<Option<Workspace>, String> {
        if let Some(raw_pid) = project_id_hint
            && let Ok(pid) = Uuid::parse_str(raw_pid)
        {
            let row = sqlx::query_as::<_, Workspace>(
                "SELECT * FROM workspaces WHERE project_id = ? AND archived = 0 ORDER BY updated_at DESC LIMIT 1",
            )
            .bind(pid)
            .fetch_optional(&self.pool)
            .await
            .map_err(|err| err.to_string())?;
            if row.is_some() {
                return Ok(row);
            }
        }
        sqlx::query_as::<_, Workspace>(
            "SELECT * FROM workspaces WHERE archived = 0 ORDER BY updated_at DESC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|err| err.to_string())
    }
}

async fn find_active_turn_id(pool: &sqlx::SqlitePool, conversation_id: Uuid) -> Option<Uuid> {
    ConversationTurnRecord::list_for_conversation(pool, conversation_id)
        .await
        .ok()?
        .into_iter()
        .rev()
        .find(|turn| {
            matches!(
                turn.status.as_str(),
                "pending" | "queued" | "running" | "blocked"
            )
        })
        .map(|turn| turn.id)
}

pub(crate) fn resolve_fallback_agent_id(raw: &str) -> Result<AgentId, String> {
    let trimmed = raw.trim();
    if let Some(kind) = agents::AgentKind::from_lenient(trimmed)
        && let Ok(canonical) = AgentId::parse(kind.as_str())
    {
        return Ok(canonical);
    }
    AgentId::parse(trimmed)
        .or_else(|_| AgentId::parse("claude_code"))
        .map_err(|err| err.to_string())
}

fn action_rule_id(action: &PulseDispatchAction) -> Option<&str> {
    match action {
        PulseDispatchAction::SpawnOrSendSession { rule_id, .. }
        | PulseDispatchAction::EnqueueBotMailbox { rule_id, .. }
        | PulseDispatchAction::DispatchGroupStage { rule_id, .. }
        | PulseDispatchAction::CreateUserInteraction { rule_id, .. }
        | PulseDispatchAction::StartOrResumeWorkflow { rule_id, .. }
        | PulseDispatchAction::EnqueueOutbox { rule_id, .. } => rule_id.as_deref(),
    }
}

/// Strictly read-only inspection seam used by `builtin:look-around`.
#[async_trait]
pub(crate) trait LookAroundInspector: Send + Sync {
    async fn inspect(
        &self,
        ctx: &LookAroundExecutionContext,
        bot_home: &Path,
    ) -> Result<Vec<SuggestionCandidate>, String>;
}

/// Default safe no-op read-only inspector until a proactive inspection model is attached.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct NoopLookAroundInspector;

#[async_trait]
impl LookAroundInspector for NoopLookAroundInspector {
    async fn inspect(
        &self,
        ctx: &LookAroundExecutionContext,
        _bot_home: &Path,
    ) -> Result<Vec<SuggestionCandidate>, String> {
        ctx.ensure_read_only().map_err(|err| err.to_string())?;
        Ok(Vec::new())
    }
}

/// Outcome of a single `builtin:look-around` dispatch pass.
#[derive(Debug, Clone)]
pub(crate) enum LookAroundDispatchOutcome {
    Completed {
        created_items: Vec<BotItemRecord>,
        deduplicated_count: usize,
    },
    Failed {
        consecutive_failures: u32,
        remaining_before_pause: u32,
        error: String,
    },
    AutoPausedNeedsYou {
        consecutive_failures: u32,
        alert_item: Box<BotItemRecord>,
        error: String,
    },
}

/// Minimal `WorkerExecutionAdapter` used by Pulse usage-limit resume triggers to wake
/// `usage_limit_paused` worker conversations via `ConversationSessionExecutionPort`.
#[derive(Clone)]
pub(crate) struct ServerWorkerResumeAdapter {
    pool: SqlitePool,
    conversations: ConversationContext,
}

impl ServerWorkerResumeAdapter {
    pub(crate) fn new(pool: SqlitePool, conversations: ConversationContext) -> Self {
        Self {
            pool,
            conversations,
        }
    }
}

#[async_trait]
impl WorkerExecutionAdapter for ServerWorkerResumeAdapter {
    async fn launch_worker(&self, _spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
        Err(BotError::Internal(anyhow::anyhow!(
            "ServerWorkerResumeAdapter only supports resuming paused worker conversations"
        )))
    }

    async fn inspect_conversation(
        &self,
        _conversation_id: &str,
        _target_env_id: Option<&str>,
    ) -> BotResult<(Vec<String>, Option<Value>)> {
        Ok((Vec::new(), None))
    }

    async fn steer_conversation(
        &self,
        conversation_id: &str,
        _target_env_id: Option<&str>,
        instruction: &str,
    ) -> BotResult<()> {
        let conv_uuid = Uuid::parse_str(conversation_id).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid worker conversation_id `{conversation_id}`: {err}"
            ))
        })?;
        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| BotError::NotFound(format!("conversation `{conversation_id}`")))?;

        let raw_agent = session
            .agent_id
            .as_ref()
            .map(|id| id.as_str())
            .or(session.executor.as_deref())
            .unwrap_or("claude_code");
        let agent_id = resolve_fallback_agent_id(raw_agent)
            .map_err(|err| BotError::InvalidInput(format!("invalid session agent: {err}")))?;

        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        if let Some(expected_turn_id) = find_active_turn_id(&self.pool, conv_uuid).await
            && port
                .steer(ConversationSteerInput {
                    conversation_id: conv_uuid,
                    expected_turn_id,
                    operation_id: Uuid::new_v4(),
                    text: instruction.to_string(),
                    display_text: None,
                    images: Vec::new(),
                    file_refs: Vec::new(),
                    mode_override: None,
                    config_overrides: Vec::new(),
                    principal: json!({ "source": "pulse_usage_limit_resume" }),
                    promoted_input_id: None,
                    promoted_input_expected_revision: None,
                    allow_interrupt_restart: false,
                })
                .await
                .is_ok()
        {
            return Ok(());
        }

        port.submit_input(SubmitConversationInput {
            conversation_id: conv_uuid,
            operation_id: Uuid::new_v4(),
            payload: ConversationInputPayload {
                continuation_policy: None,
                expected_binding_revision: None,
                agent_id,
                workspace_id: session.workspace_id,
                executor_profile_id: None,
                provider_instance_id: session.provider_instance_id,
                text: instruction.to_string(),
                display_text: None,
                images: Vec::new(),
                mode_override: None,
                config_overrides: Vec::new(),
                workflow_refs: Vec::new(),
                file_refs: Vec::new(),
                internal_prompt_contributions: Vec::new(),
                collaboration_origin: None,
            },
            principal: json!({ "source": "pulse_usage_limit_resume" }),
        })
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;
        Ok(())
    }

    async fn respond_pending_request(
        &self,
        _conversation_id: &str,
        _target_env_id: Option<&str>,
        _response: Value,
    ) -> BotResult<WorkerRespondOutcome> {
        Err(BotError::Internal(anyhow::anyhow!(
            "ServerWorkerResumeAdapter does not handle pending permission responses"
        )))
    }

    async fn cancel_execution(
        &self,
        _conversation_id: Option<&str>,
        _delegation_run_id: Option<&str>,
        _target_env_id: Option<&str>,
        _reason: Option<&str>,
    ) -> BotResult<()> {
        Ok(())
    }

    async fn promote_to_user_thread(
        &self,
        conversation_id: &str,
        _worktree_path: Option<&str>,
    ) -> BotResult<String> {
        Ok(conversation_id.to_string())
    }

    async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
        Ok(WorkspaceTopologySnapshot::default())
    }
}

impl ServerApplicationDomains {
    pub(crate) fn worker_resume_adapter(&self) -> Arc<dyn WorkerExecutionAdapter> {
        Arc::new(ServerWorkerResumeAdapter::new(
            self.pool.clone(),
            self.conversations.clone(),
        ))
    }

    pub(crate) async fn resolve_builtin_bot_rule_binding(
        &self,
        rule_id: &str,
    ) -> Option<BuiltinBotRuleBinding> {
        let rule = self
            .pulse_engine
            .store()
            .get_rule(rule_id)
            .await
            .ok()
            .flatten();
        classify_builtin_bot_rule(rule_id, rule.as_ref().map(|r| &r.spec))
    }

    pub(crate) async fn execute_builtin_bot_binding(
        &self,
        rule_id: &str,
        binding: BuiltinBotRuleBinding,
        now: DateTime<Utc>,
    ) -> Result<(), String> {
        match binding {
            BuiltinBotRuleBinding::MemoryTidyUp {
                bot_id,
                model_override,
                dry_run,
            } => {
                let record = dispatch_builtin_memory_tidy_up_with(
                    &self.pool,
                    &bot_id,
                    model_override,
                    dry_run,
                    Arc::new(RuleBasedMemoryTidyModel::default()),
                    now,
                )
                .await?;
                self.emit_bot_v2_event(&BotHostEvent::BotMemoryTidyUpdated {
                    bot_id: record.bot_id,
                    run_id: record.id,
                    status: record.status,
                });
                self.emit_pulse_deck_changed();
                Ok(())
            }
            BuiltinBotRuleBinding::LookAround {
                bot_id,
                read_only,
                model_override,
            } => {
                let outcome = dispatch_builtin_look_around_with(
                    &self.pool,
                    &self.pulse_engine,
                    rule_id,
                    &bot_id,
                    read_only,
                    model_override,
                    Arc::new(NoopLookAroundInspector),
                    now,
                )
                .await?;
                match outcome {
                    LookAroundDispatchOutcome::Completed {
                        created_items,
                        deduplicated_count,
                    } => {
                        tracing::debug!(
                            created_count = created_items.len(),
                            deduplicated_count,
                            "look-around dispatch pass completed"
                        );
                        for item in created_items {
                            self.emit_bot_v2_event(&BotHostEvent::BotItemChanged {
                                bot_id: item.bot_id,
                                group_id: item.group_id,
                                item_id: item.id,
                                status: item.status,
                                version: item.version,
                            });
                        }
                        self.emit_pulse_deck_changed();
                        Ok(())
                    }
                    LookAroundDispatchOutcome::Failed {
                        consecutive_failures,
                        remaining_before_pause,
                        error,
                    } => {
                        tracing::warn!(
                            consecutive_failures,
                            remaining_before_pause,
                            error = %error,
                            "look-around dispatch pass failed"
                        );
                        self.emit_pulse_deck_changed();
                        Err(error)
                    }
                    LookAroundDispatchOutcome::AutoPausedNeedsYou {
                        consecutive_failures,
                        alert_item,
                        error,
                    } => {
                        let alert_item = *alert_item;
                        tracing::warn!(
                            consecutive_failures,
                            alert_item_id = %alert_item.id,
                            error = %error,
                            "look-around automation auto-paused into Needs You"
                        );
                        self.emit_bot_v2_event(&BotHostEvent::BotItemChanged {
                            bot_id: alert_item.bot_id,
                            group_id: alert_item.group_id,
                            item_id: alert_item.id,
                            status: alert_item.status,
                            version: alert_item.version,
                        });
                        self.emit_pulse_deck_changed();
                        Err(error)
                    }
                }
            }
            BuiltinBotRuleBinding::UsageLimitResume { .. } => {
                let resumed =
                    dispatch_usage_limit_resume_with(&self.pool, self.worker_resume_adapter(), now)
                        .await?;
                for worker in resumed {
                    self.emit_bot_v2_event(&BotHostEvent::BotWorkerUpdated {
                        bot_id: worker.bot_id,
                        item_id: worker.item_id,
                        worker_run_id: worker.id,
                        status: worker.status,
                        progress_phase: worker.progress_phase,
                    });
                }
                self.emit_pulse_deck_changed();
                Ok(())
            }
        }
    }

    pub(crate) fn emit_bot_v2_event(&self, event: &BotHostEvent) {
        if let Ok(payload) = serde_json::to_value(event) {
            self.events.emit(BOT_V2_HOST_EVENT, payload);
        }
    }
}

/// Executes `builtin:memory-tidy-up` through `MemoryTidyUpRunner` and updates
/// `<bot_home>/automations/memory-tidy-up.json` `lastRunAt` metadata.
pub(crate) async fn dispatch_builtin_memory_tidy_up_with(
    pool: &SqlitePool,
    bot_id: &str,
    model_override: Option<String>,
    dry_run: bool,
    model: Arc<dyn ToolFreeMemoryTidyModel>,
    now: DateTime<Utc>,
) -> Result<MemoryTidyRunRecord, String> {
    ensure_bot_v2_schema(pool)
        .await
        .map_err(|err| err.to_string())?;
    let bot = BotDb::get_by_id(pool, bot_id)
        .await
        .map_err(|err| err.to_string())?
        .ok_or_else(|| format!("bot `{bot_id}` not found"))?;
    let home_dir = Path::new(&bot.home_path);

    let effective_model_override = model_override.or_else(|| {
        read_automation_record(&home_dir.join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH))
            .and_then(|rec| rec.model_id)
    });

    let runner = MemoryTidyUpRunner::new(pool.clone(), model);
    let record = runner
        .run(
            bot_id,
            home_dir,
            &MemoryTidyTriggerRequest {
                bot_id: bot_id.to_string(),
                model_override: effective_model_override,
                dry_run,
            },
            &[],
            now,
        )
        .await
        .map_err(|err| err.to_string())?;

    let now_iso = now.to_rfc3339_opts(SecondsFormat::Millis, true);
    let _ = patch_automation_file(
        &home_dir.join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH),
        |automation| {
            automation.last_run_at = Some(now_iso.clone());
            automation.consecutive_failures = 0;
        },
    );

    Ok(record)
}

/// Executes `builtin:look-around` under a strict read-only guard with suggestion fingerprint
/// deduplication and 3-consecutive-failure auto-pause + `NeedsYou` alert escalation.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn dispatch_builtin_look_around_with(
    pool: &SqlitePool,
    pulse_engine: &PulseEngine,
    rule_id: &str,
    bot_id: &str,
    binding_read_only: bool,
    model_override: Option<String>,
    inspector: Arc<dyn LookAroundInspector>,
    now: DateTime<Utc>,
) -> Result<LookAroundDispatchOutcome, String> {
    ensure_bot_v2_schema(pool)
        .await
        .map_err(|err| err.to_string())?;
    ensure_pulse_schema(pool)
        .await
        .map_err(|err| err.to_string())?;

    let bot = BotDb::get_by_id(pool, bot_id)
        .await
        .map_err(|err| err.to_string())?
        .ok_or_else(|| format!("bot `{bot_id}` not found"))?;
    let home_dir = Path::new(&bot.home_path);
    let automation_path = home_dir.join(LOOK_AROUND_AUTOMATION_REL_PATH);

    let mut config = read_automation_record(&automation_path)
        .map(|rec| LookAroundAutomationConfig::from_automation_record(&rec))
        .unwrap_or_else(|| LookAroundAutomationConfig::default_for_bot(bot_id));
    if let Some(override_model) = model_override {
        config.model_id = Some(override_model);
    }

    if !binding_read_only || !config.read_only {
        return Err(format!(
            "builtin:look-around for bot `{bot_id}` requires strictly read-only execution context"
        ));
    }

    let ctx = config.execution_context().map_err(|err| err.to_string())?;
    ctx.ensure_read_only().map_err(|err| err.to_string())?;

    let mut state = LookAroundRuntimeState::load_from_bot_home(home_dir, bot_id)
        .map_err(|err| err.to_string())?;
    let now_iso = now.to_rfc3339_opts(SecondsFormat::Millis, true);
    let item_service = SqliteBotItemService::new(pool.clone());

    match inspector.inspect(&ctx, home_dir).await {
        Ok(candidates) => {
            let non_empty_count = candidates
                .iter()
                .filter(|c| !c.title.trim().is_empty())
                .count();
            let accepted =
                state.filter_and_record_suggestions(candidates, ctx.dedup_window_secs, now);
            let deduplicated_count = non_empty_count.saturating_sub(accepted.len());
            state.record_success(now);
            state
                .save_to_bot_home(home_dir)
                .map_err(|err| err.to_string())?;

            let _ = patch_automation_file(&automation_path, |automation| {
                automation.consecutive_failures = 0;
                automation.last_run_at = Some(now_iso.clone());
            });

            let mut created_items = Vec::with_capacity(accepted.len());
            for (candidate, fingerprint) in accepted {
                let source_ref = candidate
                    .source_ref
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("look-around:{}", fingerprint.as_str()));
                let item = item_service
                    .create_item(CreateBotItemRequest {
                        bot_id: bot_id.to_string(),
                        group_id: None,
                        parent_item_id: None,
                        title: candidate.title,
                        summary: candidate.summary,
                        status: BotItemStatus::Open,
                        priority: BotItemPriority::Low,
                        source_kind: BotItemSourceKind::LookAround,
                        source_ref: Some(source_ref),
                        needs_you_reason: None,
                        needs_you_payload: None,
                        waiting_until: None,
                        waiting_event_topic: None,
                    })
                    .await
                    .map_err(|err| err.to_string())?;
                created_items.push(item);
            }

            Ok(LookAroundDispatchOutcome::Completed {
                created_items,
                deduplicated_count,
            })
        }
        Err(error) => {
            let failure_outcome = state.record_failure(&error, ctx.max_consecutive_failures, now);
            state
                .save_to_bot_home(home_dir)
                .map_err(|err| err.to_string())?;

            let memory_service = DefaultBotMemoryService::with_noop_model(pool.clone());
            let _ = memory_service
                .record_automation_failure(bot_id, BUILTIN_LOOK_AROUND_ID)
                .await;

            match failure_outcome {
                LookAroundFailureOutcome::Recorded {
                    consecutive_failures,
                    remaining_before_pause,
                } => {
                    let _ = patch_automation_file(&automation_path, |automation| {
                        automation.consecutive_failures = consecutive_failures;
                        automation.last_run_at = Some(now_iso.clone());
                    });
                    Ok(LookAroundDispatchOutcome::Failed {
                        consecutive_failures,
                        remaining_before_pause,
                        error,
                    })
                }
                LookAroundFailureOutcome::AutoPausedNeedsYou {
                    consecutive_failures,
                    reason,
                    alert_payload,
                    ..
                } => {
                    let _ = patch_automation_file(&automation_path, |automation| {
                        automation.consecutive_failures = consecutive_failures;
                        automation.enabled = false;
                        automation.last_run_at = Some(now_iso.clone());
                    });
                    let _ = pulse_engine
                        .store()
                        .set_rule_enabled(rule_id, false, Some(None), &now_iso)
                        .await;
                    pulse_engine.disarm_rule_sla(rule_id);

                    let alert_item = item_service
                        .create_item(CreateBotItemRequest {
                            bot_id: bot_id.to_string(),
                            group_id: None,
                            parent_item_id: None,
                            title: "Look Around auto-paused after repeated failures".to_string(),
                            summary: reason.clone(),
                            status: BotItemStatus::NeedsYou,
                            priority: BotItemPriority::High,
                            source_kind: BotItemSourceKind::LookAround,
                            source_ref: Some(format!(
                                "automation:{BUILTIN_LOOK_AROUND_ID}:{rule_id}"
                            )),
                            needs_you_reason: Some(reason),
                            needs_you_payload: Some(alert_payload),
                            waiting_until: None,
                            waiting_event_topic: None,
                        })
                        .await
                        .map_err(|err| err.to_string())?;

                    Ok(LookAroundDispatchOutcome::AutoPausedNeedsYou {
                        consecutive_failures,
                        alert_item: Box::new(alert_item),
                        error,
                    })
                }
            }
        }
    }
}

/// Resumes all due `usage_limit_paused` Bot workers whose `reset_at <= now`.
pub(crate) async fn dispatch_usage_limit_resume_with(
    pool: &SqlitePool,
    adapter: Arc<dyn WorkerExecutionAdapter>,
    now: DateTime<Utc>,
) -> Result<Vec<BotWorkerRunRecord>, String> {
    ensure_bot_v2_schema(pool)
        .await
        .map_err(|err| err.to_string())?;
    let orchestrator = DefaultBotWorkerOrchestrator::new(
        Arc::new(SqliteBotItemService::new(pool.clone())),
        adapter,
    );
    orchestrator
        .resume_due_usage_limit_workers(now)
        .await
        .map_err(|err| err.to_string())
}

fn read_automation_record(path: &Path) -> Option<BotAutomationRecord> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn patch_automation_file(
    path: &Path,
    mutate: impl FnOnce(&mut BotAutomationRecord),
) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let raw = fs::read_to_string(path).map_err(|err| err.to_string())?;
    let mut record: BotAutomationRecord =
        serde_json::from_str(&raw).map_err(|err| err.to_string())?;
    mutate(&mut record);
    let serialized = serde_json::to_string_pretty(&record).map_err(|err| err.to_string())?;
    let tmp_path = path.with_file_name(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("automation"),
        Uuid::new_v4().simple()
    ));
    fs::write(&tmp_path, format!("{serialized}\n")).map_err(|err| err.to_string())?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod builtin_bot_dispatch_tests {
    use std::{path::PathBuf, str::FromStr, sync::Mutex};

    use api_types::{
        bot_v2::{
            BotStatus, BotWorkerCompletionWake, BotWorkerStatus, BotWorktreeStrategy,
            DispatchWorkerRequest, MemoryTidyRunStatus,
        },
        pulse::MandateOrigin,
    };
    use bots::{
        items::{BotWorkerOrchestrator, InMemoryWorkerExecutionAdapter},
        memory::{TidyPromptInput, TidyProposal, ToolFreeMemoryTidyModel},
    };
    use chrono::Duration;
    use db::models::bot_v2::{BotItemDb, NewBotRow};
    use pulse::{LookAroundAutomationConfig, MemoryTidyUpAutomationConfig};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;

    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "dimo-w3b-dispatch-{label}-{}",
                Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&dir).expect("create scratch dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    async fn setup_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory sqlite pool");
        ensure_bot_v2_schema(&pool)
            .await
            .expect("ensure bot_v2 schema");
        ensure_pulse_schema(&pool)
            .await
            .expect("ensure pulse schema");
        pool
    }

    async fn seed_bot(pool: &SqlitePool, bot_id: &str, home_dir: &Path) {
        fs::create_dir_all(home_dir.join("automations")).expect("automations dir");
        fs::create_dir_all(home_dir.join("memory")).expect("memory dir");
        fs::write(
            home_dir.join("MEMORY.md"),
            "# Memory\n\n- Always run cargo fmt before commit.\n- 2026-11-29: Shipped W2-C.\n",
        )
        .expect("write MEMORY.md");
        fs::write(home_dir.join("SOUL.md"), "# Soul\nStay reliable.\n").expect("write SOUL.md");

        let tidy_rec = MemoryTidyUpAutomationConfig::default_for_bot(bot_id).to_automation_record();
        fs::write(
            home_dir.join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH),
            serde_json::to_string_pretty(&tidy_rec).expect("serialize tidy"),
        )
        .expect("write memory-tidy-up.json");

        let mut look_cfg = LookAroundAutomationConfig::default_for_bot(bot_id);
        look_cfg.enabled = true;
        let look_rec = look_cfg.to_automation_record();
        fs::write(
            home_dir.join(LOOK_AROUND_AUTOMATION_REL_PATH),
            serde_json::to_string_pretty(&look_rec).expect("serialize look-around"),
        )
        .expect("write look-around.json");

        BotDb::insert(
            pool,
            NewBotRow {
                id: bot_id.to_string(),
                slug: format!("{bot_id}-slug"),
                name: format!("Bot {bot_id}"),
                home_path: home_dir.to_string_lossy().into_owned(),
                default_agent_id: Some("claude_code".into()),
                default_model: None,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");
    }

    struct AppendingTidyModel;

    #[async_trait]
    impl ToolFreeMemoryTidyModel for AppendingTidyModel {
        async fn propose_tidy(&self, input: TidyPromptInput) -> BotResult<TidyProposal> {
            Ok(TidyProposal {
                proposed_memory_markdown: format!(
                    "{}\n- 2026-11-30: Tidy completed.\n",
                    input.raw_memory_markdown.trim_end()
                ),
                topic_updates: Vec::new(),
                archived_entries: Vec::new(),
                notes: vec!["consolidated memory".into()],
            })
        }
    }

    struct ScriptedInspector {
        outcomes: Mutex<std::collections::VecDeque<Result<Vec<SuggestionCandidate>, String>>>,
        observed_read_only: Mutex<Vec<bool>>,
    }

    impl ScriptedInspector {
        fn new(items: Vec<Result<Vec<SuggestionCandidate>, String>>) -> Self {
            Self {
                outcomes: Mutex::new(items.into()),
                observed_read_only: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl LookAroundInspector for ScriptedInspector {
        async fn inspect(
            &self,
            ctx: &LookAroundExecutionContext,
            _bot_home: &Path,
        ) -> Result<Vec<SuggestionCandidate>, String> {
            self.observed_read_only
                .lock()
                .expect("lock")
                .push(ctx.read_only);
            self.outcomes
                .lock()
                .expect("lock")
                .pop_front()
                .unwrap_or_else(|| Ok(Vec::new()))
        }
    }

    #[tokio::test]
    async fn memory_tidy_up_dispatch_runs_runner_and_updates_automation_file() {
        let pool = setup_pool().await;
        let dir = ScratchDir::new("tidy");
        seed_bot(&pool, "bot-tidy", dir.path()).await;
        let now = DateTime::parse_from_rfc3339("2026-11-30T03:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let record = dispatch_builtin_memory_tidy_up_with(
            &pool,
            "bot-tidy",
            Some("haiku".into()),
            false,
            Arc::new(AppendingTidyModel),
            now,
        )
        .await
        .expect("tidy dispatch succeeds");

        assert_eq!(record.status, MemoryTidyRunStatus::Committed);
        let updated_memory = fs::read_to_string(dir.path().join("MEMORY.md")).expect("read memory");
        assert!(updated_memory.contains("Tidy completed."));
        let updated_auto =
            read_automation_record(&dir.path().join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH))
                .expect("read updated tidy automation");
        assert!(updated_auto.last_run_at.is_some());
        assert_eq!(updated_auto.consecutive_failures, 0);
    }

    #[tokio::test]
    async fn look_around_enforces_read_only_deduplicates_and_auto_pauses_at_three_failures() {
        let pool = setup_pool().await;
        let engine = PulseEngine::new(pool.clone());
        let dir = ScratchDir::new("look-around");
        seed_bot(&pool, "bot-look", dir.path()).await;
        let now = DateTime::parse_from_rfc3339("2026-11-30T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let mut look_cfg = LookAroundAutomationConfig::default_for_bot("bot-look");
        look_cfg.enabled = true;
        let rule_id = look_cfg.rule_id();
        engine
            .save_rule(
                Some(rule_id.clone()),
                true,
                MandateOrigin::ExplicitHuman,
                look_cfg.to_pulse_rule_spec().expect("look rule spec"),
                None,
                now,
            )
            .await
            .expect("save look-around pulse rule");

        // 1. Read-only guard rejects mutating binding before calling inspector.
        let mutating_err = dispatch_builtin_look_around_with(
            &pool,
            &engine,
            &rule_id,
            "bot-look",
            false,
            None,
            Arc::new(NoopLookAroundInspector),
            now,
        )
        .await
        .expect_err("non-read-only binding must be rejected");
        assert!(mutating_err.contains("read-only"));

        // 2. Suggestion fingerprint deduplication across consecutive runs.
        let suggestion = SuggestionCandidate {
            title: "Open PR #42 needs rebase".into(),
            summary: "CI failed due to merge conflict".into(),
            source_ref: Some("github:pr:42".into()),
            category: Some("github".into()),
        };
        let dedup_inspector = Arc::new(ScriptedInspector::new(vec![
            Ok(vec![suggestion.clone(), suggestion.clone()]),
            Ok(vec![suggestion]),
        ]));

        let first = dispatch_builtin_look_around_with(
            &pool,
            &engine,
            &rule_id,
            "bot-look",
            true,
            None,
            dedup_inspector.clone(),
            now,
        )
        .await
        .expect("first look-around pass");
        match first {
            LookAroundDispatchOutcome::Completed {
                created_items,
                deduplicated_count,
            } => {
                assert_eq!(created_items.len(), 1);
                assert_eq!(deduplicated_count, 1);
                assert_eq!(created_items[0].source_kind, BotItemSourceKind::LookAround);
            }
            other => panic!("expected Completed, got {other:?}"),
        }

        let second = dispatch_builtin_look_around_with(
            &pool,
            &engine,
            &rule_id,
            "bot-look",
            true,
            None,
            dedup_inspector.clone(),
            now + Duration::hours(1),
        )
        .await
        .expect("second look-around pass");
        match second {
            LookAroundDispatchOutcome::Completed {
                created_items,
                deduplicated_count,
            } => {
                assert!(created_items.is_empty());
                assert_eq!(deduplicated_count, 1);
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        assert_eq!(
            *dedup_inspector.observed_read_only.lock().expect("lock"),
            vec![true, true]
        );

        // 3. Three consecutive failures auto-pause rule, disable automation file, and emit NeedsYou alert item.
        let failing_inspector = Arc::new(ScriptedInspector::new(vec![
            Err("connector timeout #1".into()),
            Err("connector timeout #2".into()),
            Err("connector timeout #3".into()),
        ]));

        for expected_strike in 1..=2 {
            let outcome = dispatch_builtin_look_around_with(
                &pool,
                &engine,
                &rule_id,
                "bot-look",
                true,
                None,
                failing_inspector.clone(),
                now + Duration::hours(2 + i64::from(expected_strike)),
            )
            .await
            .expect("strike recorded");
            match outcome {
                LookAroundDispatchOutcome::Failed {
                    consecutive_failures,
                    remaining_before_pause,
                    ..
                } => {
                    assert_eq!(consecutive_failures, expected_strike);
                    assert_eq!(remaining_before_pause, 3 - expected_strike);
                }
                other => panic!("expected Failed, got {other:?}"),
            }
        }

        let third = dispatch_builtin_look_around_with(
            &pool,
            &engine,
            &rule_id,
            "bot-look",
            true,
            None,
            failing_inspector,
            now + Duration::hours(5),
        )
        .await
        .expect("third strike auto-pauses");
        match third {
            LookAroundDispatchOutcome::AutoPausedNeedsYou {
                consecutive_failures,
                alert_item,
                ..
            } => {
                assert_eq!(consecutive_failures, 3);
                assert_eq!(alert_item.status, BotItemStatus::NeedsYou);
                assert!(
                    alert_item
                        .needs_you_reason
                        .as_deref()
                        .unwrap_or_default()
                        .contains("auto-paused")
                );
                assert!(alert_item.needs_you_payload.is_some());
            }
            other => panic!("expected AutoPausedNeedsYou, got {other:?}"),
        }

        let rule_after = engine
            .store()
            .get_rule(&rule_id)
            .await
            .expect("get rule")
            .expect("rule exists");
        assert!(!rule_after.enabled, "Pulse rule must be auto-disabled");

        let auto_after = read_automation_record(&dir.path().join(LOOK_AROUND_AUTOMATION_REL_PATH))
            .expect("read look-around.json");
        assert!(
            !auto_after.enabled,
            "automations/look-around.json must be auto-disabled"
        );
        assert_eq!(auto_after.consecutive_failures, 3);
    }

    #[tokio::test]
    async fn usage_limit_resume_wakes_due_worker_and_restores_parent_item() {
        let pool = setup_pool().await;
        let dir = ScratchDir::new("usage-resume");
        seed_bot(&pool, "bot-worker", dir.path()).await;

        let item_service = Arc::new(SqliteBotItemService::new(pool.clone()));
        let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
        let orchestrator = DefaultBotWorkerOrchestrator::new(item_service.clone(), adapter.clone());

        let item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-worker".into(),
                group_id: None,
                parent_item_id: None,
                title: "Implement auth migration".into(),
                summary: "Run migration tests".into(),
                status: BotItemStatus::Working,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create item");

        let worker = orchestrator
            .dispatch_worker(DispatchWorkerRequest {
                bot_id: "bot-worker".into(),
                item_id: item.id.clone(),
                prompt: "Implement OAuth refresh".into(),
                role_label: Some("backend".into()),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::NewWorktree,
                worktree_path: None,
                git_branch: None,
                agent_id: Some("claude_code".into()),
                model_id: None,
                completion_wake: BotWorkerCompletionWake::Always,
                connector_grants: Vec::new(),
            })
            .await
            .expect("dispatch worker");

        let reset_at = DateTime::parse_from_rfc3339("2026-11-30T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let paused = orchestrator
            .handle_usage_limit_pause(
                &worker.id,
                &reset_at.to_rfc3339_opts(SecondsFormat::Millis, true),
                Some("quota exhausted"),
            )
            .await
            .expect("pause worker");
        assert_eq!(paused.status, BotWorkerStatus::UsageLimitPaused);

        // Before reset_at: nothing resumes.
        let before = dispatch_usage_limit_resume_with(
            &pool,
            adapter.clone(),
            reset_at - Duration::minutes(1),
        )
        .await
        .expect("check before reset");
        assert!(before.is_empty());

        // At/after reset_at: worker wakes up and parent item returns to Working.
        let resumed = dispatch_usage_limit_resume_with(
            &pool,
            adapter.clone(),
            reset_at + Duration::seconds(5),
        )
        .await
        .expect("resume due worker");
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].id, worker.id);
        assert_eq!(resumed[0].status, BotWorkerStatus::Running);
        assert_eq!(adapter.steered_calls().len(), 1);

        let updated_item = BotItemDb::get_by_id(&pool, &item.id)
            .await
            .expect("fetch item")
            .expect("item exists");
        assert_eq!(updated_item.status, BotItemStatus::Working);
    }
}
