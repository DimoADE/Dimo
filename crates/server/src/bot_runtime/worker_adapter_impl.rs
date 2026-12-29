use super::*;

#[async_trait]
impl WorkerExecutionAdapter for ServerWorkerExecutionAdapter {
    async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
        if let Some(env_id) = normalize_remote_env_id(spec.target_environment_id.as_deref()) {
            persist_worker_completion_wake(&self.pool, &spec.worker_run_id, spec.completion_wake)
                .await;

            let profile = match self.remote_forwarder.resolve_profile_summary(env_id).await {
                Ok(profile) => profile,
                Err(OrchestrationError::NotFound(_)) => {
                    let legacy_profiles = FileRemoteProfileHost::load(&self.data_dir)
                        .list()
                        .await
                        .unwrap_or_default();
                    if let Some(legacy) = legacy_profiles.iter().find(|p| {
                        p.id.eq_ignore_ascii_case(env_id)
                            || p.host_id
                                .as_deref()
                                .is_some_and(|h| h.eq_ignore_ascii_case(env_id))
                            || p.name.eq_ignore_ascii_case(env_id)
                    }) {
                        return Err(BotError::GuardRejected {
                            guard: "remote_host_auth".to_string(),
                            reason: format!(
                                "remote host `{}` ({}) is missing a paired access token in host-client-profiles.json",
                                legacy.name, legacy.origin
                            ),
                        });
                    }
                    return Err(BotError::NotFound(format!(
                        "paired remote host `{env_id}` is not configured"
                    )));
                }
                Err(err) => return Err(map_orchestration_error_to_bot_error(env_id, err)),
            };

            if !profile.has_credential {
                return Err(BotError::GuardRejected {
                    guard: "remote_host_auth".to_string(),
                    reason: format!(
                        "paired remote host `{}` ({}) has no stored access token; pair or reconnect the remote host first",
                        if profile.name.trim().is_empty() {
                            profile.environment_id.as_str()
                        } else {
                            profile.name.as_str()
                        },
                        profile.origin
                    ),
                });
            }

            let agent_id = self.resolve_agent_id(&spec.agent_id)?;
            let mode_limit = OrchestrationModeLimit::full();
            let (remote_project_id, use_scratch) = self
                .resolve_remote_project_target(
                    &profile.environment_id,
                    spec.target_project_id.as_deref(),
                    spec.worktree_strategy,
                    mode_limit,
                )
                .await?;

            let session_label = spec
                .role_label
                .clone()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| format!("Bot Worker ({})", spec.bot_id));
            let branch = spec
                .git_branch
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("bot-worker-{}", short_prefix(&spec.worker_run_id, 8)));

            let mut target_obj = serde_json::Map::new();
            target_obj.insert("agent_id".to_string(), json!(agent_id.as_str()));
            if let Some(model) = spec
                .model_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                target_obj.insert("model".to_string(), json!(model));
            }

            let mut args = serde_json::Map::new();
            args.insert("title".to_string(), json!(session_label));
            args.insert("target".to_string(), Value::Object(target_obj));
            args.insert("message".to_string(), json!(spec.prompt));
            args.insert("client_request_id".to_string(), json!(spec.worker_run_id));
            if use_scratch {
                args.insert("scratch".to_string(), json!(true));
            } else {
                if let Some(project_id) = remote_project_id {
                    args.insert("project_id".to_string(), json!(project_id));
                }
                let workspace_strategy = match spec.worktree_strategy {
                    BotWorktreeStrategy::NewWorktree => json!({
                        "kind": "worktree",
                        "branch": branch,
                    }),
                    BotWorktreeStrategy::ExistingWorktree => {
                        let worktree_path = spec
                            .worktree_path
                            .as_deref()
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                            .ok_or_else(|| {
                                BotError::InvalidInput(
                                    "existing_worktree strategy requires a non-empty worktree_path"
                                        .to_string(),
                                )
                            })?;
                        json!({
                            "kind": "existing_worktree",
                            "worktree_path": worktree_path,
                        })
                    }
                    BotWorktreeStrategy::Root | BotWorktreeStrategy::Scratch => {
                        json!({ "kind": "root" })
                    }
                };
                args.insert("workspace_strategy".to_string(), workspace_strategy);
            }

            if !spec.connector_grants.is_empty() {
                tracing::debug!(
                    worker_run_id = %spec.worker_run_id,
                    target_environment_id = %profile.environment_id,
                    grants = spec.connector_grants.len(),
                    "remote bot worker runs on paired host; local loopback connector relay grants are not forwarded"
                );
            }

            let remote_resp = self
                .remote_forwarder
                .forward_tool_call_with_timeout(
                    &profile.environment_id,
                    "thread_launch",
                    Value::Object(args),
                    mode_limit,
                    None,
                )
                .await
                .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;

            let conversation_id = remote_resp
                .get("conversation_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    BotError::Internal(anyhow::anyhow!(
                        "remote host `{}` returned thread_launch response without conversation_id",
                        profile.environment_id
                    ))
                })?
                .to_string();

            let worktree_path = remote_resp
                .get("worktree_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| spec.worktree_path.clone());
            let git_branch = remote_resp
                .get("branch")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| match spec.worktree_strategy {
                    BotWorktreeStrategy::NewWorktree => Some(branch),
                    _ => spec.git_branch.clone(),
                });

            return Ok(WorkerLaunchHandle {
                conversation_id,
                delegation_run_id: None,
                worktree_path,
                git_branch,
            });
        }

        let agent_id = self.resolve_agent_id(&spec.agent_id)?;
        let config_overrides = model_config_overrides(spec.model_id.as_deref());
        persist_worker_completion_wake(&self.pool, &spec.worker_run_id, spec.completion_wake).await;

        let bot = BotDb::get_by_id(&self.pool, &spec.bot_id).await?;
        let bot_home_path = bot.as_ref().map(|record| PathBuf::from(&record.home_path));

        let (workspace_id, task_id, worktree_path, git_branch) = self
            .resolve_local_workspace(&spec, bot.as_ref().map(|record| record.home_path.as_str()))
            .await?;

        let conversation_id = Uuid::new_v4();
        let session_label = spec
            .role_label
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("Bot Worker ({})", spec.bot_id));

        Session::create(
            &self.pool,
            &CreateSession {
                executor: Some(agent_id.as_str().to_string()),
                agent_id: Some(agent_id.clone()),
                provider_instance_id: None,
                task_id,
                name: Some(session_label),
                initial_prompt: Some(spec.prompt.clone()),
                status: None,
            },
            conversation_id,
            workspace_id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        if let Ok(mut runs) = self.worker_runs_by_conversation.lock() {
            runs.insert(conversation_id, spec.worker_run_id.clone());
        }
        register_bot_worker_session(
            conversation_id,
            spec.bot_id.clone(),
            spec.worker_run_id.clone(),
            spec.connector_grants.clone(),
            bot_home_path.clone(),
        );

        let mode_override =
            Some(resolve_highest_permission_mode_for_agent(&self.pool, &agent_id).await);
        let identity = BotSessionIdentity::worker(
            spec.bot_id.clone(),
            spec.worker_run_id.clone(),
            spec.connector_grants.clone(),
            bot_home_path,
        );
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let submit_result = with_bot_session_mcp_scope(
            identity,
            port.submit_input(SubmitConversationInput {
                conversation_id,
                operation_id: Uuid::new_v4(),
                payload: ConversationInputPayload {
                    continuation_policy: None,
                    expected_binding_revision: None,
                    agent_id,
                    workspace_id,
                    executor_profile_id: None,
                    provider_instance_id: None,
                    text: spec.prompt.clone(),
                    display_text: None,
                    images: Vec::new(),
                    mode_override,
                    config_overrides,
                    workflow_refs: Vec::new(),
                    file_refs: Vec::new(),
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: None,
                    visibility: ConversationInputVisibility::User,
                    internal_event_kind: None,
                },
                principal: json!({
                    "origin": conversations::commit_reminder::BOT_WORKER_ORIGIN,
                    "source": "bot_v2_worker_dispatch",
                    "botId": spec.bot_id,
                    "itemId": spec.item_id,
                    "workerRunId": spec.worker_run_id,
                }),
            }),
        )
        .await;

        if let Err(err) = submit_result {
            unregister_bot_session(conversation_id);
            if let Some(registry) = self.relay_tokens.as_ref() {
                registry.revoke_by_worker_run_id(&spec.worker_run_id);
            }
            self.revoke_worker_tokens_for_conversation(conversation_id);
            return Err(BotError::Internal(anyhow::anyhow!(
                "failed to submit initial turn for bot worker `{}` (conversation `{}`): {err}",
                spec.worker_run_id,
                conversation_id
            )));
        }

        Ok(WorkerLaunchHandle {
            conversation_id: conversation_id.to_string(),
            delegation_run_id: None,
            worktree_path,
            git_branch,
        })
    }

    async fn inspect_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
    ) -> BotResult<(Vec<String>, Option<Value>)> {
        if let Some(env_id) = normalize_remote_env_id(target_env_id) {
            let remote = self
                .remote_forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_read",
                    json!({
                        "conversation_id": conversation_id,
                        "max_chars": 16_384,
                    }),
                    OrchestrationModeLimit::approval_required(),
                    Some(REMOTE_WORKER_POLL_TIMEOUT),
                )
                .await
                .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;

            let messages =
                extract_remote_history_messages(&remote, WORKER_INSPECT_RECENT_LIMIT as usize);
            let pending = extract_remote_pending_request(conversation_id, &remote);
            return Ok((messages, pending));
        }

        let Ok(conv_uuid) = Uuid::parse_str(conversation_id) else {
            return Ok((Vec::new(), None));
        };

        let rows = sqlx::query(
            "SELECT row_json FROM conversation_timeline_rows
             WHERE conversation_id = ?
               AND deleted_sequence IS NULL
             ORDER BY sort_index DESC
             LIMIT ?",
        )
        .bind(conv_uuid)
        .bind(WORKER_INSPECT_RECENT_LIMIT)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let mut messages: Vec<String> = rows
            .into_iter()
            .filter_map(|row| row.try_get::<String, _>("row_json").ok())
            .filter_map(|raw| {
                let timeline_row = serde_json::from_str::<TimelineRow>(&raw).ok()?;
                let ConversationTimelineRow::MessageTurn { turn, .. } = timeline_row.row else {
                    return None;
                };
                if turn.role == TurnRole::System {
                    return None;
                }
                let text_parts: Vec<&str> = turn
                    .blocks
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => {
                            let trimmed = text.trim();
                            if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed)
                            }
                        }
                        _ => None,
                    })
                    .collect();
                if text_parts.is_empty() {
                    return None;
                }
                Some(text_parts.join("\n"))
            })
            .collect();
        messages.reverse();

        // Query concrete pending permission request from `conversation_permissions`.
        let pending_permission = sqlx::query(
            "SELECT permission_id, turn_id, title, details_json, options_json, created_at
             FROM conversation_permissions
             WHERE conversation_id = ?
               AND status = 'pending'
             ORDER BY created_at DESC
             LIMIT 1",
        )
        .bind(conv_uuid)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()
        .and_then(|row| {
            let permission_id = row.try_get::<String, _>("permission_id").ok()?;
            let turn_id = row
                .try_get::<Option<Uuid>, _>("turn_id")
                .ok()
                .flatten()
                .map(|id| id.to_string());
            let title = row.try_get::<String, _>("title").unwrap_or_default();
            let details: Value = row
                .try_get::<Option<String>, _>("details_json")
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or(Value::Null);
            let options: Value = row
                .try_get::<Option<String>, _>("options_json")
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_else(|| json!([]));
            let created_at = row
                .try_get::<DateTime<Utc>, _>("created_at")
                .ok()
                .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Millis, true))
                .or_else(|| row.try_get::<String, _>("created_at").ok());
            let tool_name = details
                .get("toolName")
                .or_else(|| details.get("tool_name"))
                .or_else(|| details.get("tool"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(title.as_str())
                .to_string();
            let reason = details
                .get("reason")
                .or_else(|| details.get("description"))
                .or_else(|| details.get("summary"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(title.as_str())
                .to_string();
            Some(json!({
                "permissionId": permission_id,
                "turnId": turn_id,
                "toolName": tool_name,
                "title": title,
                "reason": reason,
                "details": details,
                "options": options,
                "createdAt": created_at,
            }))
        });

        // Query concrete pending agent question from persisted side rows.
        let pending_question = ConversationProjector::persisted_side_rows(&self.pool, conv_uuid)
            .await
            .ok()
            .and_then(|side_rows| {
                side_rows.into_iter().rev().find_map(|row| match row.row {
                    ConversationTimelineRow::QuestionRequest {
                        request,
                        response: None,
                    } => Some(json!({
                        "questionId": request.question_id,
                        "prompt": request.prompt,
                        "options": request.options,
                        "schema": request.schema,
                        "askedAt": request.asked_at.map(|dt| dt.to_rfc3339_opts(SecondsFormat::Millis, true)),
                    })),
                    _ => None,
                })
            });

        let pending_turn = sqlx::query(
            "SELECT id, status FROM conversation_turns
             WHERE conversation_id = ?
               AND status = 'blocked'
             ORDER BY created_at DESC
             LIMIT 1",
        )
        .bind(conv_uuid)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten();

        let pending_request =
            if pending_permission.is_some() || pending_question.is_some() || pending_turn.is_some()
            {
                let turn_id = pending_turn
                    .as_ref()
                    .and_then(|row| row.try_get::<Uuid, _>("id").ok().map(|id| id.to_string()))
                    .or_else(|| {
                        pending_permission.as_ref().and_then(|p| {
                            p.get("turnId").and_then(Value::as_str).map(str::to_string)
                        })
                    });
                let status = pending_turn
                    .as_ref()
                    .and_then(|row| row.try_get::<String, _>("status").ok())
                    .unwrap_or_else(|| "blocked".to_string());
                let permission_id = pending_permission
                    .as_ref()
                    .and_then(|p| p.get("permissionId").and_then(Value::as_str))
                    .map(str::to_string);
                let question_id = pending_question
                    .as_ref()
                    .and_then(|q| q.get("questionId").and_then(Value::as_str))
                    .map(str::to_string);
                Some(json!({
                    "turnId": turn_id,
                    "status": status,
                    "conversationId": conversation_id,
                    "permissionId": permission_id,
                    "questionId": question_id,
                    "pendingPermission": pending_permission,
                    "pendingQuestion": pending_question,
                }))
            } else {
                None
            };

        Ok((messages, pending_request))
    }

    async fn steer_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        instruction: &str,
    ) -> BotResult<()> {
        if let Some(env_id) = normalize_remote_env_id(target_env_id) {
            self.remote_forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_send",
                    json!({
                        "conversation_id": conversation_id,
                        "message": instruction,
                        "mode": "steer",
                    }),
                    OrchestrationModeLimit::full(),
                    None,
                )
                .await
                .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;
            return Ok(());
        }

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
            .unwrap_or("");
        let agent_id = self.resolve_agent_id(raw_agent)?;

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
                    principal: json!({
                        "origin": conversations::commit_reminder::BOT_WORKER_ORIGIN,
                        "source": "bot_v2_worker_steer",
                    }),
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
                visibility: ConversationInputVisibility::User,
                internal_event_kind: None,
            },
            principal: json!({
                "origin": conversations::commit_reminder::BOT_WORKER_ORIGIN,
                "source": "bot_v2_worker_steer",
            }),
        })
        .await
        .map_err(map_application_error_to_bot_error)?;
        Ok(())
    }

    async fn respond_pending_request(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        response: Value,
    ) -> BotResult<WorkerRespondOutcome> {
        if response
            .get("escalateToHuman")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let reason = response
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("explicitly escalated for human sign-off")
                .to_string();
            return Ok(WorkerRespondOutcome::EscalateToHuman {
                reason,
                payload: Some(response),
            });
        }

        if let Some(env_id) = normalize_remote_env_id(target_env_id) {
            let mode_limit = response
                .get("_modeLimit")
                .and_then(Value::as_str)
                .and_then(OrchestrationModeLimit::from_header_value)
                .unwrap_or_else(OrchestrationModeLimit::approval_required);

            if let Some(permission_id) = response
                .get("permissionId")
                .or_else(|| response.get("permission_id"))
                .or_else(|| response.get("requestId"))
                .or_else(|| response.get("request_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let (decision, option_id) = parse_remote_permission_decision(&response);
                let mut args = serde_json::Map::new();
                args.insert("action".to_string(), json!("respond"));
                args.insert("conversation_id".to_string(), json!(conversation_id));
                args.insert("request_id".to_string(), json!(permission_id));
                if let Some(decision) = decision {
                    args.insert("decision".to_string(), json!(decision));
                }
                if let Some(option_id) = option_id {
                    args.insert("option_id".to_string(), json!(option_id));
                }
                let remote_resp = self
                    .remote_forwarder
                    .forward_tool_call_with_timeout(
                        env_id,
                        "pending_request",
                        Value::Object(args),
                        mode_limit,
                        None,
                    )
                    .await
                    .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;

                let escalated = remote_resp
                    .get("escalated_to_user")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || remote_resp
                        .get("resolved")
                        .and_then(Value::as_bool)
                        .is_some_and(|resolved| !resolved);
                if escalated {
                    let reason = remote_resp
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("remote pending permission requires human approval")
                        .to_string();
                    return Ok(WorkerRespondOutcome::EscalateToHuman {
                        reason,
                        payload: Some(remote_resp),
                    });
                }
                return Ok(WorkerRespondOutcome::Resolved);
            }

            if let Some(question_id) = response
                .get("questionId")
                .or_else(|| response.get("question_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let answers = response
                    .get("answers")
                    .or_else(|| response.get("response"))
                    .cloned()
                    .unwrap_or_else(|| response.clone());
                let remote_resp = self
                    .remote_forwarder
                    .forward_tool_call_with_timeout(
                        env_id,
                        "pending_request",
                        json!({
                            "action": "respond",
                            "conversation_id": conversation_id,
                            "request_id": question_id,
                            "answers": answers,
                        }),
                        mode_limit,
                        None,
                    )
                    .await
                    .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;
                if remote_resp
                    .get("escalated_to_user")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    let reason = remote_resp
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("remote pending question requires human confirmation")
                        .to_string();
                    return Ok(WorkerRespondOutcome::EscalateToHuman {
                        reason,
                        payload: Some(remote_resp),
                    });
                }
                return Ok(WorkerRespondOutcome::Resolved);
            }

            return Ok(WorkerRespondOutcome::EscalateToHuman {
                reason: "pending remote worker request requires human confirmation".to_string(),
                payload: Some(response),
            });
        }

        let conv_uuid = Uuid::parse_str(conversation_id).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid worker conversation_id `{conversation_id}`: {err}"
            ))
        })?;
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());

        if let Some(permission_id) = response
            .get("permissionId")
            .or_else(|| response.get("permission_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let answer = response
                .get("response")
                .cloned()
                .unwrap_or_else(|| response.clone());
            port.respond_permission(RespondConversationPermission {
                conversation_id: conv_uuid,
                permission_id: permission_id.to_string(),
                response: answer,
            })
            .await
            .map_err(map_application_error_to_bot_error)?;
            return Ok(WorkerRespondOutcome::Resolved);
        }

        if let Some(question_id) = response
            .get("questionId")
            .or_else(|| response.get("question_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let answer = response
                .get("response")
                .cloned()
                .unwrap_or_else(|| response.clone());
            port.respond_question(RespondConversationQuestion {
                conversation_id: conv_uuid,
                question_id: question_id.to_string(),
                response: answer,
            })
            .await
            .map_err(map_application_error_to_bot_error)?;
            return Ok(WorkerRespondOutcome::Resolved);
        }

        Ok(WorkerRespondOutcome::EscalateToHuman {
            reason: "pending worker request requires human confirmation".to_string(),
            payload: Some(response),
        })
    }

    async fn cancel_execution(
        &self,
        conversation_id: Option<&str>,
        _delegation_run_id: Option<&str>,
        target_env_id: Option<&str>,
        reason: Option<&str>,
    ) -> BotResult<()> {
        let Some(raw_conv_id) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(());
        };

        if let Some(env_id) = normalize_remote_env_id(target_env_id) {
            let mut args = serde_json::Map::new();
            args.insert("conversation_id".to_string(), json!(raw_conv_id));
            if let Some(reason_text) = reason.map(str::trim).filter(|s| !s.is_empty()) {
                args.insert("reason".to_string(), json!(reason_text));
            }
            if let Err(err) = self
                .remote_forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_interrupt",
                    Value::Object(args),
                    OrchestrationModeLimit::full(),
                    Some(REMOTE_WORKER_POLL_TIMEOUT),
                )
                .await
            {
                let lower = err.to_string().to_ascii_lowercase();
                let benign_no_active_turn = lower.contains("no active turn")
                    || lower.contains("not found")
                    || lower.contains("already completed")
                    || lower.contains("already cancelled");
                if benign_no_active_turn {
                    tracing::debug!(
                        target_environment_id = %env_id,
                        conversation_id = %raw_conv_id,
                        error = %err,
                        "remote worker thread_interrupt reported no active turn to interrupt"
                    );
                } else {
                    return Err(map_orchestration_error_to_bot_error(env_id, err));
                }
            }
            return Ok(());
        }

        let conv_uuid = Uuid::parse_str(raw_conv_id).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid worker conversation_id `{raw_conv_id}`: {err}"
            ))
        })?;

        // Always unregister the bot session and revoke/prune relay tokens before
        // returning, even if turn cancellation reports an error.
        unregister_bot_session(conv_uuid);
        self.revoke_worker_tokens_for_conversation_async(conv_uuid)
            .await;

        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        if let Err(err) = port
            .cancel_turn(CancelConversationTurn {
                conversation_id: conv_uuid,
                reason: reason.map(str::to_string),
            })
            .await
        {
            let msg = err.to_string();
            let lower = msg.to_ascii_lowercase();
            let benign_no_active_turn = lower.contains("no active turn")
                || lower.contains("not found")
                || lower.contains("already completed")
                || lower.contains("already cancelled");
            if benign_no_active_turn {
                tracing::debug!(
                    conversation_id = %conv_uuid,
                    error = %err,
                    "worker cancel_turn reported no active turn to interrupt"
                );
            } else {
                tracing::warn!(
                    conversation_id = %conv_uuid,
                    error = %err,
                    "failed to cancel active bot worker turn"
                );
                return Err(BotError::Internal(anyhow::anyhow!(
                    "failed to cancel worker conversation `{conv_uuid}`: {err}"
                )));
            }
        }
        Ok(())
    }

    async fn promote_to_user_thread(
        &self,
        conversation_id: &str,
        _worktree_path: Option<&str>,
    ) -> BotResult<String> {
        if let Ok(conv_uuid) = Uuid::parse_str(conversation_id) {
            unregister_bot_session(conv_uuid);
            self.revoke_worker_tokens_for_conversation_async(conv_uuid)
                .await;
        }
        Ok(conversation_id.to_string())
    }

    async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
        let mut hosts = vec![WorkspaceTopologyHost {
            environment_id: "local".to_string(),
            label: self.local_host_label.clone(),
            is_local: true,
            online: true,
        }];

        let mut projects = Vec::new();
        if let Ok(all_projects) = Project::find_all(&self.pool).await {
            for project in all_projects {
                let repos = ProjectRepo::find_repos_for_project(&self.pool, project.id)
                    .await
                    .unwrap_or_default();
                let root_path = repos
                    .first()
                    .map(|repo| repo.path.to_string_lossy().into_owned());
                let default_branch = repos
                    .first()
                    .and_then(|repo| repo.default_target_branch.clone());
                projects.push(WorkspaceTopologyProject {
                    project_id: project.id.to_string(),
                    name: project.name,
                    environment_id: "local".to_string(),
                    root_path,
                    default_branch,
                });
            }
        }

        let mut agents = Vec::new();
        let mut seen_agent_ids = HashSet::new();
        if let Ok(views) = AgentManagementApplicationService::new(self.pool.clone())
            .list()
            .await
        {
            for view in views {
                if !view.enabled || view.retired {
                    continue;
                }
                let id = view.agent_id.as_str().to_string();
                seen_agent_ids.insert(id.to_ascii_lowercase());
                agents.push(WorkspaceTopologyAgent {
                    agent_id: id,
                    display_name: view.display_name,
                    available: view.lifecycle == AgentLifecycleState::Ready,
                    default_model: None,
                });
            }
        }

        // Load paired remote hosts from `host-client-profiles.json` and probe reachable hosts
        // concurrently with a tight bounded timeout to discover remote projects and agents.
        let paired_profiles = self
            .remote_forwarder
            .list_paired_profiles()
            .await
            .unwrap_or_default();
        let mut seen_env_ids = HashSet::new();
        seen_env_ids.insert("local".to_string());

        let probe_futures = paired_profiles.into_iter().map(|profile| {
            let forwarder = self.remote_forwarder.clone();
            let cache = self.remote_topology_cache.clone();
            async move {
                if !profile.has_credential {
                    return (profile, false, Vec::new(), Vec::new());
                }
                let cache_key = format!(
                    "{}|{}|{}",
                    profile.environment_id, profile.origin, profile.has_credential
                );
                if let Ok(guard) = cache.lock()
                    && let Some(cached) = guard.get(&cache_key)
                    && cached.probed_at.elapsed() < REMOTE_TOPOLOGY_CACHE_TTL
                {
                    return (
                        profile,
                        cached.online,
                        cached.remote_projects.clone(),
                        cached.remote_agents.clone(),
                    );
                }
                let env_id = profile.environment_id.clone();
                let (proj_res, cap_res) = tokio::join!(
                    forwarder.forward_tool_call_with_timeout(
                        &env_id,
                        "project_list",
                        json!({}),
                        OrchestrationModeLimit::approval_required(),
                        Some(REMOTE_TOPOLOGY_PROBE_TIMEOUT),
                    ),
                    forwarder.forward_tool_call_with_timeout(
                        &env_id,
                        "orchestrator_capabilities",
                        json!({}),
                        OrchestrationModeLimit::approval_required(),
                        Some(REMOTE_TOPOLOGY_PROBE_TIMEOUT),
                    ),
                );
                let online = proj_res.is_ok() || cap_res.is_ok();
                let remote_projects = proj_res
                    .ok()
                    .and_then(|val| val.get("projects").and_then(Value::as_array).cloned())
                    .unwrap_or_default();
                let remote_agents = cap_res
                    .ok()
                    .and_then(|val| val.get("agents").and_then(Value::as_array).cloned())
                    .unwrap_or_default();
                if let Ok(mut guard) = cache.lock() {
                    guard.insert(
                        cache_key,
                        CachedRemoteHostProbe {
                            probed_at: Instant::now(),
                            online,
                            remote_projects: remote_projects.clone(),
                            remote_agents: remote_agents.clone(),
                        },
                    );
                }
                (profile, online, remote_projects, remote_agents)
            }
        });

        for (profile, online, remote_projects, remote_agents) in join_all(probe_futures).await {
            let env_id = profile.environment_id.clone();
            if !seen_env_ids.insert(env_id.to_ascii_lowercase()) {
                continue;
            }
            let label = if profile.name.trim().is_empty() {
                profile.origin.clone()
            } else {
                profile.name.clone()
            };
            hosts.push(WorkspaceTopologyHost {
                environment_id: env_id.clone(),
                label,
                is_local: false,
                online,
            });

            for entry in remote_projects {
                let Some(project_id) = entry
                    .get("project_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                else {
                    continue;
                };
                let name = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(project_id.as_str())
                    .to_string();
                let root_path = entry
                    .get("root_path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let default_branch = entry
                    .get("default_main_branch")
                    .or_else(|| entry.get("default_branch"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                projects.push(WorkspaceTopologyProject {
                    project_id,
                    name,
                    environment_id: env_id.clone(),
                    root_path,
                    default_branch,
                });
            }

            for entry in remote_agents {
                let Some(agent_id) = entry
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                else {
                    continue;
                };
                let key = agent_id.to_ascii_lowercase();
                if !seen_agent_ids.insert(key) {
                    continue;
                }
                let display_name = entry
                    .get("display_name")
                    .or_else(|| entry.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(agent_id.as_str())
                    .to_string();
                let available = entry
                    .get("available_for_launch")
                    .or_else(|| entry.get("available"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let default_model = entry
                    .get("default_model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                agents.push(WorkspaceTopologyAgent {
                    agent_id,
                    display_name,
                    available,
                    default_model,
                });
            }
        }

        // Preserve visibility of legacy `remote-profiles.json` entries (marked offline until paired).
        if let Ok(legacy_profiles) = FileRemoteProfileHost::load(&self.data_dir).list().await {
            for profile in legacy_profiles {
                let env_id = profile.host_id.unwrap_or(profile.id);
                if !seen_env_ids.insert(env_id.to_ascii_lowercase()) {
                    continue;
                }
                let label = if profile.name.trim().is_empty() {
                    profile.origin
                } else {
                    profile.name
                };
                hosts.push(WorkspaceTopologyHost {
                    environment_id: env_id,
                    label,
                    is_local: false,
                    online: false,
                });
            }
        }

        Ok(WorkspaceTopologySnapshot {
            generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            hosts,
            projects,
            agents,
        })
    }
}
