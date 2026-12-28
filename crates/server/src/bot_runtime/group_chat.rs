use super::*;

impl BotRuntime {
    /// Drops any active sequential round state for `group_id` (e.g. on group deletion).
    pub async fn clear_active_group_round(&self, group_id: &str) {
        self.active_group_rounds.write().await.remove(group_id);
    }

    pub(super) async fn load_group_round_robin_cursor(&self, group_id: &str) -> usize {
        if let Ok(map) = self.group_round_cursors.lock()
            && let Some(&cursor) = map.get(group_id)
        {
            return cursor;
        }
        if ensure_migration_state_table(&self.pool).await.is_ok() {
            let cursor_key = format!("{GROUP_RR_CURSOR_KEY_PREFIX}{group_id}");
            if let Ok(Some(mapping)) =
                get_migration_mapping(&self.pool, MigrationEntityKind::Group, &cursor_key).await
                && let Some(cursor) = mapping.metadata_json.get("cursor").and_then(Value::as_u64)
            {
                let cursor_usize = cursor as usize;
                if let Ok(mut map) = self.group_round_cursors.lock() {
                    map.insert(group_id.to_string(), cursor_usize);
                }
                return cursor_usize;
            }
        }
        0
    }

    pub(super) async fn persist_group_round_robin_cursor(&self, group_id: &str, cursor: usize) {
        if let Ok(mut map) = self.group_round_cursors.lock() {
            map.insert(group_id.to_string(), cursor);
        }
        if ensure_migration_state_table(&self.pool).await.is_ok() {
            let cursor_key = format!("{GROUP_RR_CURSOR_KEY_PREFIX}{group_id}");
            let metadata = json!({
                "kind": "group_rr_cursor",
                "cursor": cursor,
            });
            if let Err(error) = upsert_migration_mapping(
                &self.pool,
                MigrationEntityKind::Group,
                &cursor_key,
                group_id,
                None,
                &metadata,
            )
            .await
            {
                tracing::warn!(
                    group_id = %group_id,
                    cursor,
                    %error,
                    "failed to persist group round-robin cursor"
                );
            }
        }
    }

    /// Routes a Group chat message sequentially using `GroupRoundScheduler` (respecting
    /// `@mentions` and `group.governance_mode`), dispatching only the first active seat
    /// initially and advancing subsequent seats/handoffs as each turn settles.
    pub async fn send_group_chat_message(
        &self,
        group_id: &str,
        content: &str,
        sender_name: Option<&str>,
    ) -> BotResult<GroupChatSendResult> {
        self.send_group_chat_message_with_attachments(
            group_id,
            content,
            sender_name,
            Vec::new(),
            Vec::new(),
        )
        .await
    }

    /// Routes a Group chat message with optional multimodal `images` and `file_refs` using
    /// sequential `GroupRoundScheduler` orchestration in isolated per-`(group_id, bot_id)`
    /// conversations.
    pub async fn send_group_chat_message_with_attachments(
        &self,
        group_id: &str,
        content: &str,
        sender_name: Option<&str>,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
    ) -> BotResult<GroupChatSendResult> {
        self.send_group_chat_message_inner(group_id, content, sender_name, None, images, file_refs)
            .await
    }

    pub(super) async fn send_group_chat_message_inner(
        &self,
        group_id: &str,
        content: &str,
        sender_name: Option<&str>,
        sender_bot_id: Option<&str>,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
    ) -> BotResult<GroupChatSendResult> {
        let trimmed = content.trim();
        if trimmed.is_empty() && images.is_empty() && file_refs.is_empty() {
            return Err(BotError::InvalidInput(
                "group message content cannot be empty".to_string(),
            ));
        }

        let detail = self.groups.get_group(group_id).await?;
        if detail.group.status != BotStatus::Active {
            return Err(BotError::InvalidInput(format!(
                "group `{}` is {} and cannot accept new messages",
                detail.group.id,
                detail.group.status.as_str()
            )));
        }
        let all_active_roster: Vec<_> = self
            .groups
            .load_group_roster(group_id)
            .await?
            .into_iter()
            .filter(|member| member.active)
            .collect();
        if all_active_roster.is_empty() {
            return Err(BotError::InvalidInput(format!(
                "group `{}` has no active member bots",
                detail.group.id
            )));
        }
        // When a member Bot posts into its own group via cross-space CLI without explicitly
        // mentioning itself, exclude the sender from the scheduling roster if other active
        // members exist so the Bot doesn't wake itself up in a loop.
        let roster = if let Some(sender_id) = sender_bot_id
            && all_active_roster.len() > 1
            && let Some(sender_member) = all_active_roster
                .iter()
                .find(|m| m.seat.bot_id() == sender_id)
        {
            let explicitly_mentioned_self =
                space_collab::contains_bot_mention(trimmed, &sender_member.name)
                    || space_collab::contains_bot_mention(trimmed, sender_id);
            if explicitly_mentioned_self {
                all_active_roster
            } else {
                all_active_roster
                    .into_iter()
                    .filter(|m| m.seat.bot_id() != sender_id)
                    .collect()
            }
        } else {
            all_active_roster
        };

        let initial_cursor = self.load_group_round_robin_cursor(&detail.group.id).await;
        let mut scheduler = GroupRoundScheduler::new(
            detail.group.id.clone(),
            GroupRoundPolicy::new(detail.group.governance_mode),
            roster,
        )
        .with_round_robin_cursor(initial_cursor);
        let plan = scheduler.on_user_message(trimmed);
        self.persist_group_round_robin_cursor(&detail.group.id, scheduler.round_robin_cursor())
            .await;

        let mut seen = HashSet::new();
        let mut routed_bot_ids = Vec::new();
        for scheduled in &plan.queue {
            let bot_id = scheduled.seat.bot_id().to_string();
            if seen.insert(bot_id.clone()) {
                routed_bot_ids.push(bot_id);
            }
        }
        if routed_bot_ids.is_empty()
            && let Some(active) = &plan.active_turn
        {
            routed_bot_ids.push(active.seat.bot_id().to_string());
        }

        let charter = self.read_group_charter(&detail.group.id).await?;
        let charter_excerpt = {
            let trimmed_charter = charter.content.trim();
            if trimmed_charter.is_empty() {
                None
            } else if trimmed_charter.chars().count() > GROUP_CHARTER_PROMPT_MAX_CHARS {
                Some(format!(
                    "{}…",
                    short_prefix(trimmed_charter, GROUP_CHARTER_PROMPT_MAX_CHARS)
                ))
            } else {
                Some(trimmed_charter.to_string())
            }
        };

        let sender_label = sender_name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("User")
            .to_string();

        let active_session = self.resolve_active_group_session(&detail.group.id).await?;
        let extra_session_id: Option<String> = if active_session.is_primary {
            None
        } else {
            Some(active_session.id.clone())
        };

        let message_id = Uuid::new_v4().to_string();
        let mut dispatched_turns = Vec::new();
        let mut active_slot: Option<ActiveGroupTurnSlot> = None;
        let mut last_dispatch_error: Option<BotError> = None;

        // Hold the active rounds write guard across initial dispatch + DB insert so the
        // `conversation-after-turn` bridge cannot observe turn completion before round state
        // and message row are recorded.
        let persisted = {
            let mut active_rounds = self.active_group_rounds.write().await;
            let prior_round_slot = active_rounds
                .get(&detail.group.id)
                .and_then(|state| state.active_slot.clone());

            let mut candidate_turn = plan.active_turn;
            while let Some(scheduled) = candidate_turn.take() {
                let bot_id = scheduled.seat.bot_id().to_string();
                let bot_name = scheduler
                    .member_by_seat(&scheduled.seat)
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| bot_id.clone());
                let ui_language =
                    resolve_dimo_ui_language_from_settings(&self.data_dir.join("settings.json"))
                        .await;
                let prompt = format_group_turn_prompt_with_language(
                    &detail.group.name,
                    &detail.group.id,
                    detail.group.governance_mode,
                    scheduled.round_number,
                    &sender_label,
                    charter_excerpt.as_deref(),
                    trimmed,
                    &[],
                    None,
                    ui_language,
                );
                let origin = CollaborationSpaceOrigin {
                    space_id: detail.group.id.clone(),
                    thread_kind: "group".to_string(),
                    sender_kind: "user".to_string(),
                    sender_nickname: sender_label.clone(),
                    sender_conversation_id: None,
                    sender_member_id: None,
                };
                match self
                    .send_bot_group_chat_turn(
                        &detail.group.id,
                        extra_session_id.as_deref(),
                        &bot_id,
                        &prompt,
                        Some(trimmed.to_string()),
                        images.clone(),
                        file_refs.clone(),
                        origin,
                        "group_v2_chat",
                    )
                    .await
                {
                    Ok(dispatched) => {
                        let sent = dispatched.result;
                        let conv_uuid = Uuid::parse_str(&sent.conversation_id).map_err(|err| {
                            BotError::Internal(anyhow::anyhow!(
                                "invalid group conversation_id `{}`: {err}",
                                sent.conversation_id
                            ))
                        })?;
                        let mut ignore_turn_ids = dispatched.prior_active_turn_ids;
                        if let Some(ref prev_slot) = prior_round_slot
                            && prev_slot.conversation_id == conv_uuid
                        {
                            if let Some(prev_tid) = prev_slot.turn_id
                                && !ignore_turn_ids.contains(&prev_tid)
                            {
                                ignore_turn_ids.push(prev_tid);
                            }
                            for prev_ignored in &prev_slot.ignore_turn_ids {
                                if !ignore_turn_ids.contains(prev_ignored) {
                                    ignore_turn_ids.push(*prev_ignored);
                                }
                            }
                        }
                        if let Some(exact_tid) = dispatched.exact_turn_id {
                            ignore_turn_ids.retain(|tid| *tid != exact_tid);
                        }
                        dispatched_turns.push(GroupChatDispatchedTurn {
                            bot_id: sent.bot_id.clone(),
                            conversation_id: sent.conversation_id,
                            turn_id: sent.turn_id,
                            fallback_content: None,
                            fallback_sender_name: None,
                        });
                        active_slot = Some(ActiveGroupTurnSlot {
                            conversation_id: conv_uuid,
                            turn_id: dispatched.exact_turn_id,
                            queued_input_id: dispatched.queued_input_id,
                            ignore_turn_ids,
                            seat: scheduled.seat,
                            bot_id,
                            bot_name,
                            seat_index: scheduled.ordinal,
                            round_number: scheduled.round_number,
                        });
                        break;
                    }
                    Err(error) => {
                        tracing::warn!(
                            group_id = %detail.group.id,
                            bot_id = %bot_id,
                            %error,
                            "failed to dispatch initial sequential group chat turn; skipping seat"
                        );
                        last_dispatch_error = Some(error);
                        match scheduler.skip_turn(
                            &scheduled.seat,
                            Some("dispatch failed for initial seat".to_string()),
                        ) {
                            Ok(RoundAdvance::NextTurn { turn }) => {
                                candidate_turn = Some(turn);
                            }
                            Ok(RoundAdvance::NextRoundStarted { active_turn, .. }) => {
                                candidate_turn = Some(active_turn);
                            }
                            Ok(RoundAdvance::EscalatedToSupervisor { turn, .. }) => {
                                candidate_turn = Some(turn);
                            }
                            Ok(
                                RoundAdvance::RoundCompleted { .. } | RoundAdvance::Halted { .. },
                            )
                            | Err(_) => break,
                        }
                    }
                }
            }

            if dispatched_turns.is_empty()
                && let Some(err) = last_dispatch_error
            {
                return Err(err);
            }

            let persisted = GroupChatMessageV2Db::insert(
                &self.pool,
                NewGroupChatMessageV2Row {
                    id: message_id.clone(),
                    group_id: detail.group.id.clone(),
                    session_id: Some(active_session.id.clone()),
                    sender_name: Some(sender_label.clone()),
                    content: trimmed.to_string(),
                    routed_bot_ids: routed_bot_ids.clone(),
                    dispatched_turns: dispatched_turns.clone(),
                },
            )
            .await
            .map_err(BotError::from)?;

            if !active_session.is_primary
                && active_session
                    .name
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
            {
                if let Some(auto_title) =
                    format_single_line_preview(trimmed, SESSION_AUTO_TITLE_MAX_CHARS)
                {
                    let _ = GroupChatSessionV2Db::update_name(
                        &self.pool,
                        &active_session.id,
                        Some(&auto_title),
                    )
                    .await;
                } else {
                    let _ = GroupChatSessionV2Db::touch_updated_at(&self.pool, &active_session.id)
                        .await;
                }
            } else {
                let _ =
                    GroupChatSessionV2Db::touch_updated_at(&self.pool, &active_session.id).await;
            }

            if active_slot.is_some() && scheduler.state() == RoundState::Active {
                active_rounds.insert(
                    detail.group.id.clone(),
                    ActiveGroupRoundState {
                        group_id: detail.group.id.clone(),
                        session_id: extra_session_id,
                        group_name: detail.group.name.clone(),
                        governance_mode: detail.group.governance_mode,
                        message_id: persisted.id.clone(),
                        sender_label,
                        original_message: trimmed.to_string(),
                        charter_excerpt,
                        images,
                        file_refs,
                        scheduler,
                        active_slot,
                        routed_bot_ids: routed_bot_ids.clone(),
                        dispatched_turns: dispatched_turns.clone(),
                        prior_replies: Vec::new(),
                    },
                );
            } else {
                active_rounds.remove(&detail.group.id);
            }

            persisted
        };

        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });

        Ok(GroupChatSendResult {
            group_id: detail.group.id,
            message_id: Some(persisted.id),
            created_at: Some(persisted.created_at),
            routed_bot_ids,
            dispatched_turns,
        })
    }

    /// Advances an active sequential `GroupRoundScheduler` cycle when a tracked group Bot
    /// turn finishes (completed, `[PASS]` skipped, failed, or bot-to-bot `@mention` handoff).
    pub(crate) async fn handle_group_round_after_turn_event(&self, event: &AfterTurnEvent) {
        let reconciled_groups = bot_reply_router::reconcile_pending_group_wake_turns(
            &self.pool,
            &self.pending_group_wake_turns,
            event.conversation_id,
            event.turn_id,
        )
        .await;
        for gid in reconciled_groups {
            self.emit_event(BotHostEvent::GroupSpaceChanged { group_id: gid });
        }

        let matched = {
            let rounds = self.active_group_rounds.read().await;
            rounds.iter().find_map(|(group_id, state)| {
                let slot = state.active_slot.as_ref()?;
                if slot.conversation_id == event.conversation_id
                    && slot.allows_turn_id(event.turn_id)
                {
                    Some((group_id.clone(), slot.clone()))
                } else {
                    None
                }
            })
        };
        let Some((group_id, candidate_slot)) = matched else {
            return;
        };

        if candidate_slot.turn_id.is_none()
            && !queued_slot_matches_after_turn_event(&self.pool, &candidate_slot, event.turn_id)
                .await
        {
            return;
        }

        let normalized_status = event.status.trim().to_ascii_lowercase();
        let succeeded = match normalized_status.as_str() {
            "completed" | "done" => true,
            "failed" | "error" | "cancelled" | "canceled" => false,
            _ => return,
        };

        let reply_text = if succeeded {
            extract_assistant_reply_for_turn(&self.pool, event.conversation_id, event.turn_id).await
        } else {
            None
        };

        let mut rounds = self.active_group_rounds.write().await;
        let Some(state) = rounds.get_mut(&group_id) else {
            return;
        };
        let Some(completed_slot) = state.active_slot.clone() else {
            rounds.remove(&group_id);
            return;
        };
        // Re-verify in case a newer user message superseded this round while reading SQLite.
        if completed_slot.conversation_id != event.conversation_id
            || completed_slot.turn_id != candidate_slot.turn_id
            || completed_slot.queued_input_id != candidate_slot.queued_input_id
            || !completed_slot.allows_turn_id(event.turn_id)
        {
            return;
        }

        let mut turns_changed = false;
        if let Some(queued_id) = completed_slot.queued_input_id {
            let queued_id_str = queued_id.to_string();
            let resolved_turn_id = event.turn_id.to_string();
            if queued_id_str != resolved_turn_id {
                for dispatched in &mut state.dispatched_turns {
                    if dispatched.bot_id == completed_slot.bot_id
                        && dispatched.conversation_id == completed_slot.conversation_id.to_string()
                        && dispatched.turn_id == queued_id_str
                    {
                        dispatched.turn_id = resolved_turn_id.clone();
                        turns_changed = true;
                    }
                }
            }
        }

        let prev_cursor = state.scheduler.round_robin_cursor();
        let advance_result = if succeeded {
            if let Some(ref reply) = reply_text {
                let trimmed_reply = reply.trim();
                if !trimmed_reply.is_empty()
                    && !bots::group::is_skip_turn_declaration(trimmed_reply)
                {
                    state.prior_replies.push(GroupRoundReplyEntry {
                        bot_name: completed_slot.bot_name.clone(),
                        round_number: completed_slot.round_number,
                        reply_text: trimmed_reply.to_string(),
                    });
                }
                state.scheduler.complete_turn(&completed_slot.seat, reply)
            } else {
                state.scheduler.skip_turn(
                    &completed_slot.seat,
                    Some("empty assistant reply".to_string()),
                )
            }
        } else {
            let reason = event
                .error_message
                .clone()
                .or_else(|| event.stop_reason.clone())
                .unwrap_or_else(|| format!("group turn ended with status `{}`", event.status));
            state
                .scheduler
                .skip_turn(&completed_slot.seat, Some(reason))
        };

        let new_cursor = state.scheduler.round_robin_cursor();
        if new_cursor != prev_cursor {
            self.persist_group_round_robin_cursor(&group_id, new_cursor)
                .await;
        }

        let mut next_advance = match advance_result {
            Ok(advance) => advance,
            Err(error) => {
                tracing::warn!(
                    group_id = %group_id,
                    bot_id = %completed_slot.bot_id,
                    %error,
                    "failed to advance GroupRoundScheduler; cleaning up active round"
                );
                let persisted_on_err = if turns_changed {
                    Some((
                        state.message_id.clone(),
                        state.routed_bot_ids.clone(),
                        state.dispatched_turns.clone(),
                    ))
                } else {
                    None
                };
                rounds.remove(&group_id);
                drop(rounds);
                if let Some((message_id, routed_bot_ids, dispatched_turns)) = persisted_on_err {
                    let _ = update_group_chat_message_turns(
                        &self.pool,
                        &message_id,
                        &routed_bot_ids,
                        &dispatched_turns,
                    )
                    .await;
                }
                self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
                return;
            }
        };

        let mut should_remove = false;

        if matches!(
            self.groups.get_group(&group_id).await,
            Ok(ref detail) if detail.group.status != BotStatus::Active
        ) {
            should_remove = true;
        }

        while !should_remove {
            let (next_turn, escalation_reason, is_handoff): (ScheduledTurn, Option<String>, bool) =
                match next_advance {
                    RoundAdvance::NextTurn { turn } => (turn, None, false),
                    RoundAdvance::NextRoundStarted {
                        active_turn, queue, ..
                    } => {
                        for slot in &queue {
                            let bid = slot.seat.bot_id().to_string();
                            if !state.routed_bot_ids.contains(&bid) {
                                state.routed_bot_ids.push(bid);
                            }
                        }
                        (active_turn, None, true)
                    }
                    RoundAdvance::EscalatedToSupervisor { turn, reason, .. } => {
                        let bid = turn.seat.bot_id().to_string();
                        if !state.routed_bot_ids.contains(&bid) {
                            state.routed_bot_ids.push(bid);
                        }
                        (turn, Some(reason), true)
                    }
                    RoundAdvance::RoundCompleted { .. } | RoundAdvance::Halted { .. } => {
                        should_remove = true;
                        break;
                    }
                };

            let bot_id = next_turn.seat.bot_id().to_string();
            let bot_name = state
                .scheduler
                .member_by_seat(&next_turn.seat)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| bot_id.clone());
            let ui_language =
                resolve_dimo_ui_language_from_settings(&self.data_dir.join("settings.json")).await;
            let prompt = format_group_turn_prompt_with_language(
                &state.group_name,
                &state.group_id,
                state.governance_mode,
                next_turn.round_number,
                &state.sender_label,
                state.charter_excerpt.as_deref(),
                &state.original_message,
                &state.prior_replies,
                escalation_reason.as_deref(),
                ui_language,
            );
            let origin = if is_handoff {
                CollaborationSpaceOrigin {
                    space_id: state.group_id.clone(),
                    thread_kind: "group".to_string(),
                    sender_kind: "member".to_string(),
                    sender_nickname: completed_slot.bot_name.clone(),
                    sender_conversation_id: Some(completed_slot.conversation_id.to_string()),
                    sender_member_id: Some(completed_slot.bot_id.clone()),
                }
            } else {
                CollaborationSpaceOrigin {
                    space_id: state.group_id.clone(),
                    thread_kind: "group".to_string(),
                    sender_kind: "user".to_string(),
                    sender_nickname: state.sender_label.clone(),
                    sender_conversation_id: None,
                    sender_member_id: None,
                }
            };
            let (turn_images, turn_file_refs) = if is_handoff {
                (Vec::new(), Vec::new())
            } else {
                (state.images.clone(), state.file_refs.clone())
            };

            match self
                .send_bot_group_chat_turn(
                    &state.group_id,
                    state.session_id.as_deref(),
                    &bot_id,
                    &prompt,
                    Some(state.original_message.clone()),
                    turn_images,
                    turn_file_refs,
                    origin,
                    if is_handoff {
                        "group_v2_handoff"
                    } else {
                        "group_v2_chat"
                    },
                )
                .await
            {
                Ok(dispatched) => {
                    let sent = dispatched.result;
                    if let Ok(conv_uuid) = Uuid::parse_str(&sent.conversation_id) {
                        let mut ignore_turn_ids = dispatched.prior_active_turn_ids;
                        if completed_slot.conversation_id == conv_uuid
                            && !ignore_turn_ids.contains(&event.turn_id)
                        {
                            ignore_turn_ids.push(event.turn_id);
                        }
                        if let Some(exact_tid) = dispatched.exact_turn_id {
                            ignore_turn_ids.retain(|tid| *tid != exact_tid);
                        }
                        if !state.routed_bot_ids.contains(&bot_id) {
                            state.routed_bot_ids.push(bot_id.clone());
                        }
                        state.dispatched_turns.push(GroupChatDispatchedTurn {
                            bot_id: sent.bot_id,
                            conversation_id: sent.conversation_id,
                            turn_id: sent.turn_id,
                            fallback_content: None,
                            fallback_sender_name: None,
                        });
                        state.active_slot = Some(ActiveGroupTurnSlot {
                            conversation_id: conv_uuid,
                            turn_id: dispatched.exact_turn_id,
                            queued_input_id: dispatched.queued_input_id,
                            ignore_turn_ids,
                            seat: next_turn.seat,
                            bot_id,
                            bot_name,
                            seat_index: next_turn.ordinal,
                            round_number: next_turn.round_number,
                        });
                        turns_changed = true;
                        break;
                    } else {
                        should_remove = true;
                        break;
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        group_id = %state.group_id,
                        bot_id = %bot_id,
                        %error,
                        "failed to dispatch sequential follow-up group turn; skipping seat"
                    );
                    match state
                        .scheduler
                        .skip_turn(&next_turn.seat, Some(format!("dispatch failed: {error}")))
                    {
                        Ok(advance) => {
                            next_advance = advance;
                        }
                        Err(_) => {
                            should_remove = true;
                            break;
                        }
                    }
                }
            }
        }

        let persisted_update = if turns_changed {
            Some((
                state.message_id.clone(),
                state.routed_bot_ids.clone(),
                state.dispatched_turns.clone(),
            ))
        } else {
            None
        };

        if should_remove {
            rounds.remove(&group_id);
        }
        drop(rounds);

        if let Some((message_id, routed_bot_ids, dispatched_turns)) = persisted_update
            && let Err(error) = update_group_chat_message_turns(
                &self.pool,
                &message_id,
                &routed_bot_ids,
                &dispatched_turns,
            )
            .await
        {
            tracing::warn!(
                group_id = %group_id,
                message_id = %message_id,
                %error,
                "failed to persist updated dispatched_turns for sequential group round"
            );
        }

        self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
    }

    /// Removes a Bot from all GroupSpaces it belongs to, clearing active group rounds,
    /// syncing each group's `group.json`, promoting a replacement leader when needed, and
    /// broadcasting `GroupSpaceChanged` so no stale memberships remain after Bot deletion.
    pub async fn remove_bot_from_all_groups(&self, bot_id: &str) -> BotResult<usize> {
        let rows =
            sqlx::query("SELECT DISTINCT group_id FROM group_memberships_v2 WHERE bot_id = ?")
                .bind(bot_id)
                .fetch_all(&self.pool)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let mut removed = 0usize;
        for row in rows {
            if let Ok(group_id) = row.try_get::<String, _>("group_id") {
                self.clear_active_group_round(&group_id).await;
                match self.groups.remove_membership(&group_id, bot_id).await {
                    Ok(true) => removed += 1,
                    Ok(false) => {}
                    Err(error) => {
                        tracing::warn!(
                            group_id = %group_id,
                            bot_id = %bot_id,
                            %error,
                            "failed to remove deleted bot via GroupService; falling back to direct DB deletion"
                        );
                        match db::models::bot_v2::GroupMembershipV2Db::delete(
                            &self.pool, &group_id, bot_id,
                        )
                        .await
                        {
                            Ok(true) => {
                                removed += 1;
                                self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
                            }
                            Ok(false) => {}
                            Err(db_err) => {
                                tracing::warn!(
                                    group_id = %group_id,
                                    bot_id = %bot_id,
                                    error = %db_err,
                                    "fallback DB deletion of group_memberships_v2 row also failed"
                                );
                            }
                        }
                    }
                }
            }
        }
        Ok(removed)
    }
}
