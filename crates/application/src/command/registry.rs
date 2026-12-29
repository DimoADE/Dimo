use super::*;

pub struct CommandRegistry<R> {
    pub(super) core: Arc<ApplicationCore<R>>,
}

impl<R> Clone for CommandRegistry<R> {
    fn clone(&self) -> Self {
        Self {
            core: Arc::clone(&self.core),
        }
    }
}

impl<R> CommandRegistry<R>
where
    R: ConversationRepository,
{
    pub fn new(core: ApplicationCore<R>) -> Self {
        Self {
            core: Arc::new(core),
        }
    }

    pub fn from_core(core: Arc<ApplicationCore<R>>) -> Self {
        Self { core }
    }

    pub fn core(&self) -> &Arc<ApplicationCore<R>> {
        &self.core
    }

    pub async fn execute_name(
        &self,
        principal: &Principal,
        command: &str,
        operation_id: OperationId,
        args: serde_json::Value,
    ) -> Result<CommandResponse<serde_json::Value>, ErrorEnvelope> {
        if let Ok(registered) = RegisteredCommand::from_str(command) {
            return Box::pin(self.execute(principal, registered, operation_id, args)).await;
        }
        let data = Box::pin(self.core.execute_dynamic_domain(principal, command, args))
            .await
            .map_err(|error| {
                let mut envelope = error.into_envelope();
                if matches!(envelope.code, ErrorCode::NotFound) {
                    envelope.message = format!("command `{command}` is not registered");
                }
                envelope.operation_id = operation_id;
                envelope
            })?;
        Ok(CommandResponse::new(operation_id, data))
    }

    pub async fn execute(
        &self,
        principal: &Principal,
        command: RegisteredCommand,
        operation_id: OperationId,
        args: serde_json::Value,
    ) -> Result<CommandResponse<serde_json::Value>, ErrorEnvelope> {
        let data = match command {
            RegisteredCommand::Domain(domain) => {
                Box::pin(self.core.execute_domain(principal, domain, args))
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?
            }
            RegisteredCommand::WorkflowPublish
            | RegisteredCommand::WorkflowValidate
            | RegisteredCommand::WorkflowStart
            | RegisteredCommand::WorkflowDebug
            | RegisteredCommand::WorkflowShow
            | RegisteredCommand::WorkflowVersion
            | RegisteredCommand::WorkflowList
            | RegisteredCommand::WorkflowVersions
            | RegisteredCommand::WorkflowRuns
            | RegisteredCommand::WorkflowSteps
            | RegisteredCommand::WorkflowEvents
            | RegisteredCommand::WorkflowCompleteStep
            | RegisteredCommand::WorkflowDecide
            | RegisteredCommand::WorkflowCancel
            | RegisteredCommand::WorkflowResume
            | RegisteredCommand::WorkflowPause
            | RegisteredCommand::WorkflowResumeRun
            | RegisteredCommand::WorkflowAcceptCandidate
            | RegisteredCommand::WorkflowPauseStep
            | RegisteredCommand::WorkflowStepInput
            | RegisteredCommand::WorkflowFork
            | RegisteredCommand::WorkflowDelete => {
                Box::pin(self.execute_workflow_command(principal, command, operation_id, args))
                    .await?
            }
            _ => {
                Box::pin(self.execute_conversation_command(principal, command, operation_id, args))
                    .await?
            }
        };

        Ok(CommandResponse::new(operation_id, data))
    }

    pub(super) async fn execute_conversation_command(
        &self,
        principal: &Principal,
        command: RegisteredCommand,
        operation_id: OperationId,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, ErrorEnvelope> {
        let data = match command {
            RegisteredCommand::ConversationList => {
                let args =
                    serde_json::from_value::<ConversationListArgs>(args).map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                let result = self
                    .core
                    .list_conversations(
                        principal,
                        ListConversations {
                            workspace_id: args.workspace_id,
                        },
                    )
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::to_value(result).map_err(|error| {
                    ErrorEnvelope::new(
                        ErrorCode::Internal,
                        format!("failed to serialize {} result: {error}", command.as_str()),
                        false,
                        operation_id,
                    )
                })?
            }
            RegisteredCommand::ConversationListRecent => {
                let args = if args.is_null() {
                    ConversationListRecentArgs {
                        limit: None,
                        since_days: None,
                        project_id: None,
                    }
                } else {
                    parse_args::<ConversationListRecentArgs>(command, operation_id, args)?
                };
                let result = self
                    .core
                    .list_recent_conversations(
                        principal,
                        ListRecentConversations {
                            since_days: args.since_days.unwrap_or(3),
                            project_id: args.project_id,
                            limit: args.limit.unwrap_or(100),
                        },
                    )
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::to_value(result).map_err(|error| {
                    ErrorEnvelope::new(
                        ErrorCode::Internal,
                        format!("failed to serialize {} result: {error}", command.as_str()),
                        false,
                        operation_id,
                    )
                })?
            }
            RegisteredCommand::ConversationCatalog => {
                let result = self
                    .core
                    .conversation_catalog(principal)
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::to_value(result).map_err(|error| {
                    ErrorEnvelope::new(
                        ErrorCode::Internal,
                        format!("failed to serialize {} result: {error}", command.as_str()),
                        false,
                        operation_id,
                    )
                })?
            }
            RegisteredCommand::ConversationArchive => {
                let args =
                    serde_json::from_value::<ConversationArchiveArgs>(args).map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                self.core
                    .archive_conversation(principal, args.conversation_id)
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::json!({ "ok": true })
            }
            RegisteredCommand::ConversationSetPinned => {
                let args = parse_args::<ConversationSetPinnedArgs>(command, operation_id, args)?;
                self.core
                    .set_conversation_pinned(principal, args.conversation_id, args.pinned)
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::json!({ "ok": true })
            }
            RegisteredCommand::ConversationDelete => {
                let args =
                    serde_json::from_value::<ConversationArchiveArgs>(args).map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                self.core
                    .delete_conversation(principal, args.conversation_id)
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::json!({ "ok": true })
            }
            RegisteredCommand::ConversationRename => {
                let args = parse_args::<ConversationRenameArgs>(command, operation_id, args)?;
                self.core
                    .rename_conversation(principal, args.conversation_id, args.title)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serde_json::json!({ "ok": true })
            }
            RegisteredCommand::ConversationSetStatus => {
                let args = parse_args::<ConversationSetStatusArgs>(command, operation_id, args)?;
                self.core
                    .set_conversation_status(principal, args.conversation_id, args.status)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serde_json::json!({ "ok": true })
            }
            RegisteredCommand::ConversationSetSessionMode => {
                let args =
                    parse_args::<ConversationSetSessionModeArgs>(command, operation_id, args)?;
                self.core
                    .set_session_mode(principal, args.conversation_id, args.mode_id)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serde_json::json!({ "ok": true })
            }
            RegisteredCommand::ConversationSetSessionConfig => {
                let args =
                    parse_args::<ConversationSetSessionConfigArgs>(command, operation_id, args)?;
                self.core
                    .set_session_config_option(
                        principal,
                        args.conversation_id,
                        args.key,
                        args.value,
                    )
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serde_json::json!({ "ok": true })
            }
            RegisteredCommand::ConversationWorkspaceCreate => {
                let args = serde_json::from_value::<ConversationWorkspaceCreateArgs>(args)
                    .map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                let result = self
                    .core
                    .create_conversation_workspace(
                        principal,
                        CreateConversationWorkspace {
                            project_id: args.project_id,
                            name: args.name,
                            branch: args.branch,
                        },
                    )
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::to_value(result).map_err(|error| {
                    ErrorEnvelope::new(
                        ErrorCode::Internal,
                        format!("failed to serialize {} result: {error}", command.as_str()),
                        false,
                        operation_id,
                    )
                })?
            }
            RegisteredCommand::ConversationWorkspaceEntries => {
                let args =
                    parse_args::<ConversationWorkspaceEntriesArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .conversation_workspace_entries(principal, args.workspace_id)
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::to_value(result).map_err(|error| {
                    ErrorEnvelope::new(
                        ErrorCode::Internal,
                        format!("failed to serialize {} result: {error}", command.as_str()),
                        false,
                        operation_id,
                    )
                })?
            }
            RegisteredCommand::ConversationSlashCommands => {
                let args =
                    parse_args::<ConversationSlashCommandsArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .conversation_slash_commands(
                        principal,
                        args.agent_id,
                        args.workspace_id,
                        args.conversation_id,
                    )
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::to_value(result).map_err(|error| {
                    ErrorEnvelope::new(
                        ErrorCode::Internal,
                        format!("failed to serialize {} result: {error}", command.as_str()),
                        false,
                        operation_id,
                    )
                })?
            }
            RegisteredCommand::ConversationCreate => {
                let args =
                    serde_json::from_value::<ConversationCreateArgs>(args).map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                let result = self
                    .core
                    .create_conversation(
                        principal,
                        CreateConversation {
                            workspace_id: args.workspace_id,
                            agent_id: args.agent_id,
                            title: args.title,
                            initial_prompt: args.initial_prompt,
                        },
                    )
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::to_value(result).map_err(|error| {
                    ErrorEnvelope::new(
                        ErrorCode::Internal,
                        format!("failed to serialize {} result: {error}", command.as_str()),
                        false,
                        operation_id,
                    )
                })?
            }
            RegisteredCommand::ConversationChildCreate => {
                let args = parse_args::<ConversationChildCreateArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .create_child_conversation(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationOutput => {
                let args = parse_args::<ConversationOutputArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .conversation_output(principal, args.conversation_id)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationStartTurn => {
                let args =
                    serde_json::from_value::<ConversationStartTurnArgs>(args).map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                let result = self
                    .core
                    .start_conversation_turn(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::to_value(result).map_err(|error| {
                    ErrorEnvelope::new(
                        ErrorCode::Internal,
                        format!("failed to serialize {} result: {error}", command.as_str()),
                        false,
                        operation_id,
                    )
                })?
            }
            RegisteredCommand::ConversationSteer => {
                let args =
                    serde_json::from_value::<ConversationSteerArgs>(args).map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                let result = self
                    .core
                    .steer_conversation_turn(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationSubmitFeedback => {
                let args = serde_json::from_value::<ConversationSubmitFeedbackArgs>(args).map_err(
                    |error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    },
                )?;
                let result = self
                    .core
                    .submit_conversation_feedback(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationListFeedback => {
                let args = serde_json::from_value::<ConversationListFeedbackArgs>(args).map_err(
                    |error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    },
                )?;
                let result = self
                    .core
                    .list_conversation_feedback(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationSalvageFeedback => {
                let args = serde_json::from_value::<ConversationSalvageFeedbackArgs>(args)
                    .map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                let result = self
                    .core
                    .salvage_conversation_feedback(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationDismissFeedback => {
                let args = serde_json::from_value::<ConversationDismissFeedbackArgs>(args)
                    .map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                let result = self
                    .core
                    .dismiss_conversation_feedback(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationInputSubmit => {
                let args = serde_json::from_value::<ConversationInputSubmitArgs>(args).map_err(
                    |error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    },
                )?;
                let result = self
                    .core
                    .submit_conversation_input(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationInputList => {
                let args =
                    serde_json::from_value::<ConversationInputListArgs>(args).map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                let result = self
                    .core
                    .list_conversation_inputs(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationRelationList => {
                let args = serde_json::from_value::<ConversationRelationListArgs>(args).map_err(
                    |error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    },
                )?;
                let result = self
                    .core
                    .list_conversation_relations(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationInputUpdate => {
                let args = serde_json::from_value::<ConversationInputUpdateArgs>(args).map_err(
                    |error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    },
                )?;
                let result = self
                    .core
                    .update_conversation_input(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationInputReorder => {
                let args = serde_json::from_value::<ConversationInputReorderArgs>(args).map_err(
                    |error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    },
                )?;
                let result = self
                    .core
                    .reorder_conversation_input(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationInputCancel => {
                let args = serde_json::from_value::<ConversationInputCancelArgs>(args).map_err(
                    |error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    },
                )?;
                let result = self
                    .core
                    .cancel_conversation_input(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationInputSetEditing => {
                let args = serde_json::from_value::<ConversationInputSetEditingArgs>(args)
                    .map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                let result = self
                    .core
                    .set_conversation_input_editing(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::ConversationRespondPermission => {
                let args = serde_json::from_value::<ConversationRespondPermissionArgs>(args)
                    .map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                self.core
                    .respond_conversation_permission(principal, args.request)
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::Value::Null
            }
            RegisteredCommand::ConversationRespondQuestion => {
                let args = serde_json::from_value::<ConversationRespondQuestionArgs>(args)
                    .map_err(|error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    })?;
                self.core
                    .respond_conversation_question(principal, args.request)
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::Value::Null
            }
            RegisteredCommand::ConversationCancelTurn => {
                let args = serde_json::from_value::<ConversationCancelTurnArgs>(args).map_err(
                    |error| {
                        ErrorEnvelope::new(
                            ErrorCode::BadRequest,
                            format!("invalid arguments for {}: {error}", command.as_str()),
                            false,
                            operation_id,
                        )
                    },
                )?;
                self.core
                    .cancel_conversation_turn(principal, args.request)
                    .await
                    .map_err(|error| {
                        let mut envelope = error.into_envelope();
                        envelope.operation_id = operation_id;
                        envelope
                    })?;
                serde_json::Value::Null
            }
            RegisteredCommand::ConversationAttach => {
                let args = parse_args::<ConversationAttachArgs>(command, operation_id, args)?;
                let result = attach_registered_subscription(&self.core, principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            _ => unreachable!("non-conversation command routed to execute_conversation_command"),
        };
        Ok(data)
    }

    pub(super) async fn execute_workflow_command(
        &self,
        principal: &Principal,
        command: RegisteredCommand,
        operation_id: OperationId,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, ErrorEnvelope> {
        let data = match command {
            RegisteredCommand::WorkflowPublish => {
                let args = parse_args::<WorkflowPublishArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .publish_workflow(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowValidate => {
                let args = parse_args::<WorkflowValidateArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .validate_workflow(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowStart => {
                let args = parse_args::<WorkflowStartArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .start_workflow(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowDebug => {
                let args = parse_args::<WorkflowDebugArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .debug_workflow(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowShow => {
                let args = parse_args::<WorkflowRunArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .show_workflow(principal, args.run_id)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowVersion => {
                let args = parse_args::<WorkflowVersionArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .workflow_version(principal, args.version_id)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowList => {
                let args = parse_args::<WorkflowListArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .workflow_definitions(principal, args.limit)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowVersions => {
                let args = parse_args::<WorkflowVersionsArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .workflow_versions(principal, args.definition_id, args.limit)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowRuns => {
                let args = parse_args::<WorkflowVersionsArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .workflow_runs(principal, args.definition_id, args.limit)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowSteps => {
                let args = parse_args::<WorkflowRunArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .workflow_steps(principal, args.run_id)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowEvents => {
                let args = parse_args::<WorkflowEventsArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .workflow_events(principal, args.run_id, args.after_sequence, args.limit)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowCompleteStep => {
                let args = parse_args::<WorkflowCompleteStepArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .complete_workflow_step(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowDecide => {
                let args = parse_args::<WorkflowDecideArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .decide_workflow(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowCancel => {
                let args = parse_args::<WorkflowCancelArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .cancel_workflow(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowResume => {
                let args = parse_args::<WorkflowResumeArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .resume_workflow(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowPause => {
                let args = parse_args::<WorkflowPauseArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .pause_workflow(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowResumeRun => {
                let args = parse_args::<WorkflowResumeRunArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .resume_paused_workflow(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowAcceptCandidate => {
                let args = parse_args::<WorkflowAcceptCandidateArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .accept_workflow_candidate(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowPauseStep => {
                let args = parse_args::<WorkflowPauseStepArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .pause_workflow_step(principal, args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowStepInput => {
                let args = parse_args::<WorkflowStepInputArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .submit_workflow_step_input(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowFork => {
                let args = parse_args::<WorkflowForkArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .fork_workflow_from_step(principal, operation_id.as_uuid(), args.request)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            RegisteredCommand::WorkflowDelete => {
                let args = parse_args::<WorkflowDeleteArgs>(command, operation_id, args)?;
                let result = self
                    .core
                    .delete_workflow_definition(principal, args.definition_id)
                    .await
                    .map_err(|error| with_operation_id(error, operation_id))?;
                serialize_result(command, operation_id, result)?
            }
            _ => unreachable!("non-workflow command routed to execute_workflow_command"),
        };

        Ok(data)
    }
}

pub(super) fn parse_args<T: for<'de> Deserialize<'de>>(
    command: RegisteredCommand,
    operation_id: OperationId,
    args: serde_json::Value,
) -> Result<T, ErrorEnvelope> {
    crate::decode_command_args_shaped(args, command.arg_shape()).map_err(|error| {
        ErrorEnvelope::new(
            ErrorCode::BadRequest,
            format!("invalid arguments for {}: {error}", command.as_str()),
            false,
            operation_id,
        )
    })
}

#[derive(Deserialize)]
pub(super) struct ConversationAttachArgs {
    pub(super) request: SubscriptionRequest,
}

pub(super) async fn attach_registered_subscription<R>(
    core: &ApplicationCore<R>,
    principal: &Principal,
    request: SubscriptionRequest,
) -> Result<remote_protocol::SubscriptionBootstrap, crate::ApplicationError>
where
    R: ConversationRepository,
{
    match request.resource {
        SubscriptionResource::Conversation {
            conversation_id,
            after_sequence,
        } => {
            core.attach_conversation(
                principal,
                request.subscription_id,
                conversation_id,
                after_sequence,
                &NoopConversationSubscriptions,
            )
            .await
        }
        SubscriptionResource::WorkflowRun {
            run_id,
            after_sequence,
        } => {
            core.attach_workflow_run(principal, request.subscription_id, run_id, after_sequence)
                .await
        }
        SubscriptionResource::HostEvent { .. } | SubscriptionResource::PatchStream { .. } => {
            Err(crate::ApplicationError::bad_request(
                "host_event and patch_stream attach over the Host WebSocket",
            ))
        }
    }
}

pub(super) fn with_operation_id(
    error: crate::ApplicationError,
    operation_id: OperationId,
) -> ErrorEnvelope {
    let mut envelope = error.into_envelope();
    envelope.operation_id = operation_id;
    envelope
}

pub(super) fn serialize_result(
    command: RegisteredCommand,
    operation_id: OperationId,
    result: impl serde::Serialize,
) -> Result<serde_json::Value, ErrorEnvelope> {
    serde_json::to_value(result).map_err(|error| {
        ErrorEnvelope::new(
            ErrorCode::Internal,
            format!("failed to serialize {} result: {error}", command.as_str()),
            false,
            operation_id,
        )
    })
}
