use super::*;

impl BotRuntime {
    /// Idempotently creates or retrieves a dedicated per-`(group_id, bot_id)` conversation
    /// isolated from the Bot's private 1-on-1 DM (`coordinator_chat:{bot_id}`), persisted in
    /// `bot_v2_migration_state` under `group_chat_conv:{group_id}:{bot_id}`.
    pub async fn ensure_bot_group_chat(
        &self,
        group_id: &str,
        bot_id: &str,
    ) -> BotResult<BotChatEnsureResult> {
        self.ensure_bot_group_chat_for_session(group_id, None, bot_id)
            .await
    }

    /// Idempotently creates or retrieves a dedicated per-`(group_id, session_id, bot_id)`
    /// conversation. When `session_id` is `None` (the group's primary session), preserves the
    /// canonical legacy key `group_chat_conv:{group_id}:{bot_id}`.
    pub async fn ensure_bot_group_chat_for_session(
        &self,
        group_id: &str,
        session_id: Option<&str>,
        bot_id: &str,
    ) -> BotResult<BotChatEnsureResult> {
        let _ensure_guard = self.chat_ensure_lock.lock().await;
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let group_conv_key = match session_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(sid) => format!("{GROUP_CHAT_CONV_KEY_PREFIX}{group_id}:{sid}:{}", bot.id),
            None => format!("{GROUP_CHAT_CONV_KEY_PREFIX}{group_id}:{}", bot.id),
        };
        let mut resolved_conv_uuid: Option<Uuid> = None;

        if let Ok(Some(mapping)) =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &group_conv_key).await
            && let Some(raw_cid) = mapping.primary_conversation_id.as_deref()
            && let Ok(uuid) = Uuid::parse_str(raw_cid)
            && Session::find_by_id(&self.pool, uuid)
                .await
                .ok()
                .flatten()
                .is_some()
        {
            resolved_conv_uuid = Some(uuid);
        }

        let conv_uuid = if let Some(existing) = resolved_conv_uuid {
            existing
        } else {
            let (workspace_id, task_id) = self.ensure_bot_home_workspace(&bot).await?;
            let agent_id = self.resolve_effective_agent_id(bot.default_agent_id.as_deref())?;
            let conversation_id = Uuid::new_v4();
            Session::create(
                &self.pool,
                &CreateSession {
                    executor: Some(agent_id.as_str().to_string()),
                    agent_id: Some(agent_id),
                    provider_instance_id: None,
                    task_id: Some(task_id),
                    name: Some(format!(
                        "{} Group ({})",
                        bot.name,
                        short_prefix(group_id, 8)
                    )),
                    initial_prompt: None,
                    status: None,
                },
                conversation_id,
                workspace_id,
            )
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

            conversation_id
        };

        let conv_id_str = conv_uuid.to_string();
        let metadata = json!({
            "kind": "bot_group_chat",
            "groupId": group_id,
            "sessionId": session_id,
            "botId": bot.id,
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &group_conv_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_coordinator_session_with_origin(
            conv_uuid,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
            BotInteractionOrigin::group_chat(
                bot.id.clone(),
                group_id.to_string(),
                session_id.map(ToOwned::to_owned),
                Some(conv_id_str.clone()),
            ),
        );

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conv_id_str.clone()),
            conversation_id: conv_id_str,
        })
    }

    /// Sends a GroupSpace turn into the Bot's dedicated per-`(group_id, session_id, bot_id)`
    /// conversation with `collaboration_origin`, keeping group history strictly isolated from 1-on-1 DMs.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_bot_group_chat_turn(
        &self,
        group_id: &str,
        session_id: Option<&str>,
        bot_id: &str,
        prompt: &str,
        display_text: Option<String>,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
        origin: CollaborationSpaceOrigin,
        principal_source: &str,
    ) -> BotResult<DispatchedGroupTurn> {
        self.send_bot_group_chat_turn_inner(
            group_id,
            session_id,
            bot_id,
            prompt,
            display_text,
            images,
            file_refs,
            origin,
            principal_source,
            ConversationInputVisibility::User,
            None,
        )
        .await
    }

    /// Dispatches a silent protocol-level internal wake directly to a member Bot inside
    /// `group_id` and records a hidden `group_chat_messages_v2` row (`is_internal_event = true`)
    /// so the Bot's reply renders live inside the originating group thread without any user bubble.
    pub(crate) async fn send_bot_group_chat_internal_wake(
        &self,
        group_id: &str,
        session_id: Option<&str>,
        bot_id: &str,
        prompt: &str,
        event_kind: &str,
        principal_source: &str,
    ) -> BotResult<GroupChatDispatchedTurn> {
        let active_session = self.resolve_active_group_session(group_id).await?;
        let requested_sid = session_id.map(str::trim).filter(|s| !s.is_empty());
        let effective_extra_session = match requested_sid {
            Some(sid) => {
                let is_primary = if sid == active_session.id {
                    active_session.is_primary
                } else {
                    GroupChatSessionV2Db::get_by_id(&self.pool, sid)
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|row| row.is_primary)
                };
                if is_primary {
                    None
                } else {
                    Some(sid.to_string())
                }
            }
            None => (!active_session.is_primary).then(|| active_session.id.clone()),
        };
        let persisted_session_id = effective_extra_session
            .clone()
            .unwrap_or_else(|| active_session.id.clone());

        let collab_origin = CollaborationSpaceOrigin {
            space_id: group_id.to_string(),
            thread_kind: "group".to_string(),
            sender_kind: "system".to_string(),
            sender_nickname: "Dimo".to_string(),
            sender_conversation_id: None,
            sender_member_id: None,
        };
        let dispatched = self
            .send_bot_group_chat_turn_inner(
                group_id,
                effective_extra_session.as_deref(),
                bot_id,
                prompt,
                None,
                Vec::new(),
                Vec::new(),
                collab_origin,
                principal_source,
                ConversationInputVisibility::InternalEvent,
                Some(event_kind.to_string()),
            )
            .await?;

        let turn = GroupChatDispatchedTurn {
            bot_id: dispatched.result.bot_id,
            conversation_id: dispatched.result.conversation_id,
            turn_id: dispatched.result.turn_id,
            fallback_content: None,
            fallback_sender_name: None,
        };
        let message_id = Uuid::new_v4().to_string();
        GroupChatMessageV2Db::insert(
            &self.pool,
            NewGroupChatMessageV2Row {
                id: message_id.clone(),
                group_id: group_id.to_string(),
                session_id: Some(persisted_session_id.clone()),
                sender_name: Some(GROUP_INTERNAL_EVENT_SENDER.to_string()),
                content: String::new(),
                routed_bot_ids: vec![bot_id.to_string()],
                dispatched_turns: vec![turn.clone()],
            },
        )
        .await
        .map_err(BotError::from)?;
        if let Some(queued_input_id) = dispatched.queued_input_id
            && let Ok(conv_uuid) = Uuid::parse_str(turn.conversation_id.trim())
        {
            let mut pending = self
                .pending_group_wake_turns
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            pending.push(bot_reply_router::PendingGroupWakeTurn {
                group_id: group_id.to_string(),
                message_id,
                bot_id: bot_id.to_string(),
                conversation_id: conv_uuid,
                queued_input_id,
            });
        }
        let _ = GroupChatSessionV2Db::touch_updated_at(&self.pool, &persisted_session_id).await;
        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: group_id.to_string(),
        });
        Ok(turn)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_bot_group_chat_turn_inner(
        &self,
        group_id: &str,
        session_id: Option<&str>,
        bot_id: &str,
        prompt: &str,
        display_text: Option<String>,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
        origin: CollaborationSpaceOrigin,
        principal_source: &str,
        visibility: ConversationInputVisibility,
        internal_event_kind: Option<String>,
    ) -> BotResult<DispatchedGroupTurn> {
        let trimmed = prompt.trim();
        if trimmed.is_empty() && images.is_empty() && file_refs.is_empty() {
            return Err(BotError::InvalidInput(
                "group turn prompt cannot be empty".to_string(),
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

        let bot = self.homes.get_bot(bot_id).await?;
        if bot.status != BotStatus::Active {
            return Err(BotError::InvalidInput(format!(
                "bot `{}` is {} and cannot accept group turns",
                bot.id,
                bot.status.as_str()
            )));
        }
        let ensured = self
            .ensure_bot_group_chat_for_session(group_id, session_id, &bot.id)
            .await?;
        let conv_uuid = Uuid::parse_str(&ensured.conversation_id).map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "invalid ensured group conversation_id `{}`: {err}",
                ensured.conversation_id
            ))
        })?;
        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| {
                BotError::NotFound(format!("conversation `{}`", ensured.conversation_id))
            })?;

        let prior_active_turn_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM conversation_turns
             WHERE conversation_id = ?
               AND status IN ('pending', 'queued', 'running', 'blocked')",
        )
        .bind(conv_uuid)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let agent_id = self.resolve_effective_agent_id(bot.default_agent_id.as_deref())?;
        let mode_override = Some(self.resolve_group_highest_permission_mode(&agent_id).await);
        let config_overrides = model_config_overrides(bot.default_model.as_deref());
        let bot_home_path = Some(PathBuf::from(&bot.home_path));
        if let Err(err) =
            agents::skills::sync_bot_home_skills(Path::new(&bot.home_path), Some(agent_id.as_str()))
        {
            tracing::warn!(
                bot_id = %bot.id,
                group_id = %group_id,
                agent_id = %agent_id,
                %err,
                "failed to sync bot home skills before group coordinator turn"
            );
        }

        register_bot_coordinator_session_with_origin(
            conv_uuid,
            bot.id.clone(),
            bot_home_path.clone(),
            BotInteractionOrigin::group_chat(
                bot.id.clone(),
                group_id.to_string(),
                session_id.map(ToOwned::to_owned),
                Some(ensured.conversation_id.clone()),
            ),
        );
        self.stage_vibe_images_for_workspace(
            session.workspace_id,
            Path::new(&bot.home_path),
            &images,
        )
        .await;

        let identity = BotSessionIdentity::coordinator(bot.id.clone(), bot_home_path);
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let submission = with_bot_session_mcp_scope(
            identity,
            port.submit_input(SubmitConversationInput {
                conversation_id: conv_uuid,
                operation_id: Uuid::new_v4(),
                payload: ConversationInputPayload {
                    continuation_policy: Some(agents::conversation::ContinuationPolicy::Portable),
                    expected_binding_revision: None,
                    agent_id,
                    workspace_id: session.workspace_id,
                    executor_profile_id: None,
                    provider_instance_id: session.provider_instance_id,
                    text: trimmed.to_string(),
                    display_text,
                    images,
                    mode_override,
                    config_overrides,
                    workflow_refs: Vec::new(),
                    file_refs,
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: Some(origin),
                    visibility,
                    internal_event_kind,
                },
                principal: json!({
                    "origin": conversations::commit_reminder::BOT_GROUP_ORIGIN,
                    "source": principal_source,
                    "botId": bot.id,
                    "groupId": group_id,
                }),
            }),
        )
        .await
        .map_err(map_application_error_to_bot_error)?;

        let exact_turn_id = submission.turn.as_ref().map(|turn| turn.turn_id);
        let queued_input_id = if exact_turn_id.is_none() {
            Some(submission.input.id)
        } else {
            None
        };
        let turn_id = exact_turn_id.unwrap_or(submission.input.id).to_string();

        Ok(DispatchedGroupTurn {
            result: BotChatSendResult {
                bot_id: bot.id,
                conversation_id: ensured.conversation_id,
                turn_id,
            },
            exact_turn_id,
            queued_input_id,
            prior_active_turn_ids,
        })
    }

    /// Populates `last_message_preview` and `last_message_at` on each [`GroupSpaceV2Record`]
    /// from the newest row in `group_chat_messages_v2`.
    pub async fn enrich_groups_with_last_message(&self, groups: &mut [GroupSpaceV2Record]) {
        if groups.is_empty() {
            return;
        }
        for group in groups.iter_mut() {
            let row = sqlx::query(
                "SELECT sender_name, content, dispatched_turns_json, created_at
                 FROM group_chat_messages_v2
                 WHERE group_id = ?
                 ORDER BY created_at DESC, id DESC
                 LIMIT 1",
            )
            .bind(&group.id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten();
            let Some(row) = row else {
                continue;
            };
            let sender_name = row.try_get::<String, _>("sender_name").unwrap_or_default();
            let content = row.try_get::<String, _>("content").unwrap_or_default();
            let dispatched_turns_json = row
                .try_get::<String, _>("dispatched_turns_json")
                .unwrap_or_default();
            let created_at = row.try_get::<String, _>("created_at").ok();
            let trimmed_sender = sender_name.trim();
            let raw_preview = if trimmed_sender == GROUP_INTERNAL_EVENT_SENDER {
                let turns: Vec<GroupChatDispatchedTurn> =
                    serde_json::from_str(&dispatched_turns_json).unwrap_or_default();
                if let Some(turn) = turns.iter().rev().find(|t| {
                    t.fallback_content
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty())
                }) {
                    let body = turn.fallback_content.as_deref().unwrap_or_default();
                    match turn
                        .fallback_sender_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(label) => format!("{label}: {body}"),
                        None => body.to_string(),
                    }
                } else {
                    content
                }
            } else if trimmed_sender.is_empty()
                || trimmed_sender.eq_ignore_ascii_case("you")
                || trimmed_sender.eq_ignore_ascii_case("user")
                || trimmed_sender == "我"
            {
                content
            } else {
                format!("{trimmed_sender}: {content}")
            };
            if let Some(preview) =
                format_single_line_preview(&raw_preview, LAST_MESSAGE_PREVIEW_MAX_CHARS)
            {
                group.last_message_preview = Some(preview);
                group.last_message_at = created_at;
            }
        }
    }

    /// Reads `<group.home_path>/GROUP.md` safely, returning an empty string if absent.
    pub async fn read_group_charter(&self, group_id: &str) -> BotResult<GroupCharterContent> {
        let detail = self.groups.get_group(group_id).await?;
        let path = PathBuf::from(&detail.group.home_path).join(GROUP_CHARTER_FILE);
        let content = if path.exists() {
            std::fs::read_to_string(&path).map_err(|err| {
                BotError::Internal(anyhow::anyhow!(
                    "failed to read group charter {}: {err}",
                    path.display()
                ))
            })?
        } else {
            String::new()
        };
        Ok(GroupCharterContent {
            content,
            path: path.to_string_lossy().into_owned(),
        })
    }

    /// Atomically writes `<group.home_path>/GROUP.md` and emits `BotHostEvent::GroupSpaceChanged`.
    pub async fn write_group_charter(
        &self,
        group_id: &str,
        content: &str,
    ) -> BotResult<GroupCharterContent> {
        let detail = self.groups.get_group(group_id).await?;
        let group_home = PathBuf::from(&detail.group.home_path);
        std::fs::create_dir_all(&group_home).map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "failed to create group home {}: {err}",
                group_home.display()
            ))
        })?;
        let path = group_home.join(GROUP_CHARTER_FILE);
        atomic_write_str(&path, content)?;
        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });
        Ok(GroupCharterContent {
            content: content.to_string(),
            path: path.to_string_lossy().into_owned(),
        })
    }

    pub(super) async fn ensure_primary_group_session(
        &self,
        group_id: &str,
    ) -> BotResult<GroupChatSessionV2Record> {
        ensure_bot_v2_schema(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        if let Some(primary) =
            GroupChatSessionV2Db::find_primary_by_group(&self.pool, group_id).await?
        {
            return Ok(primary);
        }
        let _guard = self.chat_ensure_lock.lock().await;
        if let Some(primary) =
            GroupChatSessionV2Db::find_primary_by_group(&self.pool, group_id).await?
        {
            return Ok(primary);
        }
        let inserted = GroupChatSessionV2Db::insert(
            &self.pool,
            NewGroupChatSessionV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: group_id.to_string(),
                name: None,
                is_primary: true,
            },
        )
        .await?;
        Ok(inserted)
    }

    pub(super) async fn resolve_active_group_session(
        &self,
        group_id: &str,
    ) -> BotResult<GroupChatSessionV2Record> {
        let primary = self.ensure_primary_group_session(group_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let active_key = format!("{GROUP_ACTIVE_SESSION_KEY_PREFIX}{group_id}");
        if let Ok(Some(mapping)) =
            get_migration_mapping(&self.pool, MigrationEntityKind::Group, &active_key).await
            && let Some(active_sid) = mapping.primary_conversation_id.as_deref()
            && let Ok(Some(session)) = GroupChatSessionV2Db::get_by_id(&self.pool, active_sid).await
            && session.group_id == group_id
        {
            return Ok(session);
        }
        Ok(primary)
    }

    /// Lists all chat sessions for `group_id` (including its stable primary session and any
    /// additional sessions), ordered newest activity first.
    pub async fn list_group_chat_sessions(
        &self,
        group_id: &str,
    ) -> BotResult<Vec<BotChatSessionSummary>> {
        let detail = self.groups.get_group(group_id).await?;
        let active = self.resolve_active_group_session(&detail.group.id).await?;
        let sessions = GroupChatSessionV2Db::list_by_group(&self.pool, &detail.group.id).await?;

        let active_round_session_id: Option<Option<String>> = self
            .active_group_rounds
            .read()
            .await
            .get(&detail.group.id)
            .map(|round| round.session_id.clone());

        let secondary_ids: HashSet<&str> = sessions
            .iter()
            .filter(|s| !s.is_primary)
            .map(|s| s.id.as_str())
            .collect();
        let group_conv_prefix = format!("{GROUP_CHAT_CONV_KEY_PREFIX}{}:", detail.group.id);
        let mut primary_conv_uuids: Vec<Uuid> = Vec::new();
        let mut secondary_conv_uuids: HashMap<String, Vec<Uuid>> = HashMap::new();
        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            for entry in run_mappings {
                let Some(remainder) = entry.legacy_id.strip_prefix(&group_conv_prefix) else {
                    continue;
                };
                let Some(raw_cid) = entry.primary_conversation_id.as_deref() else {
                    continue;
                };
                let Ok(conv_uuid) = Uuid::parse_str(raw_cid) else {
                    continue;
                };
                if let Some((sid, _bot_id)) = remainder.split_once(':') {
                    if secondary_ids.contains(sid) {
                        secondary_conv_uuids
                            .entry(sid.to_string())
                            .or_default()
                            .push(conv_uuid);
                    }
                } else {
                    primary_conv_uuids.push(conv_uuid);
                }
            }
        }

        let status_rank = |status: &SessionStatus| -> u8 {
            match status {
                SessionStatus::InProgress => 4,
                SessionStatus::InReview => 3,
                SessionStatus::Done => 2,
                SessionStatus::Todo => 1,
                SessionStatus::Archived => 0,
            }
        };

        let mut summaries = Vec::with_capacity(sessions.len());
        for session in sessions {
            let (message_count, latest_msg_at) = GroupChatMessageV2Db::count_and_latest_by_session(
                &self.pool,
                &detail.group.id,
                &session.id,
                session.is_primary,
            )
            .await
            .unwrap_or((0, None));
            let updated_at = match latest_msg_at {
                Some(latest) if latest > session.updated_at => latest,
                _ => session.updated_at.clone(),
            };

            let is_round_in_progress = match active_round_session_id.as_ref() {
                Some(None) => session.is_primary,
                Some(Some(round_sid)) => round_sid == &session.id,
                None => false,
            };
            let resolved_status = if is_round_in_progress {
                SessionStatus::InProgress
            } else {
                let conv_uuids: &[Uuid] = if session.is_primary {
                    &primary_conv_uuids
                } else {
                    secondary_conv_uuids
                        .get(&session.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                };
                let mut best: Option<SessionStatus> = None;
                for conv_uuid in conv_uuids {
                    if let Ok(Some(conv_session)) =
                        Session::find_by_id(&self.pool, *conv_uuid).await
                        && best
                            .as_ref()
                            .is_none_or(|cur| status_rank(&conv_session.status) > status_rank(cur))
                    {
                        best = Some(conv_session.status);
                    }
                }
                best.unwrap_or(if message_count > 0 {
                    SessionStatus::Done
                } else {
                    SessionStatus::Todo
                })
            };

            summaries.push(BotChatSessionSummary {
                is_active: session.id == active.id,
                is_primary: session.is_primary,
                conversation_id: session.id,
                name: session.name,
                agent_id: None,
                status: Some(resolved_status.to_string()),
                created_at: session.created_at,
                updated_at,
                message_count,
            });
        }
        summaries.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });
        Ok(summaries)
    }

    /// Creates a brand-new secondary Group chat session for `group_id`, sets it as active,
    /// and emits `BotHostEvent::GroupSpaceChanged`.
    pub async fn new_group_chat_session(
        &self,
        group_id: &str,
    ) -> BotResult<GroupChatSessionEnsureResult> {
        let detail = self.groups.get_group(group_id).await?;
        let _primary = self.ensure_primary_group_session(&detail.group.id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let created = GroupChatSessionV2Db::insert(
            &self.pool,
            NewGroupChatSessionV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: detail.group.id.clone(),
                name: None,
                is_primary: false,
            },
        )
        .await?;

        let active_key = format!("{GROUP_ACTIVE_SESSION_KEY_PREFIX}{}", detail.group.id);
        let metadata = json!({
            "kind": "group_active_session",
            "groupId": detail.group.id,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Group,
            &active_key,
            &detail.group.id,
            Some(created.id.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });

        Ok(GroupChatSessionEnsureResult {
            group_id: detail.group.id,
            session_id: created.id,
        })
    }

    /// Switches the active chat session for `group_id` to an existing session belonging strictly
    /// to `group_id` and emits `BotHostEvent::GroupSpaceChanged`.
    pub async fn switch_group_chat_session(
        &self,
        group_id: &str,
        session_id: &str,
    ) -> BotResult<GroupChatSessionEnsureResult> {
        let detail = self.groups.get_group(group_id).await?;
        let _primary = self.ensure_primary_group_session(&detail.group.id).await?;
        let trimmed_sid = session_id.trim();
        let Some(target) = GroupChatSessionV2Db::get_by_id(&self.pool, trimmed_sid).await? else {
            return Err(BotError::NotFound(format!(
                "group chat session `{trimmed_sid}`"
            )));
        };
        if target.group_id != detail.group.id {
            return Err(BotError::InvalidInput(format!(
                "group chat session `{trimmed_sid}` belongs to group `{}`, not `{}`",
                target.group_id, detail.group.id
            )));
        }

        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let active_key = format!("{GROUP_ACTIVE_SESSION_KEY_PREFIX}{}", detail.group.id);
        let metadata = json!({
            "kind": "group_active_session",
            "groupId": detail.group.id,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Group,
            &active_key,
            &detail.group.id,
            Some(target.id.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let is_target_round_in_progress = {
            let rounds = self.active_group_rounds.read().await;
            match rounds.get(&detail.group.id).map(|r| &r.session_id) {
                Some(None) => target.is_primary,
                Some(Some(round_sid)) => round_sid == &target.id,
                None => false,
            }
        };
        if !is_target_round_in_progress
            && let Ok(run_mappings) =
                list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            let group_conv_prefix = format!("{GROUP_CHAT_CONV_KEY_PREFIX}{}:", detail.group.id);
            for entry in run_mappings {
                let Some(remainder) = entry.legacy_id.strip_prefix(&group_conv_prefix) else {
                    continue;
                };
                let belongs_to_target = if target.is_primary {
                    !remainder.contains(':')
                } else {
                    remainder
                        .split_once(':')
                        .is_some_and(|(sid, _)| sid == target.id)
                };
                if belongs_to_target
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(conv_uuid) = Uuid::parse_str(raw_cid)
                {
                    let _ = conversations::workbench_status::mark_latest_turn_viewed(
                        &self.pool, conv_uuid,
                    )
                    .await;
                }
            }
        }

        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });

        Ok(GroupChatSessionEnsureResult {
            group_id: detail.group.id,
            session_id: target.id,
        })
    }

    /// Deletes a single non-primary chat session belonging to `group_id`, preserving the Group,
    /// its memberships, its home directory, and its primary session. If the deleted session was
    /// active, switches the active pointer back to the Group's primary session.
    pub async fn delete_group_chat_session(
        &self,
        group_id: &str,
        session_id: &str,
    ) -> BotResult<GroupChatSessionEnsureResult> {
        let detail = self.groups.get_group(group_id).await?;
        let primary = self.ensure_primary_group_session(&detail.group.id).await?;
        let trimmed_sid = session_id.trim();
        let Some(target) = GroupChatSessionV2Db::get_by_id(&self.pool, trimmed_sid).await? else {
            return Err(BotError::NotFound(format!(
                "group chat session `{trimmed_sid}`"
            )));
        };
        if target.group_id != detail.group.id {
            return Err(BotError::InvalidInput(format!(
                "group chat session `{trimmed_sid}` belongs to group `{}`, not `{}`",
                target.group_id, detail.group.id
            )));
        }
        if target.is_primary {
            return Err(BotError::InvalidInput(format!(
                "cannot delete primary chat session `{trimmed_sid}` for group `{}`",
                detail.group.id
            )));
        }

        // Clear any active round specifically scoped to this secondary session.
        {
            let mut rounds = self.active_group_rounds.write().await;
            if rounds
                .get(&detail.group.id)
                .is_some_and(|round| round.session_id.as_deref() == Some(target.id.as_str()))
            {
                rounds.remove(&detail.group.id);
            }
        }

        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        // Clean up isolated per-member conversations strictly for this secondary session.
        let session_conv_prefix = format!(
            "{GROUP_CHAT_CONV_KEY_PREFIX}{}:{}:",
            detail.group.id, target.id
        );
        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            let port = ConversationSessionExecutionPort::new(self.conversations.clone());
            for entry in run_mappings {
                if !entry.legacy_id.starts_with(&session_conv_prefix) {
                    continue;
                }
                if let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(conv_uuid) = Uuid::parse_str(raw_cid)
                {
                    unregister_bot_session(conv_uuid);
                    let _ = port
                        .cancel_turn(CancelConversationTurn {
                            conversation_id: conv_uuid,
                            reason: Some("group child chat session deleted".to_string()),
                        })
                        .await;
                    let _ =
                        db::models::scratch::Scratch::delete_all_by_id(&self.pool, conv_uuid).await;
                    let _ = Session::delete(&self.pool, conv_uuid).await;
                    if let Ok(mut conn) = self.pool.acquire().await {
                        let _ =
                            conversations::search::delete_from_index(&mut conn, conv_uuid).await;
                    }
                }
                let _ = delete_migration_mapping(
                    &self.pool,
                    MigrationEntityKind::Run,
                    &entry.legacy_id,
                )
                .await;
            }
        }

        GroupChatMessageV2Db::delete_by_group_session(&self.pool, &detail.group.id, &target.id)
            .await?;
        GroupChatSessionV2Db::delete_by_id(&self.pool, &detail.group.id, &target.id).await?;

        let active_key = format!("{GROUP_ACTIVE_SESSION_KEY_PREFIX}{}", detail.group.id);
        let current_active =
            get_migration_mapping(&self.pool, MigrationEntityKind::Group, &active_key)
                .await
                .ok()
                .flatten()
                .and_then(|mapping| mapping.primary_conversation_id);

        let next_active_session_id =
            if current_active.as_deref() == Some(target.id.as_str()) || current_active.is_none() {
                let metadata = json!({
                    "kind": "group_active_session",
                    "groupId": detail.group.id,
                });
                upsert_migration_mapping(
                    &self.pool,
                    MigrationEntityKind::Group,
                    &active_key,
                    &detail.group.id,
                    Some(primary.id.as_str()),
                    &metadata,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                primary.id
            } else {
                current_active.unwrap_or(primary.id)
            };

        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });

        Ok(GroupChatSessionEnsureResult {
            group_id: detail.group.id,
            session_id: next_active_session_id,
        })
    }

    /// Lists persisted Group chat messages (and their dispatched Bot Coordinator turns) for the
    /// group's active chat session in chronological order.
    pub async fn list_group_chat_messages(
        &self,
        group_id: &str,
        limit: Option<usize>,
    ) -> BotResult<Vec<GroupChatMessageRecord>> {
        let detail = self.groups.get_group(group_id).await?;
        let active = self.resolve_active_group_session(&detail.group.id).await?;
        GroupChatMessageV2Db::list_by_group_session(
            &self.pool,
            &detail.group.id,
            &active.id,
            active.is_primary,
            limit,
        )
        .await
        .map_err(BotError::from)
    }

    /// Lists files and subdirectories under a GroupSpace's home directory (`GROUP.md`,
    /// `MEMORY.md`, `collection/*`, etc.), safely rejecting path traversal.
    pub async fn list_group_home_files(
        &self,
        group_id: &str,
        prefix: Option<&str>,
    ) -> BotResult<Vec<BotHomeFileEntry>> {
        let detail = self.groups.get_group(group_id).await?;
        let home_dir = PathBuf::from(&detail.group.home_path);
        std::fs::create_dir_all(&home_dir)?;

        let canonical_root = home_dir.canonicalize().unwrap_or_else(|_| home_dir.clone());
        let search_dir = resolve_safe_dir(&home_dir, prefix)?;
        if !search_dir.exists() {
            return Ok(Vec::new());
        }
        if !search_dir.is_dir() {
            return Err(BotError::InvalidInput(format!(
                "prefix `{}` is not a directory",
                prefix.unwrap_or("")
            )));
        }

        let mut entries = Vec::new();
        collect_home_entries_recursive(&canonical_root, &search_dir, &mut entries)?;
        entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(entries)
    }

    /// Reads a UTF-8 file from a GroupSpace's home directory, strictly rejecting path traversal.
    pub async fn read_group_home_file(
        &self,
        group_id: &str,
        relative_path: &str,
    ) -> BotResult<BotHomeFileContent> {
        let detail = self.groups.get_group(group_id).await?;
        let home_dir = PathBuf::from(&detail.group.home_path);
        let normalized = normalize_relative_posix(relative_path)?;
        let abs_path = resolve_safe_path(&home_dir, &normalized)?;
        if !abs_path.exists() {
            return Err(BotError::NotFound(format!(
                "group home file `{normalized}`"
            )));
        }
        if abs_path.is_dir() {
            return Err(BotError::InvalidInput(format!(
                "`{normalized}` is a directory, not a file"
            )));
        }
        let bytes = std::fs::read(&abs_path)?;
        let content = String::from_utf8(bytes.clone()).map_err(|err| {
            BotError::InvalidInput(format!("file `{normalized}` is not valid UTF-8: {err}"))
        })?;
        Ok(BotHomeFileContent {
            relative_path: normalized,
            content,
            sha256: sha256_hex(&bytes),
            size_bytes: bytes.len() as u64,
        })
    }

    /// Atomically writes a UTF-8 file inside a GroupSpace's home directory, enforcing path safety
    /// and optional optimistic concurrency via `expected_sha256`.
    pub async fn write_group_home_file(
        &self,
        group_id: &str,
        relative_path: &str,
        content: &str,
        expected_sha256: Option<&str>,
    ) -> BotResult<BotHomeFileContent> {
        let detail = self.groups.get_group(group_id).await?;
        let home_dir = PathBuf::from(&detail.group.home_path);
        std::fs::create_dir_all(&home_dir)?;

        let normalized = normalize_relative_posix(relative_path)?;
        let abs_path = resolve_safe_path(&home_dir, &normalized)?;

        if let Some(expected) = expected_sha256.map(str::trim).filter(|s| !s.is_empty()) {
            let existing_hash = if abs_path.exists() {
                let existing_bytes = std::fs::read(&abs_path)?;
                sha256_hex(&existing_bytes)
            } else {
                sha256_hex(&[])
            };
            if !existing_hash.eq_ignore_ascii_case(expected) {
                return Err(BotError::GuardRejected {
                    guard: "expected_sha256".to_string(),
                    reason: format!(
                        "group home file `{normalized}` changed on disk (expected {expected}, found {existing_hash})"
                    ),
                });
            }
        }

        atomic_write_str(&abs_path, content)?;
        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id,
        });

        let bytes = content.as_bytes();
        Ok(BotHomeFileContent {
            relative_path: normalized,
            content: content.to_string(),
            sha256: sha256_hex(bytes),
            size_bytes: bytes.len() as u64,
        })
    }

    /// Aggregates token usage for `group_id` strictly from each member's isolated
    /// `group_chat_conv:{group_id}:{bot_id}` conversation in SQLite (NEVER mixing 1-on-1 DM tokens).
    pub async fn group_usage_summary(&self, group_id: &str) -> BotResult<GroupUsageSummary> {
        let detail = self.groups.get_group(group_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let mut members = Vec::with_capacity(detail.memberships.len());
        let mut total_input_tokens = 0u64;
        let mut total_output_tokens = 0u64;
        let mut total_tokens = 0u64;

        let all_run_mappings =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run)
                .await
                .unwrap_or_default();

        for member in &detail.memberships {
            let bot_name = self
                .homes
                .get_bot(&member.bot_id)
                .await
                .map(|bot| bot.name)
                .unwrap_or_else(|_| member.bot_id.clone());

            let primary_group_conv_key = format!(
                "{GROUP_CHAT_CONV_KEY_PREFIX}{}:{}",
                detail.group.id, member.bot_id
            );
            let group_prefix = format!("{GROUP_CHAT_CONV_KEY_PREFIX}{}:", detail.group.id);
            let bot_suffix = format!(":{}", member.bot_id);

            let mut primary_conv_id: Option<String> = None;
            let mut conv_uuids: Vec<Uuid> = Vec::new();
            let mut seen_uuids: HashSet<Uuid> = HashSet::new();

            for mapping in &all_run_mappings {
                let matches_member = mapping.legacy_id == primary_group_conv_key
                    || (mapping.legacy_id.starts_with(&group_prefix)
                        && mapping.legacy_id.ends_with(&bot_suffix));
                if !matches_member {
                    continue;
                }
                if let Some(raw_cid) = mapping.primary_conversation_id.as_deref() {
                    if mapping.legacy_id == primary_group_conv_key {
                        primary_conv_id = Some(raw_cid.to_string());
                    }
                    if let Ok(uuid) = Uuid::parse_str(raw_cid.trim())
                        && seen_uuids.insert(uuid)
                    {
                        conv_uuids.push(uuid);
                    }
                }
            }
            let conv_id = primary_conv_id.or_else(|| conv_uuids.first().map(Uuid::to_string));

            let mut input_tokens = 0u64;
            let mut output_tokens = 0u64;
            let mut member_total = 0u64;
            let mut cache_read_tokens = 0u64;
            let mut cache_write_tokens = 0u64;
            let mut turn_count = 0u64;

            for conv_uuid in conv_uuids {
                if let Ok(Some(snapshot)) =
                    ConversationUsageSnapshotRecord::find(&self.pool, conv_uuid).await
                {
                    let input = snapshot.protocol_input_tokens.unwrap_or(0).max(0) as u64;
                    let output = snapshot.protocol_output_tokens.unwrap_or(0).max(0) as u64;
                    let cache_read = snapshot.protocol_cache_read_tokens.unwrap_or(0).max(0) as u64;
                    let cache_write =
                        snapshot.protocol_cache_write_tokens.unwrap_or(0).max(0) as u64;
                    let total = snapshot
                        .protocol_total_tokens
                        .map(|v| v.max(0) as u64)
                        .unwrap_or_else(|| input.saturating_add(output));
                    input_tokens = input_tokens.saturating_add(input);
                    output_tokens = output_tokens.saturating_add(output);
                    member_total = member_total.saturating_add(total);
                    cache_read_tokens = cache_read_tokens.saturating_add(cache_read);
                    cache_write_tokens = cache_write_tokens.saturating_add(cache_write);
                }

                let turns: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM conversation_turns WHERE conversation_id = ?",
                )
                .bind(conv_uuid)
                .fetch_one(&self.pool)
                .await
                .unwrap_or(0);
                if turns > 0 {
                    turn_count = turn_count.saturating_add(turns as u64);
                } else {
                    let assistant_rows: i64 = sqlx::query_scalar(
                        "SELECT COUNT(*) FROM conversation_timeline_rows
                         WHERE conversation_id = ?
                           AND deleted_sequence IS NULL
                           AND json_extract(row_json, '$.row.kind') = 'message_turn'
                           AND json_extract(row_json, '$.row.turn.role') = 'assistant'",
                    )
                    .bind(conv_uuid)
                    .fetch_one(&self.pool)
                    .await
                    .unwrap_or(0);
                    turn_count = turn_count.saturating_add(assistant_rows.max(0) as u64);
                }
            }

            total_input_tokens = total_input_tokens.saturating_add(input_tokens);
            total_output_tokens = total_output_tokens.saturating_add(output_tokens);
            total_tokens = total_tokens.saturating_add(member_total);

            members.push(GroupMemberUsageSummary {
                bot_id: member.bot_id.clone(),
                bot_name,
                conversation_id: conv_id,
                input_tokens,
                output_tokens,
                total_tokens: member_total,
                cache_read_tokens,
                cache_write_tokens,
                turn_count,
            });
        }

        Ok(GroupUsageSummary {
            group_id: detail.group.id,
            total_input_tokens,
            total_output_tokens,
            total_tokens,
            members,
        })
    }
}
