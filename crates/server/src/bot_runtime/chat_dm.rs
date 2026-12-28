use super::*;

impl BotRuntime {
    /// Idempotently creates or retrieves the Bot's durable Coordinator conversation rooted at
    /// `bot.home_path`, persists the link in `bot_v2_migration_state`, and registers the
    /// Coordinator session with `delegation_runtime`.
    pub async fn ensure_bot_chat(&self, bot_id: &str) -> BotResult<BotChatEnsureResult> {
        let _ensure_guard = self.chat_ensure_lock.lock().await;
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let mut resolved_conv_uuid: Option<Uuid> = None;

        if let Ok(Some(mapping)) =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key).await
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

        // Preserve conversation continuity for legacy Bots migrated into Bot v2.
        if resolved_conv_uuid.is_none()
            && let Ok(migrated_bots) =
                list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in migrated_bots {
                if entry.v2_id == bot.id
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                    && Session::find_by_id(&self.pool, uuid)
                        .await
                        .ok()
                        .flatten()
                        .is_some()
                {
                    resolved_conv_uuid = Some(uuid);
                    break;
                }
            }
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
                    agent_id: Some(agent_id.clone()),
                    provider_instance_id: None,
                    task_id: Some(task_id),
                    name: Some(format!("{} Coordinator", bot.name)),
                    initial_prompt: None,
                    status: None,
                },
                conversation_id,
                workspace_id,
            )
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

            if let Some(highest_mode) =
                resolve_known_highest_permission_mode_for_agent(&self.pool, &agent_id).await
            {
                conversations::remember_creation_session_controls(
                    &self.pool,
                    conversation_id,
                    Some(&highest_mode),
                    [],
                )
                .await;
            }

            conversation_id
        };

        let conv_id_str = conv_uuid.to_string();
        let metadata = json!({
            "kind": "bot_coordinator_chat",
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &coordinator_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        // Persist the Bot's stable primary conversation once so creating/switching extra
        // sessions never shifts which session represents the Bot's main chat.
        let primary_key = format!("{COORDINATOR_PRIMARY_CHAT_KEY_PREFIX}{}", bot.id);
        let existing_primary_valid = if let Ok(Some(mapping)) =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &primary_key).await
            && let Some(raw_cid) = mapping.primary_conversation_id.as_deref()
            && let Ok(uuid) = Uuid::parse_str(raw_cid)
        {
            Session::find_by_id(&self.pool, uuid)
                .await
                .ok()
                .flatten()
                .is_some()
        } else {
            false
        };
        if !existing_primary_valid {
            let primary_metadata = json!({
                "kind": "bot_coordinator_primary_chat",
                "homePath": bot.home_path,
            });
            let _ = upsert_migration_mapping(
                &self.pool,
                MigrationEntityKind::Run,
                &primary_key,
                &bot.id,
                Some(conv_id_str.as_str()),
                &primary_metadata,
            )
            .await;
        }

        register_bot_coordinator_session(
            conv_uuid,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
        );

        let conversation_id = conv_uuid.to_string();
        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conversation_id.clone()),
            conversation_id,
        })
    }

    pub(super) async fn ensure_bot_home_workspace(
        &self,
        bot: &api_types::bot_v2::BotRecord,
    ) -> BotResult<(Uuid, Uuid)> {
        let home_path = bot.home_path.clone();
        if let Err(err) = std::fs::create_dir_all(&home_path) {
            tracing::warn!(
                bot_id = %bot.id,
                path = %home_path,
                %err,
                "failed to ensure bot home directory before creating coordinator workspace"
            );
        } else if let Err(err) = agents::skills::sync_bot_home_skills(
            Path::new(&home_path),
            bot.default_agent_id.as_deref(),
        ) {
            tracing::warn!(
                bot_id = %bot.id,
                path = %home_path,
                %err,
                "failed to project dimo-bot and per-bot skills into bot home"
            );
        }

        let project = if let Some(existing) = Project::find_any_by_root_path(&self.pool, &home_path)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        {
            if existing.hidden {
                existing
            } else {
                Project::set_hidden(&self.pool, existing.id, true)
                    .await
                    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            }
        } else {
            Project::create_hidden(
                &self.pool,
                &CreateProject {
                    name: format!("Bot Home: {}", bot.slug),
                    root_path: home_path.clone(),
                    parent_project_id: None,
                    repositories: Vec::new(),
                },
                Uuid::new_v4(),
            )
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        };

        let existing_workspaces = Workspace::find_by_project_id_with_status(&self.pool, project.id)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        if let Some(existing) = existing_workspaces.first() {
            return Ok((existing.workspace.id, existing.workspace.task_id));
        }

        let task = Task::create(
            &self.pool,
            &CreateTask {
                project_id: project.id,
                title: format!("{} Coordinator", bot.name),
                description: Some(format!("Durable Coordinator chat for Bot {}", bot.name)),
                status: Some(TaskStatus::InProgress),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let workspace = Workspace::create(
            &self.pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: format!("bot-home-{}", short_prefix(&bot.slug, 24)),
                container_ref: Some(home_path.clone()),
                use_worktree: false,
                agent_working_dir: Some(home_path),
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        Ok((workspace.id, task.id))
    }

    pub(super) fn resolve_image_cache_file(&self, file_name: &str) -> Option<PathBuf> {
        let local_candidate = self.data_dir.join("images").join(file_name);
        if local_candidate.is_file() {
            return Some(local_candidate);
        }
        let host_candidate = utils::assets::host_data_dir()
            .join("images")
            .join(file_name);
        if host_candidate.is_file() {
            return Some(host_candidate);
        }
        None
    }

    /// Stages `.vibe-images/<file>` attachments from the host image cache into the Bot workspace's
    /// `.vibe-images/` directory and associates them with the workspace's task before dispatching
    /// the turn to `conversations`. Without this step, images uploaded via the global `imagesApi.upload`
    /// endpoint only exist in `host_data_dir()/images/` and fail `resolve_allowed_asset_path` inside
    /// `working_dir`.
    pub(super) async fn stage_vibe_images_for_workspace(
        &self,
        workspace_id: Uuid,
        fallback_working_dir: &Path,
        images: &[String],
    ) {
        if images.is_empty() {
            return;
        }
        let mut requested_files: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for raw_path in images {
            if let Some(file_name) = extract_vibe_image_file_name(raw_path)
                && seen.insert(file_name.clone())
            {
                requested_files.push(file_name);
            }
        }
        if requested_files.is_empty() {
            return;
        }

        let workspace = Workspace::find_by_id(&self.pool, workspace_id)
            .await
            .ok()
            .flatten();

        let mut target_dirs: Vec<PathBuf> = Vec::new();
        let mut push_dir = |dir: PathBuf| {
            if !dir.as_os_str().is_empty() && !target_dirs.contains(&dir) {
                target_dirs.push(dir);
            }
        };
        if let Some(ws) = workspace.as_ref()
            && let Some(container_ref) = ws
                .container_ref
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let container_path = PathBuf::from(container_ref);
            if let Some(agent_dir) = ws
                .agent_working_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let agent_path = PathBuf::from(agent_dir);
                if agent_path.is_absolute() {
                    push_dir(agent_path);
                } else {
                    push_dir(container_path.join(agent_path));
                }
            }
            push_dir(container_path);
        }
        push_dir(fallback_working_dir.to_path_buf());

        let mut image_ids_to_associate: Vec<Uuid> = Vec::new();
        for file_name in requested_files {
            let db_image = Image::find_by_file_path(&self.pool, &file_name)
                .await
                .ok()
                .flatten();
            let canonical_name = db_image
                .as_ref()
                .map(|record| record.file_path.as_str())
                .unwrap_or(file_name.as_str());
            if let Some(record) = db_image.as_ref() {
                image_ids_to_associate.push(record.id);
            }

            let Some(src_path) = self.resolve_image_cache_file(canonical_name) else {
                continue;
            };

            for target_dir in &target_dirs {
                let images_dir = target_dir.join(utils::path::VIBE_IMAGES_DIR);
                let dst_path = images_dir.join(canonical_name);
                if dst_path.is_file() {
                    continue;
                }
                if let Err(err) = tokio::fs::create_dir_all(&images_dir).await {
                    tracing::warn!(
                        dir = %images_dir.display(),
                        %err,
                        "failed to create .vibe-images directory for bot workspace"
                    );
                    continue;
                }
                let gitignore_path = images_dir.join(".gitignore");
                if !gitignore_path.exists() {
                    let _ = tokio::fs::write(&gitignore_path, "*\n").await;
                }
                if let Err(err) = tokio::fs::copy(&src_path, &dst_path).await {
                    tracing::warn!(
                        src = %src_path.display(),
                        dst = %dst_path.display(),
                        %err,
                        "failed to stage cached image into bot workspace .vibe-images"
                    );
                }
            }
        }

        if let Some(ws) = workspace.as_ref()
            && !image_ids_to_associate.is_empty()
            && let Err(err) =
                TaskImage::associate_many_dedup(&self.pool, ws.task_id, &image_ids_to_associate)
                    .await
        {
            tracing::warn!(
                workspace_id = %ws.id,
                task_id = %ws.task_id,
                %err,
                "failed to associate staged images with bot workspace task"
            );
        }
    }

    /// Sends a user (or mailbox) message to a Bot's durable Coordinator conversation,
    /// honoring `bot.default_agent_id` and `bot.default_model`.
    pub async fn send_bot_chat_message(
        &self,
        bot_id: &str,
        content: &str,
        principal_source: &str,
    ) -> BotResult<BotChatSendResult> {
        self.send_bot_chat_message_with_attachments(
            bot_id,
            content,
            Vec::new(),
            Vec::new(),
            principal_source,
        )
        .await
    }

    /// Sends a user message with optional multimodal `images` and `file_refs` to a Bot's
    /// durable 1-on-1 Coordinator conversation.
    pub async fn send_bot_chat_message_with_attachments(
        &self,
        bot_id: &str,
        content: &str,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
        principal_source: &str,
    ) -> BotResult<BotChatSendResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        self.send_bot_chat_message_inner(
            &bot,
            None,
            content,
            None,
            images,
            file_refs,
            principal_source,
            None,
            false,
            ConversationInputVisibility::User,
            None,
        )
        .await
    }

    /// Sends a protocol-level silent internal event wake into a Bot's 1v1 DM Coordinator session.
    pub(crate) async fn send_bot_dm_internal_wake(
        &self,
        bot_id: &str,
        content: &str,
        event_kind: &str,
        principal_source: &str,
    ) -> BotResult<BotChatSendResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        self.send_bot_chat_message_inner(
            &bot,
            None,
            content,
            None,
            Vec::new(),
            Vec::new(),
            principal_source,
            None,
            false,
            ConversationInputVisibility::InternalEvent,
            Some(event_kind.to_string()),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_bot_chat_message_inner(
        &self,
        bot: &BotRecord,
        pre_ensured: Option<BotChatEnsureResult>,
        content: &str,
        display_text: Option<String>,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
        principal_source: &str,
        sender_bot: Option<(&str, &str)>,
        skip_skill_sync: bool,
        visibility: ConversationInputVisibility,
        internal_event_kind: Option<String>,
    ) -> BotResult<BotChatSendResult> {
        let trimmed = content.trim();
        if trimmed.is_empty() && images.is_empty() && file_refs.is_empty() {
            return Err(BotError::InvalidInput(
                "message content cannot be empty".to_string(),
            ));
        }
        if bot.status == BotStatus::Archived {
            return Err(BotError::InvalidInput(format!(
                "bot `{}` is archived and cannot accept new messages",
                bot.id
            )));
        }
        let ensured = match pre_ensured {
            Some(existing) => existing,
            None => self.ensure_bot_chat(&bot.id).await?,
        };
        let conv_uuid = Uuid::parse_str(&ensured.conversation_id).map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "invalid ensured conversation_id `{}`: {err}",
                ensured.conversation_id
            ))
        })?;
        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| {
                BotError::NotFound(format!("conversation `{}`", ensured.conversation_id))
            })?;

        let agent_id = self.resolve_effective_agent_id(bot.default_agent_id.as_deref())?;
        let config_overrides = model_config_overrides(bot.default_model.as_deref());
        let bot_home_path = Some(PathBuf::from(&bot.home_path));
        if !skip_skill_sync
            && let Err(err) = agents::skills::sync_bot_home_skills(
                Path::new(&bot.home_path),
                Some(agent_id.as_str()),
            )
        {
            tracing::warn!(
                bot_id = %bot.id,
                agent_id = %agent_id,
                %err,
                "failed to sync bot home skills before direct coordinator turn"
            );
        }

        register_bot_coordinator_session(conv_uuid, bot.id.clone(), bot_home_path.clone());
        self.stage_vibe_images_for_workspace(
            session.workspace_id,
            Path::new(&bot.home_path),
            &images,
        )
        .await;

        let has_pinned_mode =
            db::models::conversation::ConversationAgentBindingRecord::active_for_conversation(
                &self.pool, conv_uuid,
            )
            .await
            .ok()
            .flatten()
            .filter(|binding| binding.agent_id == agent_id)
            .and_then(|binding| binding.current_mode)
            .is_some_and(|mode| !mode.trim().is_empty());
        let mode_override = if has_pinned_mode {
            None
        } else {
            Some(self.resolve_highest_permission_mode(&agent_id).await)
        };
        let identity = BotSessionIdentity::coordinator(bot.id.clone(), bot_home_path);
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let mut principal = json!({
            "origin": conversations::commit_reminder::BOT_DM_ORIGIN,
            "source": principal_source,
            "botId": bot.id,
        });
        if let Some((sender_id, sender_name)) = sender_bot
            && let Some(obj) = principal.as_object_mut()
        {
            obj.insert("senderBotId".to_string(), json!(sender_id));
            obj.insert("senderBotName".to_string(), json!(sender_name));
        }
        let auto_title_source = display_text.as_deref().unwrap_or(trimmed).to_string();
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
                    collaboration_origin: None,
                    visibility,
                    internal_event_kind,
                },
                principal,
            }),
        )
        .await
        .map_err(map_application_error_to_bot_error)?;

        let turn_id = submission
            .turn
            .as_ref()
            .map(|turn| turn.turn_id)
            .unwrap_or(submission.input.id)
            .to_string();

        if visibility != ConversationInputVisibility::InternalEvent
            && !trimmed.is_empty()
            && !trimmed.starts_with(BOOTSTRAP_GREETING_PREFIX)
        {
            let default_title = format!("{} Coordinator", bot.name);
            let current_name = session.name.as_deref().map(str::trim).unwrap_or("");
            if (current_name.is_empty() || current_name == default_title)
                && let Some(auto_title) =
                    format_single_line_preview(&auto_title_source, SESSION_AUTO_TITLE_MAX_CHARS)
            {
                let _ = Session::update_name(&self.pool, conv_uuid, Some(&auto_title)).await;
            }
        }

        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatSendResult {
            bot_id: bot.id.clone(),
            conversation_id: ensured.conversation_id,
            turn_id,
        })
    }

    /// Best-effort persistence of initial session mode and config options chosen during Bot
    /// creation, applied before the bootstrap greeting starts so there is no lock contention
    /// with the first turn.
    pub async fn apply_initial_session_controls(
        &self,
        conversation_id: &str,
        mode_id: Option<&str>,
        config_values: Option<&BTreeMap<String, String>>,
    ) {
        let Ok(conv_uuid) = Uuid::parse_str(conversation_id) else {
            return;
        };
        let service = ConversationSessionService::new(self.conversations.clone());
        if let Some(mode) = mode_id.map(str::trim).filter(|s| !s.is_empty())
            && let Err(error) = service.set_session_mode(conv_uuid, mode.to_string()).await
        {
            tracing::debug!(
                conversation_id = %conv_uuid,
                mode,
                %error,
                "failed to persist initial bot session mode"
            );
        }
        if let Some(entries) = config_values {
            for (raw_key, raw_value) in entries {
                let key = raw_key.trim();
                let value = raw_value.trim();
                if key.is_empty() || value.is_empty() {
                    continue;
                }
                if let Err(error) = service
                    .set_session_config_option(
                        conv_uuid,
                        key.to_string(),
                        Value::String(value.to_string()),
                    )
                    .await
                {
                    tracing::debug!(
                        conversation_id = %conv_uuid,
                        key,
                        %error,
                        "failed to persist initial bot session config option"
                    );
                }
            }
        }
    }

    /// Best-effort proactive first-turn greeting submitted asynchronously after Bot creation.
    /// Initializes the Bot's primary conversation via `ensure_bot_chat` and dispatches a
    /// lightweight `<dimo-private-bootstrap>` turn when the target agent runtime is ready.
    /// Never propagates errors to `bot_v2.create`.
    pub async fn dispatch_bot_bootstrap_greeting(&self, bot: &BotRecord) {
        self.dispatch_bot_bootstrap_greeting_with_options(bot, None, None)
            .await;
    }

    /// Variant of [`Self::dispatch_bot_bootstrap_greeting`] that reuses an already-ensured
    /// conversation and honors the user's resolved Dimo UI language.
    pub async fn dispatch_bot_bootstrap_greeting_with_options(
        &self,
        bot: &BotRecord,
        pre_ensured: Option<BotChatEnsureResult>,
        language_tag: Option<&str>,
    ) {
        let ensured = match pre_ensured {
            Some(existing) => existing,
            None => match self.ensure_bot_chat(&bot.id).await {
                Ok(ensured) => ensured,
                Err(error) => {
                    tracing::debug!(
                        bot_id = %bot.id,
                        %error,
                        "skipping bot bootstrap greeting: failed to ensure bot chat"
                    );
                    return;
                }
            },
        };

        let target_agent_id = match self.resolve_effective_agent_id(bot.default_agent_id.as_deref())
        {
            Ok(id) => id,
            Err(error) => {
                tracing::debug!(
                    bot_id = %bot.id,
                    %error,
                    "skipping bot bootstrap greeting: invalid default agent id"
                );
                return;
            }
        };

        let agent_ready = AgentManagementApplicationService::new(self.pool.clone())
            .is_agent_ready(&target_agent_id)
            .await
            .unwrap_or(false);

        if !agent_ready {
            tracing::debug!(
                bot_id = %bot.id,
                agent_id = %target_agent_id.as_str(),
                "skipping bot bootstrap greeting: no ready agent runtime available"
            );
            return;
        }

        let prompt = build_bot_bootstrap_greeting_prompt_with_language(bot, language_tag);
        if let Err(error) = self
            .send_bot_chat_message_inner(
                bot,
                Some(ensured),
                &prompt,
                None,
                Vec::new(),
                Vec::new(),
                "bot_v2_bootstrap_greeting",
                None,
                true,
                ConversationInputVisibility::InternalEvent,
                Some("bootstrap".to_string()),
            )
            .await
        {
            tracing::debug!(
                bot_id = %bot.id,
                %error,
                "best-effort bot bootstrap greeting dispatch did not start"
            );
        }
    }

    /// Lists all private 1-on-1 Coordinator conversation sessions for `bot_id` (active session
    /// and historical DM sessions under the bot's home workspace), strictly excluding isolated
    /// GroupSpace conversations and dispatched Worker run conversations, ordered newest activity first.
    pub async fn list_bot_chat_sessions(
        &self,
        bot_id: &str,
    ) -> BotResult<Vec<BotChatSessionSummary>> {
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let _ = ensure_bot_v2_schema(&self.pool).await;

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let active_conv_id =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key)
                .await
                .ok()
                .flatten()
                .and_then(|mapping| mapping.primary_conversation_id);

        let primary_key = format!("{COORDINATOR_PRIMARY_CHAT_KEY_PREFIX}{}", bot.id);
        let stored_primary_conv_id =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &primary_key)
                .await
                .ok()
                .flatten()
                .and_then(|mapping| mapping.primary_conversation_id);

        let mut excluded_convs: HashSet<Uuid> = HashSet::new();
        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            for entry in run_mappings {
                if entry.legacy_id.starts_with(GROUP_CHAT_CONV_KEY_PREFIX)
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                {
                    excluded_convs.insert(uuid);
                }
            }
        }
        // Always exclude conversations belonging to Workers dispatched by any Bot.
        if let Ok(worker_conv_ids) = sqlx::query_scalar::<_, String>(
            "SELECT conversation_id FROM bot_worker_runs WHERE conversation_id IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await
        {
            for raw_cid in worker_conv_ids {
                if let Ok(uuid) = Uuid::parse_str(raw_cid.trim()) {
                    excluded_convs.insert(uuid);
                }
            }
        }

        let mut sessions_by_id: HashMap<Uuid, Session> = HashMap::new();
        if let Some(project) = Project::find_any_by_root_path(&self.pool, &bot.home_path)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        {
            let workspaces = Workspace::find_by_project_id_with_status(&self.pool, project.id)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
            for ws in workspaces {
                let ws_sessions = Session::find_by_workspace_id(&self.pool, ws.workspace.id)
                    .await
                    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                for session in ws_sessions {
                    if !excluded_convs.contains(&session.id) {
                        sessions_by_id.insert(session.id, session);
                    }
                }
            }
        }

        if let Some(active_id_str) = active_conv_id.as_deref()
            && let Ok(active_uuid) = Uuid::parse_str(active_id_str)
            && !excluded_convs.contains(&active_uuid)
            && !sessions_by_id.contains_key(&active_uuid)
            && let Ok(Some(session)) = Session::find_by_id(&self.pool, active_uuid).await
        {
            sessions_by_id.insert(session.id, session);
        }

        if let Some(primary_id_str) = stored_primary_conv_id.as_deref()
            && let Ok(primary_uuid) = Uuid::parse_str(primary_id_str)
            && !excluded_convs.contains(&primary_uuid)
            && !sessions_by_id.contains_key(&primary_uuid)
            && let Ok(Some(session)) = Session::find_by_id(&self.pool, primary_uuid).await
        {
            sessions_by_id.insert(session.id, session);
        }

        // Resolve a stable primary conversation ID for this Bot:
        // 1) stored `coordinator_primary_chat:{bot_id}` if still valid
        // 2) migrated legacy Bot primary conversation if present
        // 3) earliest-created session in the Bot's DM history
        let mut resolved_primary_id: Option<String> = stored_primary_conv_id
            .as_deref()
            .and_then(|raw| Uuid::parse_str(raw).ok())
            .filter(|uuid| sessions_by_id.contains_key(uuid))
            .map(|uuid| uuid.to_string());

        if resolved_primary_id.is_none()
            && let Ok(migrated_bots) =
                list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in migrated_bots {
                if entry.v2_id == bot.id
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                    && sessions_by_id.contains_key(&uuid)
                {
                    resolved_primary_id = Some(uuid.to_string());
                    break;
                }
            }
        }

        if resolved_primary_id.is_none() {
            resolved_primary_id = sessions_by_id
                .values()
                .min_by(|a, b| {
                    a.created_at
                        .cmp(&b.created_at)
                        .then_with(|| a.id.cmp(&b.id))
                })
                .map(|s| s.id.to_string())
                .or_else(|| active_conv_id.clone());
        }

        if let Some(ref primary_id_str) = resolved_primary_id
            && stored_primary_conv_id.as_deref() != Some(primary_id_str.as_str())
        {
            let primary_metadata = json!({
                "kind": "bot_coordinator_primary_chat",
                "homePath": bot.home_path,
            });
            let _ = upsert_migration_mapping(
                &self.pool,
                MigrationEntityKind::Run,
                &primary_key,
                &bot.id,
                Some(primary_id_str.as_str()),
                &primary_metadata,
            )
            .await;
        }

        let mut sessions: Vec<Session> = sessions_by_id.into_values().collect();
        sessions.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });

        let mut summaries = Vec::with_capacity(sessions.len());
        for session in sessions {
            let conv_id = session.id.to_string();
            let message_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM conversation_turns WHERE conversation_id = ?",
            )
            .bind(session.id)
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);
            let resolved_agent_id = session
                .agent_id
                .map(|id| id.as_str().to_string())
                .or(session.executor)
                .or_else(|| bot.default_agent_id.clone());
            summaries.push(BotChatSessionSummary {
                is_active: active_conv_id.as_deref() == Some(conv_id.as_str()),
                is_primary: resolved_primary_id.as_deref() == Some(conv_id.as_str()),
                conversation_id: conv_id,
                name: session.name,
                agent_id: resolved_agent_id,
                status: Some(session.status.to_string()),
                created_at: session
                    .created_at
                    .to_rfc3339_opts(SecondsFormat::Millis, true),
                updated_at: session
                    .updated_at
                    .to_rfc3339_opts(SecondsFormat::Millis, true),
                message_count: message_count.max(0) as usize,
            });
        }
        Ok(summaries)
    }

    /// Resolves the highest-permission execution mode ID for an Agent
    /// (e.g. `bypassPermissions` for Claude Code, `full-access` for Codex/Muse, `yolo` or
    /// the highest unrestricted mode advertised in the persisted capability catalog for ACP agents
    /// such as Antigravity).
    pub async fn resolve_highest_permission_mode(&self, agent_id: &AgentId) -> String {
        resolve_highest_permission_mode_for_agent(&self.pool, agent_id).await
    }

    /// Backwards-compatible alias for group chat callers.
    pub async fn resolve_group_highest_permission_mode(&self, agent_id: &AgentId) -> String {
        self.resolve_highest_permission_mode(agent_id).await
    }

    /// Creates a brand-new Coordinator conversation session for `bot_id`, sets it as active,
    /// and emits `BotHostEvent::BotChanged`.
    pub async fn new_bot_chat_session(&self, bot_id: &str) -> BotResult<BotChatEnsureResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        // Snapshot any existing active conversation as the stable primary session before
        // switching `coordinator_chat:{bot_id}` to the brand-new secondary session.
        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let primary_key = format!("{COORDINATOR_PRIMARY_CHAT_KEY_PREFIX}{}", bot.id);
        let has_primary = get_migration_mapping(&self.pool, MigrationEntityKind::Run, &primary_key)
            .await
            .ok()
            .flatten()
            .and_then(|mapping| mapping.primary_conversation_id)
            .is_some();
        if !has_primary
            && let Ok(Some(existing_active)) =
                get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key).await
            && let Some(raw_cid) = existing_active.primary_conversation_id.as_deref()
            && let Ok(existing_uuid) = Uuid::parse_str(raw_cid)
            && Session::find_by_id(&self.pool, existing_uuid)
                .await
                .ok()
                .flatten()
                .is_some()
        {
            let primary_metadata = json!({
                "kind": "bot_coordinator_primary_chat",
                "homePath": bot.home_path,
            });
            let _ = upsert_migration_mapping(
                &self.pool,
                MigrationEntityKind::Run,
                &primary_key,
                &bot.id,
                Some(raw_cid),
                &primary_metadata,
            )
            .await;
        }

        let (workspace_id, task_id) = self.ensure_bot_home_workspace(&bot).await?;
        let agent_id = self.resolve_effective_agent_id(bot.default_agent_id.as_deref())?;
        let conversation_id = Uuid::new_v4();
        Session::create(
            &self.pool,
            &CreateSession {
                executor: Some(agent_id.as_str().to_string()),
                agent_id: Some(agent_id.clone()),
                provider_instance_id: None,
                task_id: Some(task_id),
                name: None,
                initial_prompt: None,
                status: None,
            },
            conversation_id,
            workspace_id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        if let Some(highest_mode) =
            resolve_known_highest_permission_mode_for_agent(&self.pool, &agent_id).await
        {
            conversations::remember_creation_session_controls(
                &self.pool,
                conversation_id,
                Some(&highest_mode),
                [],
            )
            .await;
        }

        let conv_id_str = conversation_id.to_string();
        let metadata = json!({
            "kind": "bot_coordinator_chat",
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &coordinator_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_coordinator_session(
            conversation_id,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
        );
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conv_id_str.clone()),
            conversation_id: conv_id_str,
        })
    }

    /// Switches the active Coordinator conversation for `bot_id` to an existing private DM session
    /// owned strictly by `bot_id` (rejecting other Bots' conversations, Group chat conversations,
    /// Worker conversations, and unrelated workspaces).
    pub async fn switch_bot_chat_session(
        &self,
        bot_id: &str,
        conversation_id: &str,
    ) -> BotResult<BotChatEnsureResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        let conv_uuid = Uuid::parse_str(conversation_id.trim()).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid conversation_id `{conversation_id}`: {err}"
            ))
        })?;
        let Some(existing_session) = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        else {
            return Err(BotError::NotFound(format!(
                "conversation `{conversation_id}`"
            )));
        };

        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let conv_id_str = conv_uuid.to_string();

        // 1. Reject worker conversations.
        if let Ok(Some(_)) = BotWorkerRunDb::get_by_conversation_id(&self.pool, &conv_id_str).await
        {
            return Err(BotError::InvalidInput(format!(
                "conversation `{conversation_id}` is a worker run conversation and cannot be bound as bot `{}` chat session",
                bot.id
            )));
        }

        // 2. Inspect migration mappings for group chat exclusion & cross-bot ownership checks.
        let mut owned_via_mapping = false;
        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            for entry in run_mappings {
                if entry.primary_conversation_id.as_deref() != Some(conv_id_str.as_str()) {
                    continue;
                }
                if entry.legacy_id.starts_with(GROUP_CHAT_CONV_KEY_PREFIX) {
                    return Err(BotError::InvalidInput(format!(
                        "conversation `{conversation_id}` belongs to a group chat and cannot be used as bot `{}` private chat session",
                        bot.id
                    )));
                }
                if let Some(mapped_bot_id) = entry
                    .legacy_id
                    .strip_prefix(COORDINATOR_CHAT_KEY_PREFIX)
                    .or_else(|| {
                        entry
                            .legacy_id
                            .strip_prefix(COORDINATOR_PRIMARY_CHAT_KEY_PREFIX)
                    })
                {
                    if mapped_bot_id != bot.id {
                        return Err(BotError::InvalidInput(format!(
                            "conversation `{conversation_id}` belongs to another bot (`{mapped_bot_id}`), not `{}`",
                            bot.id
                        )));
                    }
                    owned_via_mapping = true;
                }
            }
        }
        if let Ok(bot_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in bot_mappings {
                if entry.primary_conversation_id.as_deref() != Some(conv_id_str.as_str()) {
                    continue;
                }
                if entry.v2_id != bot.id {
                    return Err(BotError::InvalidInput(format!(
                        "conversation `{conversation_id}` belongs to another bot (`{}`), not `{}`",
                        entry.v2_id, bot.id
                    )));
                }
                owned_via_mapping = true;
            }
        }

        // 3. Verify workspace ownership under `bot.home_path` if not already explicitly mapped to this bot.
        let owned_via_workspace = if let Some(project) =
            Project::find_any_by_root_path(&self.pool, &bot.home_path)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        {
            Workspace::find_by_project_id_with_status(&self.pool, project.id)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .into_iter()
                .any(|entry| entry.workspace.id == existing_session.workspace_id)
        } else {
            false
        };

        if !owned_via_workspace && !owned_via_mapping {
            return Err(BotError::InvalidInput(format!(
                "conversation `{conversation_id}` does not belong to bot `{}` workspace",
                bot.id
            )));
        }

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let metadata = json!({
            "kind": "bot_coordinator_chat",
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &coordinator_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_coordinator_session(
            conv_uuid,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
        );
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conv_id_str.clone()),
            conversation_id: conv_id_str,
        })
    }

    /// Deletes a single non-primary Coordinator chat session owned by `bot_id`, preserving the
    /// Bot itself, its home directory, and its primary session. If the deleted session was active,
    /// switches the active pointer back to the Bot's primary session.
    pub async fn delete_bot_chat_session(
        &self,
        bot_id: &str,
        conversation_id: &str,
    ) -> BotResult<BotChatEnsureResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        let conv_uuid = Uuid::parse_str(conversation_id.trim()).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid conversation_id `{conversation_id}`: {err}"
            ))
        })?;
        let Some(_existing_session) = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        else {
            return Err(BotError::NotFound(format!(
                "conversation `{conversation_id}`"
            )));
        };

        let conv_id_str = conv_uuid.to_string();
        let sessions = self.list_bot_chat_sessions(&bot.id).await?;
        let Some(target) = sessions.iter().find(|s| s.conversation_id == conv_id_str) else {
            return Err(BotError::InvalidInput(format!(
                "conversation `{conversation_id}` does not belong to bot `{}` private chat sessions",
                bot.id
            )));
        };
        if target.is_primary {
            return Err(BotError::InvalidInput(format!(
                "cannot delete primary chat session `{conversation_id}` for bot `{}`",
                bot.id
            )));
        }
        let fallback_primary_id = sessions
            .iter()
            .find(|s| s.is_primary && s.conversation_id != conv_id_str)
            .or_else(|| sessions.iter().find(|s| s.conversation_id != conv_id_str))
            .map(|s| s.conversation_id.clone());

        unregister_bot_session(conv_uuid);
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let _ = port
            .cancel_turn(CancelConversationTurn {
                conversation_id: conv_uuid,
                reason: Some("bot child chat session deleted".to_string()),
            })
            .await;

        let _ = db::models::scratch::Scratch::delete_all_by_id(&self.pool, conv_uuid).await;
        Session::delete(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        if let Ok(mut conn) = self.pool.acquire().await
            && let Err(error) = conversations::search::delete_from_index(&mut conn, conv_uuid).await
        {
            tracing::warn!("failed to remove deleted bot child session from search index: {error}");
        }

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let current_active =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key)
                .await
                .ok()
                .flatten()
                .and_then(|mapping| mapping.primary_conversation_id);

        let next_active_id = if current_active.as_deref() == Some(conv_id_str.as_str())
            || current_active.is_none()
        {
            if let Some(primary_id) = fallback_primary_id {
                let metadata = json!({
                    "kind": "bot_coordinator_chat",
                    "homePath": bot.home_path,
                });
                upsert_migration_mapping(
                    &self.pool,
                    MigrationEntityKind::Run,
                    &coordinator_key,
                    &bot.id,
                    Some(primary_id.as_str()),
                    &metadata,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                if let Ok(primary_uuid) = Uuid::parse_str(&primary_id) {
                    register_bot_coordinator_session(
                        primary_uuid,
                        bot.id.clone(),
                        Some(PathBuf::from(&bot.home_path)),
                    );
                }
                primary_id
            } else {
                self.ensure_bot_chat(&bot.id).await?.conversation_id
            }
        } else {
            current_active.unwrap_or_default()
        };

        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(next_active_id.clone()),
            conversation_id: next_active_id,
        })
    }

    /// Populates `last_message_preview` and `last_message_at` on each [`BotRecord`] from the
    /// newest message across all private 1-on-1 Coordinator sessions owned by the Bot (excluding
    /// isolated group conversations and dispatched worker runs). Computing across all sessions
    /// keeps each Bot's activity timestamp and sidebar ordering invariant when switching or
    /// creating sessions.
    pub async fn enrich_bots_with_last_message(&self, bots: &mut [BotRecord]) {
        if bots.is_empty() {
            return;
        }
        if ensure_migration_state_table(&self.pool).await.is_err() {
            return;
        }
        let _ = ensure_bot_v2_schema(&self.pool).await;

        let mut excluded_convs: HashSet<Uuid> = HashSet::new();
        let mut candidate_convs_by_bot_id: HashMap<String, HashSet<Uuid>> = HashMap::new();

        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            for entry in run_mappings {
                let Some(raw_cid) = entry.primary_conversation_id.as_deref() else {
                    continue;
                };
                let Ok(uuid) = Uuid::parse_str(raw_cid) else {
                    continue;
                };
                if entry.legacy_id.starts_with(GROUP_CHAT_CONV_KEY_PREFIX) {
                    excluded_convs.insert(uuid);
                } else if let Some(bot_id) = entry
                    .legacy_id
                    .strip_prefix(COORDINATOR_CHAT_KEY_PREFIX)
                    .or_else(|| {
                        entry
                            .legacy_id
                            .strip_prefix(COORDINATOR_PRIMARY_CHAT_KEY_PREFIX)
                    })
                {
                    candidate_convs_by_bot_id
                        .entry(bot_id.to_string())
                        .or_default()
                        .insert(uuid);
                }
            }
        }
        if let Ok(bot_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in bot_mappings {
                if let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                {
                    candidate_convs_by_bot_id
                        .entry(entry.v2_id)
                        .or_default()
                        .insert(uuid);
                }
            }
        }
        if let Ok(worker_conv_ids) = sqlx::query_scalar::<_, String>(
            "SELECT conversation_id FROM bot_worker_runs WHERE conversation_id IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await
        {
            for raw_cid in worker_conv_ids {
                if let Ok(uuid) = Uuid::parse_str(raw_cid.trim()) {
                    excluded_convs.insert(uuid);
                }
            }
        }

        for bot in bots.iter_mut() {
            let mut conv_ids = candidate_convs_by_bot_id
                .remove(&bot.id)
                .unwrap_or_default();

            if let Ok(Some(project)) =
                Project::find_any_by_root_path(&self.pool, &bot.home_path).await
                && let Ok(workspaces) =
                    Workspace::find_by_project_id_with_status(&self.pool, project.id).await
            {
                for ws in workspaces {
                    if let Ok(ws_sessions) =
                        Session::find_by_workspace_id(&self.pool, ws.workspace.id).await
                    {
                        for session in ws_sessions {
                            conv_ids.insert(session.id);
                        }
                    }
                }
            }

            conv_ids.retain(|uuid| !excluded_convs.contains(uuid));
            if conv_ids.is_empty() {
                continue;
            }

            let mut newest: Option<(String, String, Uuid)> = None;
            for conv_uuid in conv_ids {
                if let Some((preview, timestamp)) =
                    extract_latest_conversation_message_preview(&self.pool, conv_uuid).await
                {
                    let is_newer = match &newest {
                        None => true,
                        Some((_, best_ts, best_id)) => {
                            timestamp > *best_ts || (timestamp == *best_ts && conv_uuid > *best_id)
                        }
                    };
                    if is_newer {
                        newest = Some((preview, timestamp, conv_uuid));
                    }
                }
            }

            if let Some((preview, timestamp, _)) = newest {
                bot.last_message_preview = Some(preview);
                bot.last_message_at = Some(timestamp);
            }
        }
    }

    /// Returns whether legacy connector inheritance selection is required and the number
    /// of migrated Bots and Connector Accounts.
    pub async fn migration_status(&self) -> BotResult<BotMigrationStatusResult> {
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let needs_connector_inheritance_selection = self
            .migrator
            .needs_connector_inheritance_selection()
            .await?;
        let migrated_bot_count =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .len();
        let migrated_account_count =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::ConnectorAccount)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .len();

        Ok(BotMigrationStatusResult {
            needs_connector_inheritance_selection,
            migrated_bot_count,
            migrated_account_count,
        })
    }

    /// Marks the legacy connector inheritance selection prompt as resolved.
    pub async fn migration_resolve(&self) -> BotResult<bool> {
        self.migrator.mark_connector_inheritance_resolved().await?;
        Ok(true)
    }
}
