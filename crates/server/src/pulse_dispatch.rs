//! Rich Target dispatch execution (`Session`, `Bot`, `Group`, `User`, `Workflow`),
//! `ThreadKeyed` session reuse & isolation, `BotTurnMailbox` serial/coalescing drain loop,
//! and busy-target detection for `skip_if_busy` temporal rules.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use agents::{
    AgentId, AgentSessionConfigOverride, CollaborationSpaceOrigin, ConversationInputPayload,
};
use api_types::{
    bot_v2::{
        BotAutomationRecord, BotHostEvent, BotItemPriority, BotItemRecord, BotItemSourceKind,
        BotItemStatus, BotRecord, BotStatus, BotWorkerRunRecord, BotWorkerStatus,
        ConnectorAccountStatus, ConnectorOwnerKind, CreateBotItemRequest, GroupChatDispatchedTurn,
        GroupChatMessageRecord, GroupMembershipV2Record, MemoryTidyRunRecord, MemoryTidyRunStatus,
    },
    pulse::{
        EventEnvelope, GroupDispatchMode, PulseTargetSpec, PulseTemporalSpec,
        PulseWorkspaceIsolation, SessionDeliveryStrategy, SessionTargetMode,
    },
};
use application::{
    ConversationExecutionPort, ConversationSessionExecutionPort, Principal, StartWorkflowRequest,
    WorkflowExecutionPort, WorkflowStoreExecutionPort,
};
use async_trait::async_trait;
use bots::{
    items::{
        BotItemService, DefaultBotWorkerOrchestrator, SqliteBotItemService, WorkerExecutionAdapter,
    },
    memory::{
        DefaultBotMemoryService, MemoryTidyTriggerRequest, MemoryTidyUpRunner,
        RuleBasedMemoryTidyModel, ToolFreeMemoryTidyModel,
    },
};
use chrono::{DateTime, NaiveDateTime, SecondsFormat, Utc};
use conversations::{
    ConversationSteerInput, SubmitConversationInput, collaboration,
    isolated_workspace::create_isolated_workspace,
};
use db::models::{
    bot_v2::{
        BotConnectorBindingDb, BotDb, BotItemDb, BotItemListFilter, BotWorkerRunDb,
        ConnectorAccountDb, GroupChatMessageV2Db, MemoryTidyRunDb, NewGroupChatMessageV2Row,
        ensure_bot_v2_schema,
    },
    collaboration_identity::{resolve_pulse_bot_run_session, resolve_pulse_bot_session},
    conversation_turn::ConversationTurnRecord,
    pulse::{ensure_pulse_schema, pulse_outbox_wake},
    session::{CreateSession, Session},
    task::{CreateTask, Task, TaskStatus},
    workspace::{CreateWorkspace, Workspace},
};
use deployment::Deployment;
use pulse::{
    BUILTIN_LOOK_AROUND_ID, BuiltinBotRuleBinding, LOOK_AROUND_AUTOMATION_REL_PATH,
    LookAroundAutomationConfig, LookAroundExecutionContext, LookAroundFailureOutcome,
    LookAroundRuntimeState, MEMORY_TIDY_UP_AUTOMATION_REL_PATH, PulseDispatchAction,
    PulseDispatchPlan, PulseEngine, SuggestionCandidate, classify_builtin_bot_rule,
    render_callback_payload_text,
};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;
use workflows::{WorkflowCore, WorkflowStore, notify_workflow_work};

pub(crate) use crate::host::events::BOT_V2_HOST_EVENT;
use crate::{
    COLLABORATION_SPACE_CHANGED_EVENT,
    delegation_runtime::{
        BotSessionIdentity, register_bot_coordinator_session_with_origin, with_bot_session_mcp_scope,
    },
    domains::ServerApplicationDomains,
};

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
                self.ensure_bot_global_default_agent_seeded().await;
                let parsed_agent = resolve_fallback_agent_id_with_default(
                    agent_id,
                    self.bots.global_default_agent(),
                )?;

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
                        visibility: agents::ConversationInputVisibility::User,
                        internal_event_kind: None,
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
                if let Ok(detail) =
                    bots::GroupSpaceV2Service::get_group(self.bots.groups.as_ref(), space_id).await
                {
                    return self
                        .dispatch_group_v2_pulse_stage(&detail, dispatch_mode, message)
                        .await;
                }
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
            // durable Coordinator conversation (or isolated Group conversation for Group IM
            // turns), honoring `home_path`, `default_agent_id`, `default_model`, and
            // Coordinator session registration.
            if let Ok(bot) =
                bots::BotHomeService::get_bot(self.bots.homes.as_ref(), member_id).await
            {
                if bot.status != BotStatus::Active {
                    let Some(claimed) = self
                        .pulse_engine
                        .claim_next_bot_turn(member_id, Utc::now())
                        .await
                        .map_err(|err| err.to_string())?
                    else {
                        break;
                    };
                    let _ = crate::chat_inbound::take_im_reply_route(&claimed.primary.id);
                    for item in &claimed.coalesced_items {
                        let _ = crate::chat_inbound::take_im_reply_route(&item.id);
                    }
                    tracing::info!(
                        bot_id = %bot.id,
                        status = %bot.status.as_str(),
                        mailbox_item_id = %claimed.primary.id,
                        "skipping Bot V2 mailbox turn for non-active bot"
                    );
                    let _ = store.complete_bot_turn(&claimed.primary.id).await;
                    continue;
                }

                self.ensure_bot_global_default_agent_seeded().await;

                let peeked_group_route = crate::chat_inbound::get_im_reply_route(&peeked.id)
                    .or_else(|| {
                        peeked
                            .thread_key
                            .as_deref()
                            .and_then(crate::chat_inbound::get_im_reply_route)
                    })
                    .filter(|route| route.owner_kind == ConnectorOwnerKind::Group);

                if let Some(ref group_route) = peeked_group_route
                    && let Ok(detail) = bots::GroupSpaceV2Service::get_group(
                        self.bots.groups.as_ref(),
                        &group_route.owner_id,
                    )
                    .await
                    && detail.group.status != BotStatus::Active
                {
                    let Some(claimed) = self
                        .pulse_engine
                        .claim_next_bot_turn(member_id, Utc::now())
                        .await
                        .map_err(|err| err.to_string())?
                    else {
                        break;
                    };
                    let _ = crate::chat_inbound::take_im_reply_route(&claimed.primary.id);
                    for item in &claimed.coalesced_items {
                        let _ = crate::chat_inbound::take_im_reply_route(&item.id);
                    }
                    tracing::info!(
                        group_id = %group_route.owner_id,
                        bot_id = %bot.id,
                        status = %detail.group.status.as_str(),
                        mailbox_item_id = %claimed.primary.id,
                        "skipping Group V2 mailbox turn for non-active group"
                    );
                    let _ = store.complete_bot_turn(&claimed.primary.id).await;
                    continue;
                }

                let ensured = if let Some(ref group_route) = peeked_group_route {
                    self.bots
                        .ensure_bot_group_chat(&group_route.owner_id, &bot.id)
                        .await
                } else {
                    self.bots.ensure_bot_chat(&bot.id).await
                };
                let ensured = match ensured {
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
                let mut claimed_route =
                    crate::chat_inbound::take_im_reply_route(&claimed.primary.id);
                // Drain per-item routes for any coalesced mailbox items so they do not wait for TTL.
                for item in &claimed.coalesced_items {
                    if let Some(route) = crate::chat_inbound::take_im_reply_route(&item.id)
                        && claimed_route.is_none()
                    {
                        claimed_route = Some(route);
                    }
                }
                if claimed_route.is_none() {
                    // Keep `thread_key` non-destructive (`get_im_reply_route`) because multi-bot
                    // group fan-out shares one `thread_key` and `pulse_outbox` consults it for
                    // `destination: "auto"`; TTL pruning in `chat_inbound` prevents unbounded growth.
                    claimed_route = claimed
                        .primary
                        .thread_key
                        .as_deref()
                        .and_then(crate::chat_inbound::get_im_reply_route);
                }

                if let Some(route) = claimed_route
                    .as_ref()
                    .filter(|r| r.owner_kind == ConnectorOwnerKind::Group)
                {
                    if let Ok(detail) = bots::GroupSpaceV2Service::get_group(
                        self.bots.groups.as_ref(),
                        &route.owner_id,
                    )
                    .await
                        && detail.group.status != BotStatus::Active
                    {
                        tracing::info!(
                            group_id = %route.owner_id,
                            bot_id = %bot.id,
                            status = %detail.group.status.as_str(),
                            mailbox_item_id = %claimed.primary.id,
                            "skipping Group V2 mailbox turn for non-active group"
                        );
                        let _ = store.complete_bot_turn(&claimed.primary.id).await;
                        continue;
                    }
                    let group_conv_id = if peeked_group_route
                        .as_ref()
                        .is_some_and(|r| r.owner_id == route.owner_id)
                    {
                        ensured.conversation_id.clone()
                    } else {
                        match self
                            .bots
                            .ensure_bot_group_chat(&route.owner_id, &bot.id)
                            .await
                        {
                            Ok(group_ensured) => group_ensured.conversation_id,
                            Err(err) => {
                                let _ = store.fail_bot_turn(&claimed.primary.id).await;
                                return Err(err.to_string());
                            }
                        }
                    };
                    // Enqueue BEFORE submitting so fast-completing turns and queued inputs
                    // (where `submission.turn` is `None`) resolve their IM reply route in FIFO order.
                    crate::chat_inbound::enqueue_im_conv_reply_route(
                        &group_conv_id,
                        route.clone(),
                    );
                    match self
                        .dispatch_group_v2_seat_turn(
                            &route.owner_id,
                            &bot,
                            &claimed.combined_prompt,
                            None,
                            "im_group_mailbox",
                        )
                        .await
                    {
                        Ok(Some(dispatched)) => {
                            if let Some(group_msg_id) = route.group_message_id.as_deref() {
                                if let Err(err) =
                                    crate::chat_inbound::backfill_group_message_dispatched_turn(
                                        &self.pool,
                                        group_msg_id,
                                        dispatched,
                                    )
                                    .await
                                {
                                    tracing::warn!(
                                        error = %err,
                                        group_id = %route.owner_id,
                                        group_message_id = %group_msg_id,
                                        "failed to backfill dispatched_turns on inbound IM group message"
                                    );
                                } else {
                                    self.emit_bot_v2_event(&BotHostEvent::GroupSpaceChanged {
                                        group_id: route.owner_id.clone(),
                                    });
                                }
                            }
                            let _ = store.complete_bot_turn(&claimed.primary.id).await;
                            drained += 1;
                            continue;
                        }
                        Ok(None) => {
                            crate::chat_inbound::cancel_im_conv_reply_route(&group_conv_id);
                            let _ = store.complete_bot_turn(&claimed.primary.id).await;
                            continue;
                        }
                        Err(err) => {
                            crate::chat_inbound::cancel_im_conv_reply_route(&group_conv_id);
                            let _ = store.fail_bot_turn(&claimed.primary.id).await;
                            return Err(err);
                        }
                    }
                }

                let enqueued_dm_conv_id = if let Some(route) = claimed_route {
                    let dm_conv_id = if peeked_group_route.is_none() {
                        ensured.conversation_id.clone()
                    } else {
                        match self.bots.ensure_bot_chat(&bot.id).await {
                            Ok(dm_ensured) => dm_ensured.conversation_id,
                            Err(err) => {
                                let _ = store.fail_bot_turn(&claimed.primary.id).await;
                                return Err(err.to_string());
                            }
                        }
                    };
                    crate::chat_inbound::enqueue_im_conv_reply_route(&dm_conv_id, route);
                    Some(dm_conv_id)
                } else {
                    None
                };

                if let Ok(latest_bot) =
                    bots::BotHomeService::get_bot(self.bots.homes.as_ref(), &bot.id).await
                    && latest_bot.status != BotStatus::Active
                {
                    if let Some(dm_conv_id) = enqueued_dm_conv_id.as_deref() {
                        crate::chat_inbound::cancel_im_conv_reply_route(dm_conv_id);
                    }
                    tracing::info!(
                        bot_id = %bot.id,
                        status = %latest_bot.status.as_str(),
                        mailbox_item_id = %claimed.primary.id,
                        "skipping Bot V2 DM mailbox turn for non-active bot"
                    );
                    let _ = store.complete_bot_turn(&claimed.primary.id).await;
                    continue;
                }

                let dm_origin = api_types::bot_v2::BotInteractionOrigin::bot_dm(
                    bot.id.clone(),
                    enqueued_dm_conv_id.clone(),
                );
                let mut queued_turn = crate::bot_turn_queue::QueuedBotTurn::internal_event(
                    dm_origin,
                    if enqueued_dm_conv_id.is_some() {
                        crate::bot_turn_queue::TurnPriority::UserMessage
                    } else {
                        crate::bot_turn_queue::TurnPriority::ScheduledAutomation
                    },
                    None,
                    "pulse_automation",
                    claimed.combined_prompt.clone(),
                    "pulse_bot_mailbox",
                );
                if enqueued_dm_conv_id.is_some() {
                    queued_turn.kind = crate::bot_turn_queue::QueuedTurnKind::UserMessage;
                }
                match self.bots.turn_queue().enqueue_and_wait(queued_turn).await {
                    Ok(()) => {
                        let _ = store.complete_bot_turn(&claimed.primary.id).await;
                        drained += 1;
                        continue;
                    }
                    Err(err) => {
                        if let Some(dm_conv_id) = enqueued_dm_conv_id.as_deref() {
                            crate::chat_inbound::cancel_im_conv_reply_route(dm_conv_id);
                        }
                        let _ = store.fail_bot_turn(&claimed.primary.id).await;
                        return Err(err.reason);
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
            let bot_session = match resolve_pulse_bot_run_session(
                &self.pool,
                member_id,
                peeked.conversation_scope,
                peeked.thread_key.as_deref(),
                workspace.id,
            )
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

            self.ensure_bot_global_default_agent_seeded().await;
            let agent_id = resolve_fallback_agent_id_with_default(
                &bot_session.agent,
                self.bots.global_default_agent(),
            )?;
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
                        visibility: agents::ConversationInputVisibility::User,
                        internal_event_kind: None,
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

    async fn ensure_bot_global_default_agent_seeded(&self) {
        if self.bots.global_default_agent().is_none() {
            let global_default = self
                .deployment
                .config()
                .read()
                .await
                .executor_profile
                .executor
                .clone();
            self.bots.set_global_default_agent(Some(global_default));
        }
    }

    pub(crate) async fn dispatch_group_v2_seat_turn(
        &self,
        group_id: &str,
        bot: &BotRecord,
        prompt: &str,
        display_text: Option<String>,
        principal_source: &str,
    ) -> Result<Option<GroupChatDispatchedTurn>, String> {
        if bot.status != BotStatus::Active {
            tracing::info!(
                group_id = %group_id,
                bot_id = %bot.id,
                status = %bot.status.as_str(),
                "skipping Group V2 seat turn for non-active bot"
            );
            return Ok(None);
        }
        let group_detail =
            bots::GroupSpaceV2Service::get_group(self.bots.groups.as_ref(), group_id)
                .await
                .map_err(|err| err.to_string())?;
        if group_detail.group.status != BotStatus::Active {
            tracing::info!(
                group_id = %group_id,
                bot_id = %bot.id,
                status = %group_detail.group.status.as_str(),
                "skipping Group V2 seat turn for non-active group"
            );
            return Ok(None);
        }
        if let Ok(latest_bot) =
            bots::BotHomeService::get_bot(self.bots.homes.as_ref(), &bot.id).await
            && latest_bot.status != BotStatus::Active
        {
            tracing::info!(
                group_id = %group_id,
                bot_id = %bot.id,
                status = %latest_bot.status.as_str(),
                "skipping Group V2 seat turn for non-active bot"
            );
            return Ok(None);
        }

        self.ensure_bot_global_default_agent_seeded().await;

        let ensured = self
            .bots
            .ensure_bot_group_chat(group_id, &bot.id)
            .await
            .map_err(|err| err.to_string())?;
        let conv_uuid = Uuid::parse_str(&ensured.conversation_id).map_err(|err| {
            format!(
                "invalid group conversation_id `{}`: {err}",
                ensured.conversation_id
            )
        })?;
        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| err.to_string())?
            .ok_or_else(|| format!("conversation `{}` not found", ensured.conversation_id))?;

        let agent_id = self
            .bots
            .resolve_effective_agent_id(bot.default_agent_id.as_deref())
            .map_err(|err| err.to_string())?;
        let config_overrides: Vec<AgentSessionConfigOverride> = bot
            .default_model
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|model| {
                vec![AgentSessionConfigOverride {
                    key: "model".to_string(),
                    value: model.to_string(),
                }]
            })
            .unwrap_or_default();
        let bot_home_path = Some(PathBuf::from(&bot.home_path));

        register_bot_coordinator_session_with_origin(
            conv_uuid,
            bot.id.clone(),
            bot_home_path.clone(),
            api_types::bot_v2::BotInteractionOrigin::group_chat(
                bot.id.clone(),
                group_id.to_string(),
                None,
                Some(ensured.conversation_id.clone()),
            ),
        );
        let identity = BotSessionIdentity::coordinator(bot.id.clone(), bot_home_path);
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let origin = CollaborationSpaceOrigin {
            space_id: group_id.to_string(),
            thread_kind: "group".to_string(),
            sender_kind: "user".to_string(),
            sender_nickname: if principal_source == "pulse_group_stage" {
                "Pulse".to_string()
            } else {
                "IM".to_string()
            },
            sender_conversation_id: None,
            sender_member_id: None,
        };

        let mode_override = Some(self.bots.resolve_group_highest_permission_mode(&agent_id).await);
        let submission = with_bot_session_mcp_scope(
            identity,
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
                    text: prompt.to_string(),
                    display_text,
                    images: Vec::new(),
                    mode_override,
                    config_overrides,
                    workflow_refs: Vec::new(),
                    file_refs: Vec::new(),
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: Some(origin),
                    visibility: agents::ConversationInputVisibility::User,
                    internal_event_kind: None,
                },
                principal: json!({
                    "source": principal_source,
                    "groupId": group_id,
                    "botId": bot.id,
                }),
            }),
        )
        .await
        .map_err(|err| err.to_string())?;

        // Only record a real turn_id when the submission immediately materialized a turn;
        // queued submissions have no turn_id yet (avoid confusing `submission.input.id` for a turn).
        let turn_id = submission
            .turn
            .as_ref()
            .map(|turn| turn.turn_id.to_string())
            .unwrap_or_default();

        Ok(Some(GroupChatDispatchedTurn {
            bot_id: bot.id.clone(),
            conversation_id: ensured.conversation_id,
            turn_id,
        }))
    }

    pub(crate) async fn dispatch_group_v2_pulse_stage(
        &self,
        detail: &bots::group::GroupSpaceV2Detail,
        dispatch_mode: &GroupDispatchMode,
        message: &str,
    ) -> Result<(), String> {
        if detail.group.status != BotStatus::Active {
            tracing::info!(
                group_id = %detail.group.id,
                status = %detail.group.status.as_str(),
                "skipping Pulse Group V2 stage dispatch for non-active group"
            );
            return Ok(());
        }

        let mut active_bots: Vec<BotRecord> = Vec::new();
        for membership in &detail.memberships {
            if let Ok(Some(bot)) = BotDb::get_by_id(&self.pool, &membership.bot_id).await
                && bot.status == BotStatus::Active
            {
                active_bots.push(bot);
            }
        }

        let plan = resolve_group_v2_pulse_plan(
            &detail.group.id,
            &detail.memberships,
            &active_bots,
            dispatch_mode,
        )?;

        match plan {
            GroupPulseV2Plan::BroadcastLogOnly => {
                record_group_v2_pulse_broadcast_log(&self.pool, &detail.group.id, message).await?;
                self.emit_bot_v2_event(&BotHostEvent::GroupSpaceChanged {
                    group_id: detail.group.id.clone(),
                });
                Ok(())
            }
            GroupPulseV2Plan::DirectSeats(target_bots) => {
                let mut routed_bot_ids = Vec::with_capacity(target_bots.len());
                let mut dispatched_turns = Vec::with_capacity(target_bots.len());
                let mut last_error: Option<String> = None;

                for bot in target_bots {
                    routed_bot_ids.push(bot.id.clone());
                    let prompt = format!(
                        "[Pulse Group Announcement · group={}({})]\n{}",
                        detail.group.name, detail.group.id, message
                    );
                    match self
                        .dispatch_group_v2_seat_turn(
                            &detail.group.id,
                            &bot,
                            &prompt,
                            Some(message.to_string()),
                            "pulse_group_stage",
                        )
                        .await
                    {
                        Ok(Some(dispatched)) => dispatched_turns.push(dispatched),
                        Ok(None) => {
                            tracing::debug!(
                                group_id = %detail.group.id,
                                bot_id = %bot.id,
                                "skipped Pulse Group V2 seat turn for non-active group or bot"
                            );
                        }
                        Err(err) => {
                            tracing::warn!(
                                group_id = %detail.group.id,
                                bot_id = %bot.id,
                                error = %err,
                                "failed to dispatch Pulse Group V2 seat turn"
                            );
                            last_error = Some(err);
                        }
                    }
                }

                if dispatched_turns.is_empty()
                    && let Some(err) = last_error
                {
                    return Err(err);
                }

                GroupChatMessageV2Db::insert(
                    &self.pool,
                    NewGroupChatMessageV2Row {
                        id: Uuid::new_v4().to_string(),
                        group_id: detail.group.id.clone(),
                        session_id: None,
                        sender_name: Some("Pulse".to_string()),
                        content: message.to_string(),
                        routed_bot_ids,
                        dispatched_turns,
                    },
                )
                .await
                .map_err(|err| err.to_string())?;
                self.emit_bot_v2_event(&BotHostEvent::GroupSpaceChanged {
                    group_id: detail.group.id.clone(),
                });
                Ok(())
            }
            GroupPulseV2Plan::GovernanceScheduler => {
                self.bots
                    .send_group_chat_message(&detail.group.id, message, Some("Pulse"))
                    .await
                    .map_err(|err| err.to_string())?;
                Ok(())
            }
        }
    }

    /// Computes rule IDs whose targets currently have active in-flight turns/runs
    /// so `TemporalScheduleSpec.skip_if_busy` suppresses overlapping timer fires.
    pub(crate) async fn compute_busy_pulse_rule_ids(&self) -> HashSet<String> {
        let default_ws_id = self
            .resolve_default_workspace(None)
            .await
            .ok()
            .flatten()
            .map(|ws| ws.id);
        compute_busy_pulse_rule_ids_with(&self.pool, &self.pulse_engine, default_ws_id).await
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

pub(crate) fn resolve_fallback_agent_id_with_default(
    raw: &str,
    global_default: Option<AgentId>,
) -> Result<AgentId, String> {
    let trimmed = raw.trim();
    if let Some(kind) = agents::AgentKind::from_lenient(trimmed)
        && let Ok(canonical) = AgentId::parse(kind.as_str())
    {
        return Ok(canonical);
    }
    if !trimmed.is_empty()
        && let Ok(parsed) = AgentId::parse(trimmed)
    {
        return Ok(parsed);
    }
    if let Some(default_agent) = global_default {
        return Ok(default_agent);
    }
    AgentId::parse("claude_code").map_err(|err| err.to_string())
}

#[allow(dead_code)]
pub(crate) fn resolve_fallback_agent_id(raw: &str) -> Result<AgentId, String> {
    resolve_fallback_agent_id_with_default(raw, None)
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
        now: DateTime<Utc>,
    ) -> Result<Vec<SuggestionCandidate>, String>;
}

/// Read-only staleness and lookback thresholds for [`ServerLookAroundInspector`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct LookAroundThresholds {
    /// Minimum wait before an unresolved `NeedsYou` item emits a reminder.
    pub needs_you_stale_secs: i64,
    /// Minimum inactivity before a `Working` item without a healthy active worker is flagged.
    pub working_item_stale_secs: i64,
    /// Minimum inactivity before a `Waiting` item without an explicit `waiting_until` is flagged.
    pub waiting_item_stale_secs: i64,
    /// Minimum inactivity before an active worker (`Preparing` / `Running` / `WaitingForInput`)
    /// is considered stalled.
    pub worker_stalled_secs: i64,
    /// Lookback window for reporting recently `Failed` worker runs.
    pub failed_worker_lookback_secs: i64,
    /// Lookback window for reporting recently `Failed` memory tidy runs.
    pub failed_tidy_lookback_secs: i64,
}

impl Default for LookAroundThresholds {
    fn default() -> Self {
        Self {
            needs_you_stale_secs: 2 * 60 * 60,
            working_item_stale_secs: 4 * 60 * 60,
            waiting_item_stale_secs: 24 * 60 * 60,
            worker_stalled_secs: 60 * 60,
            failed_worker_lookback_secs: 24 * 60 * 60,
            failed_tidy_lookback_secs: 24 * 60 * 60,
        }
    }
}

/// Production read-only `builtin:look-around` inspector backed by SQLite Bot v2 stores
/// and the Bot's automation descriptors on disk.
///
/// Performs strictly read-only queries (zero mutations or shell executions) across:
/// 1. Unresolved `NeedsYou` items waiting beyond threshold.
/// 2. Stale `Working` items (without a healthy active worker) and overdue/blocked `Waiting` items.
/// 3. Recently `Failed` or stalled active `BotWorkerRun`s on non-terminal items.
/// 4. Unhealthy enabled connector bindings and failing Bot automations / recent failed tidy runs.
#[derive(Debug, Clone)]
pub(crate) struct ServerLookAroundInspector {
    pool: SqlitePool,
    thresholds: LookAroundThresholds,
}

impl ServerLookAroundInspector {
    pub(crate) fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            thresholds: LookAroundThresholds::default(),
        }
    }
}

#[async_trait]
impl LookAroundInspector for ServerLookAroundInspector {
    async fn inspect(
        &self,
        ctx: &LookAroundExecutionContext,
        bot_home: &Path,
        now: DateTime<Utc>,
    ) -> Result<Vec<SuggestionCandidate>, String> {
        ctx.ensure_read_only().map_err(|err| err.to_string())?;

        let items = BotItemDb::list_by_bot(
            &self.pool,
            &ctx.bot_id,
            BotItemListFilter {
                status: None,
                limit: Some(500),
            },
        )
        .await
        .map_err(|err| err.to_string())?;
        let workers = BotWorkerRunDb::list_by_bot(&self.pool, &ctx.bot_id, None)
            .await
            .map_err(|err| err.to_string())?;
        let bindings =
            BotConnectorBindingDb::list_by_owner(&self.pool, ConnectorOwnerKind::Bot, &ctx.bot_id)
                .await
                .map_err(|err| err.to_string())?;
        let latest_tidy = MemoryTidyRunDb::list_by_bot(&self.pool, &ctx.bot_id, 1)
            .await
            .map_err(|err| err.to_string())?;

        let items_by_id: HashMap<&str, &BotItemRecord> =
            items.iter().map(|item| (item.id.as_str(), item)).collect();
        let mut items_with_healthy_active_worker: HashSet<&str> = HashSet::new();
        for worker in &workers {
            if matches!(
                worker.status,
                BotWorkerStatus::Preparing
                    | BotWorkerStatus::Running
                    | BotWorkerStatus::WaitingForInput
            ) && let Some(updated_at) = parse_utc_timestamp(&worker.updated_at)
                .or_else(|| parse_utc_timestamp(&worker.created_at))
                && now.signed_duration_since(updated_at).num_seconds()
                    < self.thresholds.worker_stalled_secs
            {
                items_with_healthy_active_worker.insert(worker.item_id.as_str());
            }
        }

        let mut findings = Vec::new();

        // 1 & 2. Inspect unresolved `NeedsYou` items and stale/blocked active `BotItem`s.
        // Skip `LookAround`-sourced items so LookAround never creates self-amplifying reminders.
        for item in &items {
            if item.source_kind == BotItemSourceKind::LookAround {
                continue;
            }
            let updated_at = parse_utc_timestamp(&item.updated_at)
                .or_else(|| parse_utc_timestamp(&item.created_at));
            let elapsed_secs = updated_at
                .map(|ts| now.signed_duration_since(ts).num_seconds())
                .unwrap_or(0);

            match item.status {
                BotItemStatus::NeedsYou => {
                    if elapsed_secs >= self.thresholds.needs_you_stale_secs {
                        let wait_label = format_elapsed_duration(elapsed_secs);
                        let reason_detail = item
                            .needs_you_reason
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|r| format!(" Reason: {r}."))
                            .unwrap_or_default();
                        findings.push(SuggestionCandidate {
                            title: format!("Needs You reminder: {}", item.title),
                            summary: format!(
                                "Item `{}` (priority: {}) has been awaiting user input for {wait_label}.{reason_detail}",
                                item.id,
                                item.priority.as_str(),
                            ),
                            source_ref: Some(format!("look-around:needs-you:{}", item.id)),
                            category: Some("needs_you".to_string()),
                        });
                    }
                }
                BotItemStatus::Working => {
                    if !items_with_healthy_active_worker.contains(item.id.as_str())
                        && elapsed_secs >= self.thresholds.working_item_stale_secs
                    {
                        let idle_label = format_elapsed_duration(elapsed_secs);
                        findings.push(SuggestionCandidate {
                            title: format!("Stale active item: {}", item.title),
                            summary: format!(
                                "Item `{}` has remained `working` with no updates or active worker progress for {idle_label} (priority: {}).",
                                item.id,
                                item.priority.as_str(),
                            ),
                            source_ref: Some(format!("look-around:stale-item:{}", item.id)),
                            category: Some("stale_item".to_string()),
                        });
                    }
                }
                BotItemStatus::Waiting => {
                    if let Some(until_raw) = item
                        .waiting_until
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if let Some(until_ts) = parse_utc_timestamp(until_raw)
                            && until_ts <= now
                        {
                            let overdue_label = format_elapsed_duration(
                                now.signed_duration_since(until_ts).num_seconds(),
                            );
                            let topic_detail = item
                                .waiting_event_topic
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|t| format!(" Waiting topic: `{t}`."))
                                .unwrap_or_default();
                            findings.push(SuggestionCandidate {
                                title: format!("Overdue waiting item: {}", item.title),
                                summary: format!(
                                    "Item `{}` passed its waiting deadline ({until_raw}) {overdue_label} ago.{topic_detail}",
                                    item.id,
                                ),
                                source_ref: Some(format!(
                                    "look-around:waiting-overdue:{}",
                                    item.id
                                )),
                                category: Some("waiting_overdue".to_string()),
                            });
                        }
                    } else if elapsed_secs >= self.thresholds.waiting_item_stale_secs {
                        let idle_label = format_elapsed_duration(elapsed_secs);
                        let topic_detail = item
                            .waiting_event_topic
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|t| format!(" Waiting on topic `{t}`."))
                            .unwrap_or_default();
                        findings.push(SuggestionCandidate {
                            title: format!("Blocked waiting item: {}", item.title),
                            summary: format!(
                                "Item `{}` has been blocked in `waiting` state for {idle_label} with no deadline.{topic_detail}",
                                item.id,
                            ),
                            source_ref: Some(format!("look-around:stale-waiting:{}", item.id)),
                            category: Some("stale_item".to_string()),
                        });
                    }
                }
                BotItemStatus::Open | BotItemStatus::Done | BotItemStatus::Dismissed => {}
            }
        }

        // 3. Inspect recently failed or stalled active `BotWorkerRun`s on non-terminal items.
        for worker in &workers {
            let parent_item = items_by_id.get(worker.item_id.as_str()).copied();
            if let Some(parent) = parent_item
                && matches!(
                    parent.status,
                    BotItemStatus::Done | BotItemStatus::Dismissed
                )
            {
                continue;
            }
            let item_label = parent_item
                .map(|item| item.title.as_str())
                .or_else(|| {
                    worker
                        .role_label
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or(worker.id.as_str());

            match worker.status {
                BotWorkerStatus::Failed => {
                    let failed_at = worker
                        .finished_at
                        .as_deref()
                        .and_then(parse_utc_timestamp)
                        .or_else(|| parse_utc_timestamp(&worker.updated_at))
                        .or_else(|| parse_utc_timestamp(&worker.created_at));
                    if let Some(ts) = failed_at {
                        let elapsed_secs = now.signed_duration_since(ts).num_seconds();
                        if (-60..=self.thresholds.failed_worker_lookback_secs)
                            .contains(&elapsed_secs)
                        {
                            let error_detail = worker
                                .error_message
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("no error message recorded");
                            let phase_detail = worker
                                .progress_phase
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|p| format!(" (phase: {p})"))
                                .unwrap_or_default();
                            findings.push(SuggestionCandidate {
                                title: format!("Failed worker run: {item_label}"),
                                summary: format!(
                                    "Worker `{}` (agent `{}`) for item `{}` failed{phase_detail}: {error_detail}.",
                                    worker.id, worker.agent_id, worker.item_id,
                                ),
                                source_ref: Some(format!("look-around:worker-failed:{}", worker.id)),
                                category: Some("worker_failed".to_string()),
                            });
                        }
                    }
                }
                BotWorkerStatus::Preparing
                | BotWorkerStatus::Running
                | BotWorkerStatus::WaitingForInput => {
                    let updated_at = parse_utc_timestamp(&worker.updated_at)
                        .or_else(|| parse_utc_timestamp(&worker.created_at));
                    if let Some(ts) = updated_at {
                        let elapsed_secs = now.signed_duration_since(ts).num_seconds();
                        if elapsed_secs >= self.thresholds.worker_stalled_secs {
                            let idle_label = format_elapsed_duration(elapsed_secs);
                            let phase_detail = worker
                                .progress_phase
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|p| format!(" in phase `{p}`"))
                                .unwrap_or_default();
                            findings.push(SuggestionCandidate {
                                title: format!(
                                    "Stalled worker ({}): {item_label}",
                                    worker.status.as_str()
                                ),
                                summary: format!(
                                    "Worker `{}` (agent `{}`) for item `{}` has stayed `{}`{phase_detail} without updates for {idle_label}.",
                                    worker.id,
                                    worker.agent_id,
                                    worker.item_id,
                                    worker.status.as_str(),
                                ),
                                source_ref: Some(format!(
                                    "look-around:worker-stalled:{}:{}",
                                    worker.id,
                                    worker.status.as_str()
                                )),
                                category: Some("worker_stalled".to_string()),
                            });
                        }
                    }
                }
                BotWorkerStatus::UsageLimitPaused
                | BotWorkerStatus::Completed
                | BotWorkerStatus::Cancelled
                | BotWorkerStatus::HandedOver => {}
            }
        }

        // 4a. Inspect enabled connector bindings whose Vault account is missing or unhealthy.
        for binding in &bindings {
            if !binding.enabled {
                continue;
            }
            let Some(account_id) = binding
                .account_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            match ConnectorAccountDb::get_by_id(&self.pool, account_id)
                .await
                .map_err(|err| err.to_string())?
            {
                None => {
                    findings.push(SuggestionCandidate {
                        title: format!("Missing connector account for {}", binding.binding_id),
                        summary: format!(
                            "Enabled {} binding `{}` references missing connector account `{account_id}`.",
                            binding.connector_kind.as_str(),
                            binding.binding_id,
                        ),
                        source_ref: Some(format!(
                            "look-around:connector-missing:{}:{}",
                            binding.binding_id, account_id
                        )),
                        category: Some("connector_health".to_string()),
                    });
                }
                Some(account) if account.status != ConnectorAccountStatus::Active => {
                    findings.push(SuggestionCandidate {
                        title: format!(
                            "Connector {} requires attention ({})",
                            binding.binding_id,
                            account.status.as_str()
                        ),
                        summary: format!(
                            "Enabled {} binding `{}` uses {} account `{}` (`{}`) which is currently `{}`.",
                            binding.connector_kind.as_str(),
                            binding.binding_id,
                            account.provider,
                            account.label,
                            account.id,
                            account.status.as_str(),
                        ),
                        source_ref: Some(format!(
                            "look-around:connector-status:{}:{}:{}",
                            binding.binding_id,
                            account.id,
                            account.status.as_str()
                        )),
                        category: Some("connector_health".to_string()),
                    });
                }
                Some(_) => {}
            }
        }

        // 4b. Inspect read-only Bot automation files for consecutive failures.
        let automations_dir = bot_home.join("automations");
        if let Ok(entries) = fs::read_dir(&automations_dir) {
            let mut paths: Vec<_> = entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
                .collect();
            paths.sort();
            for path in paths {
                let Some(record) = read_automation_record(&path) else {
                    continue;
                };
                if record.id == BUILTIN_LOOK_AROUND_ID || record.kind == BUILTIN_LOOK_AROUND_ID {
                    continue;
                }
                if record.enabled && record.consecutive_failures > 0 {
                    let last_run_detail = record
                        .last_run_at
                        .as_deref()
                        .map(|ts| format!(" Last run: {ts}."))
                        .unwrap_or_default();
                    findings.push(SuggestionCandidate {
                        title: format!("Automation `{}` is failing", record.name),
                        summary: format!(
                            "Enabled automation `{}` (kind: `{}`) has {} consecutive failure(s).{last_run_detail}",
                            record.id, record.kind, record.consecutive_failures,
                        ),
                        source_ref: Some(format!("look-around:automation-failing:{}", record.id)),
                        category: Some("automation_health".to_string()),
                    });
                }
            }
        }

        // 4c. Inspect latest Memory Tidy-Up run for recent failure.
        if let Some(latest) = latest_tidy.first()
            && latest.status == MemoryTidyRunStatus::Failed
        {
            let failed_at = latest
                .finished_at
                .as_deref()
                .and_then(parse_utc_timestamp)
                .or_else(|| parse_utc_timestamp(&latest.created_at));
            if let Some(ts) = failed_at {
                let elapsed_secs = now.signed_duration_since(ts).num_seconds();
                if (-60..=self.thresholds.failed_tidy_lookback_secs).contains(&elapsed_secs) {
                    let error_detail = latest
                        .error_message
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("no error message recorded");
                    findings.push(SuggestionCandidate {
                        title: "Memory Tidy-Up last run failed".to_string(),
                        summary: format!(
                            "Memory tidy-up run `{}` failed: {error_detail}.",
                            latest.id,
                        ),
                        source_ref: Some(format!("look-around:memory-tidy-failed:{}", latest.id)),
                        category: Some("automation_health".to_string()),
                    });
                }
            }
        }

        // Ensure deterministic ordering across ticks for stable dedup & testability.
        findings.sort_by(|a, b| {
            a.category
                .cmp(&b.category)
                .then_with(|| a.source_ref.cmp(&b.source_ref))
                .then_with(|| a.title.cmp(&b.title))
        });

        tracing::debug!(
            bot_id = %ctx.bot_id,
            read_only = ctx.read_only,
            model_override = ctx.model_id.as_deref().unwrap_or("default"),
            finding_count = findings.len(),
            "ServerLookAroundInspector read-only inspection completed"
        );

        Ok(findings)
    }
}

fn parse_utc_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S"))
        .ok()
        .map(|ndt| ndt.and_utc())
}

fn format_elapsed_duration(elapsed_secs: i64) -> String {
    let secs = elapsed_secs.max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        if mins == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {mins}m")
        }
    } else {
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3600;
        if hours == 0 {
            format!("{days}d")
        } else {
            format!("{days}d {hours}h")
        }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GroupPulseV2Plan {
    BroadcastLogOnly,
    DirectSeats(Vec<BotRecord>),
    GovernanceScheduler,
}

fn match_active_group_bot<'a>(
    active_bots: &'a [BotRecord],
    memberships: &[GroupMembershipV2Record],
    member_ref: &str,
) -> Option<&'a BotRecord> {
    let needle = member_ref.trim().trim_start_matches('@');
    if needle.is_empty() {
        return None;
    }
    let member_bot_ids: HashSet<&str> = memberships.iter().map(|m| m.bot_id.as_str()).collect();
    active_bots.iter().find(|bot| {
        member_bot_ids.contains(bot.id.as_str())
            && (bot.id.eq_ignore_ascii_case(needle)
                || bot.slug.eq_ignore_ascii_case(needle)
                || bot.name.eq_ignore_ascii_case(needle))
    })
}

pub(crate) fn resolve_group_v2_pulse_plan(
    group_id: &str,
    memberships: &[GroupMembershipV2Record],
    active_bots: &[BotRecord],
    dispatch_mode: &GroupDispatchMode,
) -> Result<GroupPulseV2Plan, String> {
    match dispatch_mode {
        GroupDispatchMode::BroadcastLogOnly => Ok(GroupPulseV2Plan::BroadcastLogOnly),
        GroupDispatchMode::SpecificSeat { member_id } => {
            let bot = match_active_group_bot(active_bots, memberships, member_id)
                .cloned()
                .ok_or_else(|| {
                    format!(
                        "group `{group_id}` has no active seat matching `{member_id}` for specific_seat dispatch"
                    )
                })?;
            Ok(GroupPulseV2Plan::DirectSeats(vec![bot]))
        }
        GroupDispatchMode::MentionSeats { member_id_list, .. } => {
            let mut resolved = Vec::new();
            let mut seen = HashSet::new();
            for member_ref in member_id_list {
                if let Some(bot) = match_active_group_bot(active_bots, memberships, member_ref)
                    && seen.insert(bot.id.clone())
                {
                    resolved.push(bot.clone());
                }
            }
            if resolved.is_empty() {
                Ok(GroupPulseV2Plan::GovernanceScheduler)
            } else {
                Ok(GroupPulseV2Plan::DirectSeats(resolved))
            }
        }
        GroupDispatchMode::ModeratorTriage {
            moderator_member_id,
        } => {
            if let Some(bot) =
                match_active_group_bot(active_bots, memberships, moderator_member_id)
            {
                Ok(GroupPulseV2Plan::DirectSeats(vec![bot.clone()]))
            } else {
                Ok(GroupPulseV2Plan::GovernanceScheduler)
            }
        }
    }
}

pub(crate) async fn record_group_v2_pulse_broadcast_log(
    pool: &SqlitePool,
    group_id: &str,
    message: &str,
) -> Result<GroupChatMessageRecord, String> {
    GroupChatMessageV2Db::insert(
        pool,
        NewGroupChatMessageV2Row {
            id: Uuid::new_v4().to_string(),
            group_id: group_id.to_string(),
            session_id: None,
            sender_name: Some("Pulse".to_string()),
            content: message.to_string(),
            routed_bot_ids: Vec::new(),
            dispatched_turns: Vec::new(),
        },
    )
    .await
    .map_err(|err| err.to_string())
}

async fn find_bot_v2_coordinator_conversation_ids(pool: &SqlitePool, bot_ref: &str) -> Vec<Uuid> {
    let trimmed = bot_ref.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let resolved_bot_id = match BotDb::get_by_id(pool, trimmed).await {
        Ok(Some(bot)) => bot.id,
        _ => match BotDb::get_by_slug(pool, trimmed).await {
            Ok(Some(bot)) => bot.id,
            _ => trimmed.to_string(),
        },
    };
    let coord_legacy_id = format!("coordinator_chat:{resolved_bot_id}");
    let rows = sqlx::query(
        "SELECT primary_conversation_id FROM bot_v2_migration_state
         WHERE primary_conversation_id IS NOT NULL
           AND (
                (entity_kind = 'run' AND legacy_id = ?)
                OR (entity_kind = 'run' AND v2_id = ? AND legacy_id LIKE 'coordinator_chat:%')
                OR (entity_kind = 'bot' AND v2_id = ?)
           )",
    )
    .bind(&coord_legacy_id)
    .bind(&resolved_bot_id)
    .bind(&resolved_bot_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    rows.into_iter()
        .filter_map(|row| row.try_get::<String, _>("primary_conversation_id").ok())
        .filter_map(|raw| Uuid::parse_str(raw.trim()).ok())
        .collect()
}

async fn find_group_v2_conversation_ids(
    pool: &SqlitePool,
    group_id: &str,
    seat_bot_id: Option<&str>,
) -> Vec<Uuid> {
    let trimmed_group = group_id.trim();
    if trimmed_group.is_empty() {
        return Vec::new();
    }
    let rows = if let Some(seat) = seat_bot_id.map(str::trim).filter(|s| !s.is_empty()) {
        let resolved_bot_id = match BotDb::get_by_id(pool, seat).await {
            Ok(Some(bot)) => bot.id,
            _ => match BotDb::get_by_slug(pool, seat).await {
                Ok(Some(bot)) => bot.id,
                _ => seat.to_string(),
            },
        };
        let exact_key = format!("group_chat_conv:{trimmed_group}:{resolved_bot_id}");
        sqlx::query(
            "SELECT primary_conversation_id FROM bot_v2_migration_state
             WHERE entity_kind = 'run'
               AND primary_conversation_id IS NOT NULL
               AND legacy_id = ?",
        )
        .bind(exact_key)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    } else {
        let prefix_pattern = format!("group_chat_conv:{trimmed_group}:%");
        sqlx::query(
            "SELECT primary_conversation_id FROM bot_v2_migration_state
             WHERE entity_kind = 'run'
               AND primary_conversation_id IS NOT NULL
               AND legacy_id LIKE ?",
        )
        .bind(prefix_pattern)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    };

    rows.into_iter()
        .filter_map(|row| row.try_get::<String, _>("primary_conversation_id").ok())
        .filter_map(|raw| Uuid::parse_str(raw.trim()).ok())
        .collect()
}

/// Computes Pulse rule IDs whose targets currently have active in-flight turns/runs
/// (including Bot V2 Coordinator chats and Group V2 seat chats) so
/// `TemporalScheduleSpec.skip_if_busy` suppresses overlapping timer fires.
pub(crate) async fn compute_busy_pulse_rule_ids_with(
    pool: &SqlitePool,
    engine: &PulseEngine,
    default_workspace_id: Option<Uuid>,
) -> HashSet<String> {
    let mut busy_rules = HashSet::new();
    let store = engine.store();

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

    let in_flight_convs: HashSet<Uuid> = ConversationTurnRecord::list_in_flight(pool)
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
                            if let Ok(Some(sess)) = Session::find_by_id(pool, conv_id).await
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
                    } else if !in_flight_convs.is_empty() {
                        let bot_v2_convs =
                            find_bot_v2_coordinator_conversation_ids(pool, member_id).await;
                        if bot_v2_convs.iter().any(|cid| in_flight_convs.contains(cid)) {
                            is_busy = true;
                        } else if let Some(ws_id) = default_workspace_id
                            && let Ok(bot_sess) =
                                resolve_pulse_bot_session(pool, member_id, None, ws_id).await
                            && in_flight_convs.contains(&bot_sess.conversation_id)
                        {
                            is_busy = true;
                        }
                    }
                }
                PulseTargetSpec::Group {
                    space_id,
                    dispatch_mode,
                    ..
                } => {
                    if !matches!(dispatch_mode, GroupDispatchMode::BroadcastLogOnly)
                        && !in_flight_convs.is_empty()
                    {
                        let seat_filter = match dispatch_mode {
                            GroupDispatchMode::SpecificSeat { member_id } => {
                                Some(member_id.as_str())
                            }
                            GroupDispatchMode::ModeratorTriage {
                                moderator_member_id,
                            } if !moderator_member_id.trim().is_empty() => {
                                Some(moderator_member_id.as_str())
                            }
                            _ => None,
                        };
                        let group_convs =
                            find_group_v2_conversation_ids(pool, space_id, seat_filter).await;
                        if group_convs.iter().any(|cid| in_flight_convs.contains(cid)) {
                            is_busy = true;
                        }
                    }
                }
                PulseTargetSpec::Workflow { workflow_id, .. } => {
                    if let Ok(wf_uuid) = Uuid::parse_str(workflow_id) {
                        let active_count: i64 = match sqlx::query_scalar(
                            "SELECT COUNT(*)
                             FROM workflow_runs r
                             INNER JOIN workflow_definition_versions v
                               ON v.id = r.definition_version_id
                             WHERE v.definition_id = ? AND r.status IN ('running', 'waiting')",
                        )
                        .bind(wf_uuid)
                        .fetch_one(pool)
                        .await
                        {
                            Ok(count) => count,
                            Err(error) => {
                                tracing::warn!(
                                    workflow_id = %workflow_id,
                                    %error,
                                    "Failed to query active workflow runs for Pulse skip_if_busy"
                                );
                                0
                            }
                        };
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

impl ServerApplicationDomains {
    pub(crate) fn worker_resume_adapter(&self) -> Arc<dyn WorkerExecutionAdapter> {
        Arc::new(crate::bot_runtime::ServerWorkerExecutionAdapter::new(
            self.pool.clone(),
            self.conversations.clone(),
            self.runtime_root.clone(),
        ))
    }

    pub(crate) fn look_around_inspector(&self) -> Arc<dyn LookAroundInspector> {
        Arc::new(ServerLookAroundInspector::new(self.pool.clone()))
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
        let target_bot_id = match &binding {
            BuiltinBotRuleBinding::MemoryTidyUp { bot_id, .. }
            | BuiltinBotRuleBinding::LookAround { bot_id, .. } => Some(bot_id.as_str()),
            BuiltinBotRuleBinding::UsageLimitResume { .. } => None,
        };
        if let Some(target_bot_id) = target_bot_id
            && let Ok(bot) =
                bots::BotHomeService::get_bot(self.bots.homes.as_ref(), target_bot_id).await
            && bot.status != BotStatus::Active
        {
            tracing::info!(
                bot_id = %bot.id,
                rule_id = %rule_id,
                status = %bot.status.as_str(),
                "skipping built-in Bot V2 Pulse automation for non-active bot"
            );
            return Ok(());
        }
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
                    self.look_around_inspector(),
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
    if let Some(override_model) = model_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        config.model_id = Some(override_model.to_string());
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

    match inspector.inspect(&ctx, home_dir, now).await {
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
            ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind, ConnectorOwnerKind,
            DispatchWorkerRequest, MemoryTidyRunStatus,
        },
        pulse::MandateOrigin,
    };
    use bots::{
        error::BotResult,
        items::{BotWorkerOrchestrator, InMemoryWorkerExecutionAdapter},
        memory::{TidyPromptInput, TidyProposal, ToolFreeMemoryTidyModel},
    };
    use chrono::Duration;
    use db::models::bot_v2::{
        BotConnectorBindingDb, BotItemDb, BotWorkerRunDb, CompleteMemoryTidyRunRow,
        ConnectorAccountDb, MemoryTidyRunDb, NewBotRow, NewBotWorkerRunRow, NewMemoryTidyRunRow,
        UpdateBotWorkerRunRow, UpsertBotConnectorBindingRow, UpsertConnectorAccountRow,
    };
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
                avatar_json: None,
                is_supervisor: false,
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
        observed_models: Mutex<Vec<Option<String>>>,
    }

    impl ScriptedInspector {
        fn new(items: Vec<Result<Vec<SuggestionCandidate>, String>>) -> Self {
            Self {
                outcomes: Mutex::new(items.into()),
                observed_read_only: Mutex::new(Vec::new()),
                observed_models: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl LookAroundInspector for ScriptedInspector {
        async fn inspect(
            &self,
            ctx: &LookAroundExecutionContext,
            _bot_home: &Path,
            _now: DateTime<Utc>,
        ) -> Result<Vec<SuggestionCandidate>, String> {
            self.observed_read_only
                .lock()
                .expect("lock")
                .push(ctx.read_only);
            self.observed_models
                .lock()
                .expect("lock")
                .push(ctx.model_id.clone());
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
            Arc::new(ServerLookAroundInspector::new(pool.clone())),
            now,
        )
        .await
        .expect_err("non-read-only binding must be rejected");
        assert!(mutating_err.contains("read-only"));

        // 2. Suggestion fingerprint deduplication across consecutive runs + model_override propagation.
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
            Some("claude-haiku-4-5".into()),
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
        assert_eq!(
            *dedup_inspector.observed_models.lock().expect("lock"),
            vec![Some("claude-haiku-4-5".to_string()), None]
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
    async fn server_look_around_inspector_quiet_heartbeat_for_clean_bot() {
        let pool = setup_pool().await;
        let engine = PulseEngine::new(pool.clone());
        let dir = ScratchDir::new("look-clean");
        seed_bot(&pool, "bot-clean", dir.path()).await;

        let item_service = SqliteBotItemService::new(pool.clone());
        let now = Utc::now();

        // Active Open item -> quiet.
        item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-clean".into(),
                group_id: None,
                parent_item_id: None,
                title: "Backlog triage".into(),
                summary: "Normal open backlog item".into(),
                status: BotItemStatus::Open,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create open item");

        // Fresh NeedsYou item (within 2h grace threshold) -> quiet.
        item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-clean".into(),
                group_id: None,
                parent_item_id: None,
                title: "Just asked question".into(),
                summary: "Waiting 5 minutes".into(),
                status: BotItemStatus::NeedsYou,
                priority: BotItemPriority::High,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: Some("Confirm deploy window".into()),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create fresh needs_you item");

        // Waiting item with future deadline -> quiet.
        let future_deadline =
            (now + Duration::hours(6)).to_rfc3339_opts(SecondsFormat::Millis, true);
        item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-clean".into(),
                group_id: None,
                parent_item_id: None,
                title: "Scheduled follow-up".into(),
                summary: "Check back later".into(),
                status: BotItemStatus::Waiting,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: Some(future_deadline),
                waiting_event_topic: None,
            })
            .await
            .expect("create future waiting item");

        // Working item with a healthy recently-updated worker -> quiet even if item updated_at is old.
        let working_item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-clean".into(),
                group_id: None,
                parent_item_id: None,
                title: "Active long build".into(),
                summary: "Worker is actively streaming progress".into(),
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
            .expect("create working item");
        let old_item_ts = (now - Duration::hours(6)).to_rfc3339_opts(SecondsFormat::Millis, true);
        sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
            .bind(&old_item_ts)
            .bind(&working_item.id)
            .execute(&pool)
            .await
            .expect("backdate working item");
        BotWorkerRunDb::insert(
            &pool,
            NewBotWorkerRunRow {
                id: "worker-healthy".into(),
                item_id: working_item.id.clone(),
                bot_id: "bot-clean".into(),
                delegation_run_id: None,
                conversation_id: None,
                role_label: Some("builder".into()),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::NewWorktree,
                worktree_path: None,
                git_branch: None,
                agent_id: "claude_code".into(),
                model_id: None,
                status: BotWorkerStatus::Running,
                progress_phase: Some("running tests".into()),
            },
        )
        .await
        .expect("insert healthy worker");

        // Completed item with a historical failed worker -> terminal parent item is ignored.
        let done_item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-clean".into(),
                group_id: None,
                parent_item_id: None,
                title: "Already resolved issue".into(),
                summary: "Closed after retry".into(),
                status: BotItemStatus::Done,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create done item");
        BotWorkerRunDb::insert(
            &pool,
            NewBotWorkerRunRow {
                id: "worker-historical-fail".into(),
                item_id: done_item.id.clone(),
                bot_id: "bot-clean".into(),
                delegation_run_id: None,
                conversation_id: None,
                role_label: None,
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::Scratch,
                worktree_path: None,
                git_branch: None,
                agent_id: "claude_code".into(),
                model_id: None,
                status: BotWorkerStatus::Failed,
                progress_phase: None,
            },
        )
        .await
        .expect("insert historical failed worker");

        // Healthy active connector binding -> quiet.
        ConnectorAccountDb::upsert(
            &pool,
            UpsertConnectorAccountRow {
                id: "acct-gh-ok".into(),
                provider: "github".into(),
                label: "Primary GitHub".into(),
                vault_key: "vault:gh:ok".into(),
                auth_kind: ConnectorAuthKind::Oauth,
                status: ConnectorAccountStatus::Active,
            },
        )
        .await
        .expect("upsert active connector account");
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-gh-ok".into(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-clean".into(),
                binding_id: "github-main".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some("acct-gh-ok".into()),
                config_json: json!({}),
                allowed_tools: vec!["list_prs".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert healthy connector binding");

        let inspector = Arc::new(ServerLookAroundInspector::new(pool.clone()));
        let rule_id = LookAroundAutomationConfig::rule_id_for_bot("bot-clean");
        let outcome = dispatch_builtin_look_around_with(
            &pool,
            &engine,
            &rule_id,
            "bot-clean",
            true,
            Some("claude-haiku-4-5".into()),
            inspector,
            now + Duration::minutes(5),
        )
        .await
        .expect("clean bot look-around succeeds");

        match outcome {
            LookAroundDispatchOutcome::Completed {
                created_items,
                deduplicated_count,
            } => {
                assert!(
                    created_items.is_empty(),
                    "clean bot must return empty findings, got: {created_items:?}"
                );
                assert_eq!(deduplicated_count, 0);
            }
            other => panic!("expected Completed quiet heartbeat, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn server_look_around_inspector_detects_all_issue_classes_and_deduplicates_across_ticks()
    {
        let pool = setup_pool().await;
        let engine = PulseEngine::new(pool.clone());
        let dir = ScratchDir::new("look-findings");
        seed_bot(&pool, "bot-real", dir.path()).await;

        let item_service = SqliteBotItemService::new(pool.clone());
        let now = Utc::now();

        // 1. Stale NeedsYou item (waiting 4h > 2h threshold).
        let needs_you_item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-real".into(),
                group_id: None,
                parent_item_id: None,
                title: "Approve production release".into(),
                summary: "Needs human sign-off".into(),
                status: BotItemStatus::NeedsYou,
                priority: BotItemPriority::Urgent,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: Some("Release tag v1.8 requires sign-off".into()),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create needs_you item");
        let four_hours_ago =
            (now - Duration::hours(4)).to_rfc3339_opts(SecondsFormat::Millis, true);
        sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
            .bind(&four_hours_ago)
            .bind(&needs_you_item.id)
            .execute(&pool)
            .await
            .expect("backdate needs_you item");

        // 2a. Stale Working item (idle 6h > 4h threshold, no healthy worker).
        let stale_working = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-real".into(),
                group_id: None,
                parent_item_id: None,
                title: "Refactor billing webhook".into(),
                summary: "No worker updates".into(),
                status: BotItemStatus::Working,
                priority: BotItemPriority::High,
                source_kind: BotItemSourceKind::Pulse,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create stale working item");
        let six_hours_ago = (now - Duration::hours(6)).to_rfc3339_opts(SecondsFormat::Millis, true);
        sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
            .bind(&six_hours_ago)
            .bind(&stale_working.id)
            .execute(&pool)
            .await
            .expect("backdate stale working item");

        // 2b. Overdue Waiting item (waiting_until in the past).
        let overdue_deadline =
            (now - Duration::minutes(45)).to_rfc3339_opts(SecondsFormat::Millis, true);
        let overdue_waiting = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-real".into(),
                group_id: None,
                parent_item_id: None,
                title: "Verify canary metrics".into(),
                summary: "Check error rate after soak".into(),
                status: BotItemStatus::Waiting,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: Some(overdue_deadline),
                waiting_event_topic: Some("canary.soak.complete".into()),
            })
            .await
            .expect("create overdue waiting item");

        // 2c. Blocked Waiting item without deadline (idle 30h > 24h threshold).
        let blocked_waiting = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-real".into(),
                group_id: None,
                parent_item_id: None,
                title: "Await security audit".into(),
                summary: "Blocked on external review".into(),
                status: BotItemStatus::Waiting,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: Some("security.audit.approved".into()),
            })
            .await
            .expect("create blocked waiting item");
        let thirty_hours_ago =
            (now - Duration::hours(30)).to_rfc3339_opts(SecondsFormat::Millis, true);
        sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
            .bind(&thirty_hours_ago)
            .bind(&blocked_waiting.id)
            .execute(&pool)
            .await
            .expect("backdate blocked waiting item");

        // 3a. Recently Failed worker run on an active item.
        let worker_host_item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-real".into(),
                group_id: None,
                parent_item_id: None,
                title: "Migrate SQLite indexes".into(),
                summary: "Run schema benchmark".into(),
                status: BotItemStatus::Working,
                priority: BotItemPriority::High,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create worker host item");
        let failed_worker = BotWorkerRunDb::insert(
            &pool,
            NewBotWorkerRunRow {
                id: "wrk-failed-1".into(),
                item_id: worker_host_item.id.clone(),
                bot_id: "bot-real".into(),
                delegation_run_id: None,
                conversation_id: None,
                role_label: Some("db-worker".into()),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::NewWorktree,
                worktree_path: None,
                git_branch: None,
                agent_id: "codex".into(),
                model_id: None,
                status: BotWorkerStatus::Running,
                progress_phase: Some("running migrations".into()),
            },
        )
        .await
        .expect("insert failed worker");
        BotWorkerRunDb::update_status(
            &pool,
            &failed_worker.id,
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Failed,
                error_message: Some(Some("SQLITE_BUSY: database is locked".into())),
                ..Default::default()
            },
        )
        .await
        .expect("mark worker failed");

        // 3b. Stalled Running worker run (idle 2h > 1h threshold).
        let stalled_worker = BotWorkerRunDb::insert(
            &pool,
            NewBotWorkerRunRow {
                id: "wrk-stalled-1".into(),
                item_id: worker_host_item.id.clone(),
                bot_id: "bot-real".into(),
                delegation_run_id: None,
                conversation_id: None,
                role_label: Some("bench-worker".into()),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::NewWorktree,
                worktree_path: None,
                git_branch: None,
                agent_id: "claude_code".into(),
                model_id: None,
                status: BotWorkerStatus::Running,
                progress_phase: Some("compiling".into()),
            },
        )
        .await
        .expect("insert stalled worker");
        let two_hours_ago = (now - Duration::hours(2)).to_rfc3339_opts(SecondsFormat::Millis, true);
        sqlx::query("UPDATE bot_worker_runs SET updated_at = ? WHERE id = ?")
            .bind(&two_hours_ago)
            .bind(&stalled_worker.id)
            .execute(&pool)
            .await
            .expect("backdate stalled worker");

        // 4a. Enabled connector binding with Expired account.
        ConnectorAccountDb::upsert(
            &pool,
            UpsertConnectorAccountRow {
                id: "acct-slack-expired".into(),
                provider: "slack".into(),
                label: "Ops Slack".into(),
                vault_key: "vault:slack:ops".into(),
                auth_kind: ConnectorAuthKind::BotToken,
                status: ConnectorAccountStatus::Expired,
            },
        )
        .await
        .expect("upsert expired account");
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-slack-ops".into(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-real".into(),
                binding_id: "slack-ops".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: Some("acct-slack-expired".into()),
                config_json: json!({}),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert expired binding");

        // 4b. Failing enabled automation descriptor on disk + recent failed memory tidy run.
        patch_automation_file(
            &dir.path().join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH),
            |rec| {
                rec.enabled = true;
                rec.consecutive_failures = 2;
            },
        )
        .expect("mark tidy automation failing");
        let tidy_run = MemoryTidyRunDb::insert(
            &pool,
            NewMemoryTidyRunRow {
                id: "tidy-fail-1".into(),
                bot_id: "bot-real".into(),
                pre_hash: "abc123".into(),
                undo_snapshot_path: None,
            },
        )
        .await
        .expect("insert tidy run");
        MemoryTidyRunDb::complete(
            &pool,
            &tidy_run.id,
            CompleteMemoryTidyRunRow {
                status: MemoryTidyRunStatus::Failed,
                post_hash: None,
                loss_ratio: None,
                diff_summary: None,
                error_message: Some("loss ratio exceeded limit".into()),
            },
        )
        .await
        .expect("mark tidy failed");

        // Direct read-only enforcement check on ServerLookAroundInspector.
        let mut non_ro_ctx = LookAroundExecutionContext::new_read_only("bot-real", None, 3600, 3);
        non_ro_ctx.read_only = false;
        let inspector = Arc::new(ServerLookAroundInspector::new(pool.clone()));
        let ro_err = inspector
            .inspect(&non_ro_ctx, dir.path(), now)
            .await
            .expect_err("ServerLookAroundInspector must reject non-read-only context");
        assert!(ro_err.contains("read-only"));

        // First dispatch pass produces all 9 concrete structured findings with deterministic source_refs.
        let rule_id = LookAroundAutomationConfig::rule_id_for_bot("bot-real");
        let first = dispatch_builtin_look_around_with(
            &pool,
            &engine,
            &rule_id,
            "bot-real",
            true,
            Some("claude-sonnet-4-5".into()),
            inspector.clone(),
            now,
        )
        .await
        .expect("first real look-around pass");

        let expected_refs: BTreeSet<String> = [
            format!("look-around:needs-you:{}", needs_you_item.id),
            format!("look-around:stale-item:{}", stale_working.id),
            format!("look-around:waiting-overdue:{}", overdue_waiting.id),
            format!("look-around:stale-waiting:{}", blocked_waiting.id),
            format!("look-around:worker-failed:{}", failed_worker.id),
            format!("look-around:worker-stalled:{}:running", stalled_worker.id),
            "look-around:connector-status:slack-ops:acct-slack-expired:expired".to_string(),
            "look-around:automation-failing:builtin:memory-tidy-up".to_string(),
            format!("look-around:memory-tidy-failed:{}", tidy_run.id),
        ]
        .into_iter()
        .collect();

        match first {
            LookAroundDispatchOutcome::Completed {
                created_items,
                deduplicated_count,
            } => {
                assert_eq!(deduplicated_count, 0);
                let actual_refs: BTreeSet<String> = created_items
                    .iter()
                    .filter_map(|item| item.source_ref.clone())
                    .collect();
                assert_eq!(actual_refs, expected_refs);
                assert!(
                    created_items
                        .iter()
                        .all(|item| item.source_kind == BotItemSourceKind::LookAround)
                );
                let failed_item = created_items
                    .iter()
                    .find(|item| {
                        item.source_ref.as_deref()
                            == Some(&format!("look-around:worker-failed:{}", failed_worker.id))
                    })
                    .expect("failed worker finding");
                assert!(failed_item.summary.contains("SQLITE_BUSY"));
            }
            other => panic!("expected Completed with findings, got {other:?}"),
        }

        // Second dispatch pass 2h later deduplicates all findings cleanly (no duplicate spam,
        // and LookAround's own created Open items never self-trigger new findings).
        let second = dispatch_builtin_look_around_with(
            &pool,
            &engine,
            &rule_id,
            "bot-real",
            true,
            Some("claude-sonnet-4-5".into()),
            inspector,
            now + Duration::hours(2),
        )
        .await
        .expect("second real look-around pass");
        match second {
            LookAroundDispatchOutcome::Completed {
                created_items,
                deduplicated_count,
            } => {
                assert!(
                    created_items.is_empty(),
                    "consecutive tick must not spam duplicate notifications, got: {created_items:?}"
                );
                assert_eq!(deduplicated_count, expected_refs.len());
            }
            other => panic!("expected Completed with deduplication, got {other:?}"),
        }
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

    #[tokio::test]
    async fn group_v2_pulse_dispatch_mode_honors_broadcast_log_only_and_specific_seat() {
        use api_types::bot_v2::{GroupGovernanceMode, GroupMemberRole};
        use db::models::bot_v2::{
            GroupMembershipV2Db, GroupSpaceV2Db, NewGroupSpaceV2Row, UpsertGroupMembershipV2Row,
        };

        let pool = setup_pool().await;
        let dir = ScratchDir::new("group-pulse-mode");
        seed_bot(&pool, "bot-lead", &dir.path().join("lead")).await;
        seed_bot(&pool, "bot-qa", &dir.path().join("qa")).await;

        let lead = BotDb::get_by_id(&pool, "bot-lead")
            .await
            .expect("get lead")
            .expect("lead exists");
        let qa = BotDb::get_by_id(&pool, "bot-qa")
            .await
            .expect("get qa")
            .expect("qa exists");

        GroupSpaceV2Db::insert(
            &pool,
            NewGroupSpaceV2Row {
                id: "grp-pulse-1".into(),
                slug: "pulse-group".into(),
                name: "Pulse Group".into(),
                home_path: dir.path().join("grp-pulse-1").to_string_lossy().into_owned(),
                governance_mode: GroupGovernanceMode::SupervisorLed,
                tag_hue: None,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert group");

        let m_lead = GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: "gm-lead".into(),
                group_id: "grp-pulse-1".into(),
                bot_id: "bot-lead".into(),
                role: GroupMemberRole::Supervisor,
            },
        )
        .await
        .expect("upsert lead");
        let m_qa = GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: "gm-qa".into(),
                group_id: "grp-pulse-1".into(),
                bot_id: "bot-qa".into(),
                role: GroupMemberRole::Member,
            },
        )
        .await
        .expect("upsert qa");

        let memberships = vec![m_lead, m_qa];
        let active_bots = vec![lead.clone(), qa.clone()];

        // 1. BroadcastLogOnly plans 0 Bot turns and persists a log-only announcement row
        let log_plan = resolve_group_v2_pulse_plan(
            "grp-pulse-1",
            &memberships,
            &active_bots,
            &GroupDispatchMode::BroadcastLogOnly,
        )
        .expect("broadcast plan");
        assert_eq!(log_plan, GroupPulseV2Plan::BroadcastLogOnly);

        let log_row = record_group_v2_pulse_broadcast_log(
            &pool,
            "grp-pulse-1",
            "Nightly build passed (log only)",
        )
        .await
        .expect("record broadcast log");
        assert_eq!(log_row.sender_name.as_deref(), Some("Pulse"));
        assert!(log_row.routed_bot_ids.is_empty());
        assert!(log_row.dispatched_turns.is_empty());

        // 2. SpecificSeat routes strictly to the specified seat and errors on unknown seat
        let specific_plan = resolve_group_v2_pulse_plan(
            "grp-pulse-1",
            &memberships,
            &active_bots,
            &GroupDispatchMode::SpecificSeat {
                member_id: "bot-qa".into(),
            },
        )
        .expect("specific seat plan");
        assert_eq!(specific_plan, GroupPulseV2Plan::DirectSeats(vec![qa.clone()]));

        let missing_err = resolve_group_v2_pulse_plan(
            "grp-pulse-1",
            &memberships,
            &active_bots,
            &GroupDispatchMode::SpecificSeat {
                member_id: "bot-ghost".into(),
            },
        )
        .unwrap_err();
        assert!(missing_err.contains("no active seat matching `bot-ghost`"));

        // 3. MentionSeats routes strictly to listed active seats; empty ModeratorTriage falls back to governance
        let mention_plan = resolve_group_v2_pulse_plan(
            "grp-pulse-1",
            &memberships,
            &active_bots,
            &GroupDispatchMode::MentionSeats {
                member_id_list: vec!["bot-qa".into(), "bot-lead".into()],
                order: api_types::pulse::GroupMentionOrder::Sequential,
            },
        )
        .expect("mention plan");
        assert_eq!(mention_plan, GroupPulseV2Plan::DirectSeats(vec![qa, lead]));

        let gov_plan = resolve_group_v2_pulse_plan(
            "grp-pulse-1",
            &memberships,
            &active_bots,
            &GroupDispatchMode::ModeratorTriage {
                moderator_member_id: String::new(),
            },
        )
        .expect("governance fallback plan");
        assert_eq!(gov_plan, GroupPulseV2Plan::GovernanceScheduler);
    }

    #[tokio::test]
    async fn compute_busy_pulse_rule_ids_detects_bot_v2_coordinator_and_group_v2_in_flight_turns() {
        use api_types::pulse::{
            BotConversationScope, BotMailboxPolicy, PulseEvalMode, PulseRuleSpec,
        };
        use db::bot_v2_migration::{
            MigrationEntityKind, ensure_migration_state_table, upsert_migration_mapping,
        };

        let pool = setup_pool().await;
        ensure_migration_state_table(&pool)
            .await
            .expect("ensure migration state table");
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS conversation_turns (
                id BLOB PRIMARY KEY,
                conversation_id BLOB NOT NULL,
                ordinal INTEGER NOT NULL,
                agent_binding_id BLOB,
                prompt_id TEXT,
                role TEXT NOT NULL,
                origin TEXT NOT NULL,
                completion_effects_claimed_at TEXT,
                status TEXT NOT NULL,
                text_preview TEXT,
                input_blocks_json TEXT NOT NULL,
                stop_reason TEXT,
                model TEXT,
                usage_json TEXT,
                error_json TEXT,
                started_at TEXT,
                completed_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )",
        )
        .execute(&pool)
        .await
        .expect("create conversation_turns");

        let dir = ScratchDir::new("busy-check");
        seed_bot(&pool, "bot-busy", &dir.path().join("busy")).await;
        seed_bot(&pool, "bot-idle", &dir.path().join("idle")).await;

        let busy_coord_conv = Uuid::new_v4();
        let idle_coord_conv = Uuid::new_v4();
        let busy_group_conv = Uuid::new_v4();

        upsert_migration_mapping(
            &pool,
            MigrationEntityKind::Run,
            "coordinator_chat:bot-busy",
            "bot-busy",
            Some(&busy_coord_conv.to_string()),
            &json!({ "kind": "bot_coordinator_chat" }),
        )
        .await
        .expect("map busy bot coordinator");
        upsert_migration_mapping(
            &pool,
            MigrationEntityKind::Run,
            "coordinator_chat:bot-idle",
            "bot-idle",
            Some(&idle_coord_conv.to_string()),
            &json!({ "kind": "bot_coordinator_chat" }),
        )
        .await
        .expect("map idle bot coordinator");
        upsert_migration_mapping(
            &pool,
            MigrationEntityKind::Run,
            "group_chat_conv:grp-busy:bot-busy",
            "bot-busy",
            Some(&busy_group_conv.to_string()),
            &json!({ "kind": "bot_group_chat" }),
        )
        .await
        .expect("map busy group chat");

        let now = Utc::now();
        for conv_id in [busy_coord_conv, busy_group_conv] {
            sqlx::query(
                "INSERT INTO conversation_turns
                 (id, conversation_id, ordinal, role, origin, status, input_blocks_json, created_at, updated_at)
                 VALUES (?, ?, 1, 'assistant', 'user', 'running', '[]', ?, ?)",
            )
            .bind(Uuid::new_v4())
            .bind(conv_id)
            .bind(now)
            .bind(now)
            .execute(&pool)
            .await
            .expect("insert running turn");
        }
        assert_eq!(
            ConversationTurnRecord::list_in_flight(&pool)
                .await
                .expect("list in-flight turns")
                .len(),
            2
        );

        let engine = PulseEngine::new(pool.clone());
        let make_rule = |id: &str, target: PulseTargetSpec| -> PulseRuleSpec {
            let mut spec = LookAroundAutomationConfig::default_for_bot("tmp")
                .to_pulse_rule_spec()
                .expect("base PulseRuleSpec");
            spec.name = id.to_string();
            spec.eval_mode = PulseEvalMode::Auto;
            spec.temporal = Some(PulseTemporalSpec::Interval {
                every_seconds: 60,
                skip_if_busy: true,
            });
            spec.targets = vec![target];
            spec
        };

        engine
            .save_rule(
                Some("rule-bot-busy".into()),
                true,
                MandateOrigin::ExplicitHuman,
                make_rule(
                    "rule-bot-busy",
                    PulseTargetSpec::Bot {
                        member_id: "bot-busy".into(),
                        conversation_scope: BotConversationScope::FixedPrimary,
                        mailbox_policy: BotMailboxPolicy::FifoSerial,
                        prompt_template: "check".into(),
                        subscribe_thread: false,
                        thread_id: None,
                    },
                ),
                None,
                Utc::now(),
            )
            .await
            .expect("save rule-bot-busy");
        engine
            .save_rule(
                Some("rule-bot-idle".into()),
                true,
                MandateOrigin::ExplicitHuman,
                make_rule(
                    "rule-bot-idle",
                    PulseTargetSpec::Bot {
                        member_id: "bot-idle".into(),
                        conversation_scope: BotConversationScope::FixedPrimary,
                        mailbox_policy: BotMailboxPolicy::FifoSerial,
                        prompt_template: "check".into(),
                        subscribe_thread: false,
                        thread_id: None,
                    },
                ),
                None,
                Utc::now(),
            )
            .await
            .expect("save rule-bot-idle");
        engine
            .save_rule(
                Some("rule-group-busy".into()),
                true,
                MandateOrigin::ExplicitHuman,
                make_rule(
                    "rule-group-busy",
                    PulseTargetSpec::Group {
                        space_id: "grp-busy".into(),
                        dispatch_mode: GroupDispatchMode::SpecificSeat {
                            member_id: "bot-busy".into(),
                        },
                        message_template: "ping".into(),
                    },
                ),
                None,
                Utc::now(),
            )
            .await
            .expect("save rule-group-busy");
        engine
            .save_rule(
                Some("rule-group-log-only".into()),
                true,
                MandateOrigin::ExplicitHuman,
                make_rule(
                    "rule-group-log-only",
                    PulseTargetSpec::Group {
                        space_id: "grp-busy".into(),
                        dispatch_mode: GroupDispatchMode::BroadcastLogOnly,
                        message_template: "log".into(),
                    },
                ),
                None,
                Utc::now(),
            )
            .await
            .expect("save rule-group-log-only");

        let busy = compute_busy_pulse_rule_ids_with(&pool, &engine, None).await;
        assert!(busy.contains("rule-bot-busy"), "Bot V2 running Coordinator must be busy");
        assert!(!busy.contains("rule-bot-idle"), "Idle Bot V2 must not be busy");
        assert!(busy.contains("rule-group-busy"), "Group V2 running seat must be busy");
        assert!(
            !busy.contains("rule-group-log-only"),
            "BroadcastLogOnly group rule never wakes turns and must not be marked busy"
        );
    }

    #[tokio::test]
    async fn dispatch_group_v2_seat_turn_uses_global_default_agent_and_skips_inactive() {
        use api_types::bot_v2::{
            CreateBotRequest, GroupGovernanceMode, GroupMemberRole, UpdateBotRequest,
        };
        use bots::{
            BotHomeService, GroupSpaceV2Service,
            group::{CreateGroupSpaceV2Input, GroupMemberAssignment, UpdateGroupSpaceV2Input},
        };

        let harness = crate::bot_runtime::test_support::build_bot_host_test_harness().await;
        let domains = harness.server.domains().clone();

        // Configure global_default_agent to `codex` (distinct from legacy `claude_code`).
        domains
            .bots
            .set_global_default_agent(Some(AgentId::parse("codex").expect("parse codex")));

        let bot = domains
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Pulse Seat Bot".to_string(),
                slug: Some("pulse-seat-bot".to_string()),
                default_agent_id: None,
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        let group = domains
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Pulse Group".to_string(),
                slug: Some("pulse-group".to_string()),
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                tag_hue: None,
                charter_markdown: None,
                members: vec![GroupMemberAssignment {
                    bot_id: bot.id.clone(),
                    role: GroupMemberRole::Lead,
                }],
            })
            .await
            .expect("create group");

        // 1. Active group + active bot with default_agent_id=None resolves global_default_agent (`codex`).
        let dispatched = domains
            .dispatch_group_v2_seat_turn(
                &group.group.id,
                &bot,
                "pulse announcement",
                Some("pulse announcement".to_string()),
                "pulse_group_stage",
            )
            .await
            .expect("dispatch_group_v2_seat_turn should succeed")
            .expect("active group + active bot must produce a dispatched turn");
        assert_eq!(dispatched.bot_id, bot.id);

        let conv_uuid =
            Uuid::parse_str(&dispatched.conversation_id).expect("valid conversation uuid");
        let session = Session::find_by_id(&domains.pool, conv_uuid)
            .await
            .expect("query session")
            .expect("session exists");
        assert_eq!(
            session.agent_id.as_ref().map(|id| id.as_str()),
            Some("codex"),
            "group seat session must use global_default_agent (`codex`), not hardcoded `claude_code`"
        );
        let turns_before = ConversationTurnRecord::list_for_conversation(&domains.pool, conv_uuid)
            .await
            .expect("list turns before")
            .len();

        // 2. Paused group skips cleanly without spawning any new turn.
        domains
            .bots
            .groups
            .update_group(
                &group.group.id,
                UpdateGroupSpaceV2Input {
                    status: Some(BotStatus::Paused),
                    ..Default::default()
                },
            )
            .await
            .expect("pause group");
        let paused_group_res = domains
            .dispatch_group_v2_seat_turn(
                &group.group.id,
                &bot,
                "paused group ping",
                None,
                "pulse_group_stage",
            )
            .await
            .expect("paused group must skip cleanly");
        assert!(paused_group_res.is_none());

        // 3. Archived group skips cleanly without spawning any new turn.
        domains
            .bots
            .groups
            .update_group(
                &group.group.id,
                UpdateGroupSpaceV2Input {
                    status: Some(BotStatus::Archived),
                    ..Default::default()
                },
            )
            .await
            .expect("archive group");
        let archived_group_res = domains
            .dispatch_group_v2_seat_turn(
                &group.group.id,
                &bot,
                "archived group ping",
                None,
                "pulse_group_stage",
            )
            .await
            .expect("archived group must skip cleanly");
        assert!(archived_group_res.is_none());

        // 4. Reactivate group, then pause & archive bot -> both skip cleanly.
        domains
            .bots
            .groups
            .update_group(
                &group.group.id,
                UpdateGroupSpaceV2Input {
                    status: Some(BotStatus::Active),
                    ..Default::default()
                },
            )
            .await
            .expect("reactivate group");

        let paused_bot = domains
            .bots
            .homes
            .update_bot(
                &bot.id,
                UpdateBotRequest {
                    status: Some(BotStatus::Paused),
                    ..Default::default()
                },
            )
            .await
            .expect("pause bot");
        assert!(
            domains
                .dispatch_group_v2_seat_turn(
                    &group.group.id,
                    &paused_bot,
                    "paused bot ping",
                    None,
                    "pulse_group_stage",
                )
                .await
                .expect("paused bot must skip cleanly")
                .is_none()
        );
        // Even if caller passes a stale `BotStatus::Active` copy of `bot`, live DB check skips it.
        assert!(
            domains
                .dispatch_group_v2_seat_turn(
                    &group.group.id,
                    &bot,
                    "stale active snapshot for paused bot",
                    None,
                    "pulse_group_stage",
                )
                .await
                .expect("stale snapshot for paused bot must skip cleanly")
                .is_none()
        );

        let archived_bot = domains
            .bots
            .homes
            .update_bot(
                &bot.id,
                UpdateBotRequest {
                    status: Some(BotStatus::Archived),
                    ..Default::default()
                },
            )
            .await
            .expect("archive bot");
        assert!(
            domains
                .dispatch_group_v2_seat_turn(
                    &group.group.id,
                    &archived_bot,
                    "archived bot ping",
                    None,
                    "pulse_group_stage",
                )
                .await
                .expect("archived bot must skip cleanly")
                .is_none()
        );

        let turns_after = ConversationTurnRecord::list_for_conversation(&domains.pool, conv_uuid)
            .await
            .expect("list turns after")
            .len();
        assert_eq!(
            turns_after, turns_before,
            "skipped paused/archived group or bot turns must not spawn new turns"
        );
    }

    #[tokio::test]
    async fn drain_bot_mailbox_skips_paused_and_archived_bots_and_groups() {
        use api_types::{
            bot_v2::{CreateBotRequest, GroupGovernanceMode, GroupMemberRole, UpdateBotRequest},
            pulse::{BotConversationScope, BotMailboxPolicy},
        };
        use bots::{
            BotHomeService, GroupSpaceV2Service,
            group::{CreateGroupSpaceV2Input, GroupMemberAssignment, UpdateGroupSpaceV2Input},
        };
        use db::models::pulse::PulseBotMailboxItem;

        let harness = crate::bot_runtime::test_support::build_bot_host_test_harness().await;
        let domains = harness.server.domains().clone();
        ensure_pulse_schema(&domains.pool)
            .await
            .expect("pulse schema");

        // 1. Paused bot DM mailbox item is drained/completed cleanly with 0 dispatched turns.
        let paused_bot = domains
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Mailbox Paused Bot".to_string(),
                slug: Some("mailbox-paused-bot".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");
        domains
            .bots
            .homes
            .update_bot(
                &paused_bot.id,
                UpdateBotRequest {
                    status: Some(BotStatus::Paused),
                    ..Default::default()
                },
            )
            .await
            .expect("pause bot");

        let dm_item_id = format!("mb-paused-dm-{}", Uuid::new_v4());
        crate::chat_inbound::register_im_reply_route(
            &dm_item_id,
            crate::chat_inbound::ImReplyRouteContext {
                platform: crate::chat_notify::ImPlatform::Telegram,
                channel_id: "tg-1".to_string(),
                chat_id: "chat-1".to_string(),
                reply_to_message_id: None,
                thread_id: None,
                message_type: None,
                account_id: None,
                binding_id: None,
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: paused_bot.id.clone(),
                group_message_id: None,
                ack_handle: None,
            },
        );
        domains
            .pulse_engine
            .store()
            .enqueue_bot_turn(&PulseBotMailboxItem {
                id: dm_item_id.clone(),
                member_id: paused_bot.id.clone(),
                rule_id: None,
                event_id: String::new(),
                prompt_text: "hello paused bot".to_string(),
                conversation_scope: BotConversationScope::FixedPrimary,
                thread_key: None,
                mailbox_policy: BotMailboxPolicy::FifoSerial,
                status: "queued".to_string(),
                created_at: Utc::now().to_rfc3339(),
                claimed_at: None,
            })
            .await
            .expect("enqueue paused bot mailbox item");

        let drained = domains
            .drain_bot_mailbox(&paused_bot.id)
            .await
            .expect("drain_bot_mailbox should skip cleanly");
        assert_eq!(drained, 0, "paused bot mailbox item must not dispatch");
        assert!(
            domains
                .pulse_engine
                .store()
                .peek_next_bot_turn(&paused_bot.id)
                .await
                .expect("peek paused bot mailbox")
                .is_none(),
            "skipped mailbox item must not remain stuck in queued state"
        );
        assert!(
            crate::chat_inbound::get_im_reply_route(&dm_item_id).is_none(),
            "per-item IM reply route must be cleaned up on skip"
        );

        // 2. Active bot receiving a Group IM mailbox item for a paused group skips cleanly.
        let active_bot = domains
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Mailbox Active Bot".to_string(),
                slug: Some("mailbox-active-bot".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create active bot");
        let group = domains
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Paused IM Group".to_string(),
                slug: Some("paused-im-group".to_string()),
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                tag_hue: None,
                charter_markdown: None,
                members: vec![GroupMemberAssignment {
                    bot_id: active_bot.id.clone(),
                    role: GroupMemberRole::Lead,
                }],
            })
            .await
            .expect("create group");
        domains
            .bots
            .groups
            .update_group(
                &group.group.id,
                UpdateGroupSpaceV2Input {
                    status: Some(BotStatus::Paused),
                    ..Default::default()
                },
            )
            .await
            .expect("pause group");

        let grp_item_id = format!("mb-paused-grp-{}", Uuid::new_v4());
        crate::chat_inbound::register_im_reply_route(
            &grp_item_id,
            crate::chat_inbound::ImReplyRouteContext {
                platform: crate::chat_notify::ImPlatform::Telegram,
                channel_id: "tg-2".to_string(),
                chat_id: "chat-grp-2".to_string(),
                reply_to_message_id: None,
                thread_id: None,
                message_type: None,
                account_id: None,
                binding_id: None,
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: group.group.id.clone(),
                group_message_id: None,
                ack_handle: None,
            },
        );
        domains
            .pulse_engine
            .store()
            .enqueue_bot_turn(&PulseBotMailboxItem {
                id: grp_item_id.clone(),
                member_id: active_bot.id.clone(),
                rule_id: None,
                event_id: String::new(),
                prompt_text: "hello paused group via IM".to_string(),
                conversation_scope: BotConversationScope::FixedPrimary,
                thread_key: None,
                mailbox_policy: BotMailboxPolicy::FifoSerial,
                status: "queued".to_string(),
                created_at: Utc::now().to_rfc3339(),
                claimed_at: None,
            })
            .await
            .expect("enqueue paused group mailbox item");

        let drained_grp = domains
            .drain_bot_mailbox(&active_bot.id)
            .await
            .expect("drain_bot_mailbox for paused group should skip cleanly");
        assert_eq!(drained_grp, 0, "paused group mailbox item must not dispatch");
        assert!(
            domains
                .pulse_engine
                .store()
                .peek_next_bot_turn(&active_bot.id)
                .await
                .expect("peek active bot mailbox")
                .is_none(),
            "skipped group mailbox item must not remain stuck in queued state"
        );
        assert!(
            crate::chat_inbound::get_im_reply_route(&grp_item_id).is_none(),
            "per-item group IM reply route must be cleaned up on skip"
        );
    }

    #[tokio::test]
    async fn compute_busy_pulse_rule_ids_detects_active_workflow_runs_via_definition_versions() {
        let harness = crate::bot_runtime::test_support::build_bot_host_test_harness().await;
        let domains = harness.server.domains().clone();
        ensure_pulse_schema(&domains.pool)
            .await
            .expect("pulse schema");

        let definition_id = Uuid::new_v4();
        let version_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let workspace_id = Uuid::new_v4();
        let project_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();

        sqlx::query("INSERT INTO projects (id, name) VALUES (?, ?)")
            .bind(project_id)
            .bind("wf-busy-project")
            .execute(&domains.pool)
            .await
            .expect("insert project");
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, ?)")
            .bind(task_id)
            .bind(project_id)
            .bind("wf-busy-task")
            .execute(&domains.pool)
            .await
            .expect("insert task");
        sqlx::query("INSERT INTO workspaces (id, task_id, branch) VALUES (?, ?, ?)")
            .bind(workspace_id)
            .bind(task_id)
            .bind("main")
            .execute(&domains.pool)
            .await
            .expect("insert workspace");

        sqlx::query("INSERT INTO workflow_definitions (id, name) VALUES (?, ?)")
            .bind(definition_id)
            .bind("Busy Test Workflow")
            .execute(&domains.pool)
            .await
            .expect("insert workflow definition");
        sqlx::query(
            "INSERT INTO workflow_definition_versions (
                 id, definition_id, version, digest, normalized_json,
                 operation_id, payload_digest, principal_json
             ) VALUES (?, ?, 1, 'digest-1', '{}', ?, 'digest-1', '{}')",
        )
        .bind(version_id)
        .bind(definition_id)
        .bind(Uuid::new_v4())
        .execute(&domains.pool)
        .await
        .expect("insert workflow definition version");
        sqlx::query(
            "INSERT INTO workflow_runs (
                 id, definition_version_id, workspace_id, status, input_json,
                 policy_json, operation_id, payload_digest, principal_json, deadline_at
             ) VALUES (?, ?, ?, 'running', '{}', '{}', ?, 'digest-run', '{}', '2099-01-01T00:00:00Z')",
        )
        .bind(run_id)
        .bind(version_id)
        .bind(workspace_id)
        .bind(Uuid::new_v4())
        .execute(&domains.pool)
        .await
        .expect("insert running workflow run");

        let rule_id = format!("wf-busy-rule-{}", Uuid::new_v4());
        let mut rule_spec = LookAroundAutomationConfig::default_for_bot("tmp")
            .to_pulse_rule_spec()
            .expect("base PulseRuleSpec");
        rule_spec.name = "Workflow Skip If Busy".to_string();
        rule_spec.eval_mode = api_types::PulseEvalMode::Auto;
        rule_spec.temporal = Some(PulseTemporalSpec::Interval {
            every_seconds: 60,
            skip_if_busy: true,
        });
        rule_spec.targets = vec![PulseTargetSpec::Workflow {
            workflow_id: definition_id.to_string(),
            pinned_version: 1,
            input_mapping: Default::default(),
        }];
        domains
            .pulse_engine
            .save_rule(
                Some(rule_id.clone()),
                true,
                MandateOrigin::ExplicitHuman,
                rule_spec,
                None,
                Utc::now(),
            )
            .await
            .expect("save workflow temporal rule");

        let busy_while_running =
            compute_busy_pulse_rule_ids_with(&domains.pool, &domains.pulse_engine, None).await;
        assert!(
            busy_while_running.contains(&rule_id),
            "running workflow run must mark rule busy via workflow_definition_versions join"
        );

        sqlx::query("UPDATE workflow_runs SET status = 'waiting' WHERE id = ?")
            .bind(run_id)
            .execute(&domains.pool)
            .await
            .expect("update run to waiting");
        let busy_while_waiting =
            compute_busy_pulse_rule_ids_with(&domains.pool, &domains.pulse_engine, None).await;
        assert!(
            busy_while_waiting.contains(&rule_id),
            "waiting workflow run must mark rule busy"
        );

        sqlx::query("UPDATE workflow_runs SET status = 'completed' WHERE id = ?")
            .bind(run_id)
            .execute(&domains.pool)
            .await
            .expect("update run to completed");
        let busy_after_complete =
            compute_busy_pulse_rule_ids_with(&domains.pool, &domains.pulse_engine, None).await;
        assert!(
            !busy_after_complete.contains(&rule_id),
            "completed workflow run must not mark rule busy"
        );
    }
}
