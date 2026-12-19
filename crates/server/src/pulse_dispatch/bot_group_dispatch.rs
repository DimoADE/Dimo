use super::*;

impl ServerApplicationDomains {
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

    pub(super) async fn ensure_bot_global_default_agent_seeded(&self) {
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
            fallback_content: None,
            fallback_sender_name: None,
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
