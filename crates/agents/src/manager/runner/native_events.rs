//! Stream event normalization (`ToolCall`, `ToolResult`, cumulative `TerminalOutputDelta`,
//! `PermissionRequested` with `ToolDetail` & non-interrupting `Deny`, `QuestionRequested`
//! elicitation bridge, `PlanUpdated`, `UsageUpdated`, `AssistantMessage` fallback, and
//! subagent updates) for `AgentConnectionRunner::run_native`.

use serde_json::{Map, Value, json};

pub(in crate::manager) use super::native_event_helpers::classify_native_turn_error;
use super::{
    native_event_helpers::{
        build_permission_details, build_question_elicitation_payload,
        derive_native_tool_result_status, format_file_change_diff_preview,
        format_tool_result_content, parse_cache_tier,
    },
    *,
};
use crate::{
    engine::{
        EngineEvent, EngineHandle, EnginePermissionDecision, NativeEngineDriver,
        is_placeholder_engine_session_id,
    },
    events::AgentPlanEntry,
    permissions::{AgentPermissionOption, AgentPermissionRequest, AgentPermissionResponse},
};

#[derive(Debug, Default)]
pub(in crate::manager) struct NativeTurnState {
    pub(in crate::manager) terminal_buffers: HashMap<String, String>,
    pub(in crate::manager) tool_names: HashMap<String, String>,
    pub(in crate::manager) running_tool_calls: std::collections::HashSet<String>,
    pub(in crate::manager) streamed_assistant_text: bool,
    pub(in crate::manager) last_streamed_message_id: Option<String>,
    pub(in crate::manager) streamed_assistant_buffer: String,
    pub(in crate::manager) accumulated_usage: Option<AgentUsage>,
    pub(in crate::manager) in_retry: bool,
    pub(in crate::manager) silence_waiting_emitted: bool,
}

impl AgentConnectionRunner {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::manager) async fn handle_native_stream_event(
        &self,
        driver: &Arc<dyn NativeEngineDriver>,
        handle: &EngineHandle,
        custom_base_url: bool,
        requested_model: Option<&str>,
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        event: EngineEvent,
        char_accumulator: &mut usize,
        turn_state: &mut NativeTurnState,
    ) -> bool {
        if matches!(
            &event,
            EngineEvent::AssistantTextDelta { text, .. } if !text.is_empty()
        ) || matches!(
            &event,
            EngineEvent::AssistantMessage { text, .. } if !text.is_empty()
        ) || matches!(
            &event,
            EngineEvent::ThinkingDelta { thinking, .. } if !thinking.is_empty()
        ) || matches!(
            &event,
            EngineEvent::ToolCall { .. }
                | EngineEvent::ToolResult { .. }
                | EngineEvent::TerminalOutputDelta { .. }
                | EngineEvent::PlanUpdated { .. }
                | EngineEvent::SubagentSpawned { .. }
                | EngineEvent::SubagentUpdated { .. }
                | EngineEvent::SubagentCompleted { .. }
                | EngineEvent::PermissionRequested { .. }
                | EngineEvent::QuestionRequested { .. }
        ) {
            turn_state.in_retry = false;
            turn_state.silence_waiting_emitted = false;
        }
        match event {
            EngineEvent::SessionInitialized {
                session_id: maybe_ext_id,
                model,
                slash_commands,
            } => {
                self.update_native_controls_from_session_init(
                    session_id,
                    model.as_deref(),
                    &slash_commands,
                )
                .await;
                if let Some(ext_id) = maybe_ext_id.filter(|s| !is_placeholder_engine_session_id(s))
                {
                    handle.set_external_session_id(Some(ext_id.clone()));
                    self.session_map
                        .write()
                        .await
                        .insert(session_id, ext_id.clone());
                    self.emit_session_linked(session_id, ext_id).await;
                }
                false
            }
            EngineEvent::AssistantTextDelta {
                message_id, text, ..
            } => {
                if !text.is_empty() {
                    if let (Some(prev), Some(curr)) =
                        (&turn_state.last_streamed_message_id, &message_id)
                        && prev != curr
                    {
                        turn_state.streamed_assistant_buffer.clear();
                    }
                    turn_state.streamed_assistant_text = true;
                    if message_id.is_some() {
                        turn_state.last_streamed_message_id = message_id;
                    }
                    turn_state.streamed_assistant_buffer.push_str(&text);
                    *char_accumulator = char_accumulator.saturating_add(text.len());
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::MessageChunk {
                            content: AgentContentBlock::Text { text },
                        },
                    );
                }
                false
            }
            EngineEvent::AssistantMessage {
                message_id, text, ..
            } => {
                let text_already_streamed = turn_state.streamed_assistant_text
                    && !turn_state.streamed_assistant_buffer.is_empty()
                    && (turn_state.streamed_assistant_buffer == text
                        || turn_state.streamed_assistant_buffer.ends_with(&text));
                let same_message_id = turn_state.streamed_assistant_text
                    && match (&message_id, &turn_state.last_streamed_message_id) {
                        (Some(a), Some(b)) => a == b,
                        _ => true,
                    };
                let unstreamed_suffix = if turn_state.streamed_assistant_text
                    && !turn_state.streamed_assistant_buffer.is_empty()
                {
                    text.strip_prefix(&turn_state.streamed_assistant_buffer)
                        .map(str::to_string)
                } else {
                    None
                };
                if !text_already_streamed
                    && (!same_message_id || unstreamed_suffix.is_some())
                    && !text.is_empty()
                {
                    let emit_text = unstreamed_suffix.unwrap_or(text);
                    if !emit_text.is_empty() {
                        if let (Some(prev), Some(curr)) =
                            (&turn_state.last_streamed_message_id, &message_id)
                            && prev != curr
                            && !turn_state.streamed_assistant_buffer.ends_with(&emit_text)
                        {
                            turn_state.streamed_assistant_buffer.clear();
                        }
                        turn_state.streamed_assistant_text = true;
                        if message_id.is_some() {
                            turn_state.last_streamed_message_id = message_id;
                        }
                        turn_state.streamed_assistant_buffer.push_str(&emit_text);
                        *char_accumulator = char_accumulator.saturating_add(emit_text.len());
                        self.emit(
                            Some(session_id),
                            Some(prompt_id),
                            AgentEvent::MessageChunk {
                                content: AgentContentBlock::Text { text: emit_text },
                            },
                        );
                    }
                }
                false
            }
            EngineEvent::ThinkingDelta { thinking, .. } => {
                if !thinking.is_empty() {
                    *char_accumulator = char_accumulator.saturating_add(thinking.len());
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::ThoughtChunk {
                            content: AgentContentBlock::Text { text: thinking },
                        },
                    );
                }
                false
            }
            EngineEvent::ToolCall {
                parent_tool_use_id,
                tool_use_id,
                tool_name,
                input,
                ..
            } => {
                turn_state.streamed_assistant_text = false;
                turn_state.last_streamed_message_id = None;
                turn_state.streamed_assistant_buffer.clear();
                let id = tool_use_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                turn_state.tool_names.insert(id.clone(), tool_name.clone());
                turn_state.running_tool_calls.insert(id.clone());
                let cls =
                    driver.classify_tool_call(&tool_name, &input, parent_tool_use_id.as_deref());
                let frame_meta = cls.meta.as_ref().and_then(Value::as_object).cloned();
                let meta = self
                    .fold_air_tool_meta(&id, frame_meta, true)
                    .await
                    .map(Value::Object)
                    .or(cls.meta);
                let content = if tool_name == "fileChange" {
                    format_file_change_diff_preview(&input)
                } else {
                    None
                };
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::ToolCall {
                        tool_call: AgentToolCall {
                            id,
                            title: cls.title,
                            status: Some("in_progress".to_string()),
                            content,
                            kind: Some(cls.semantic_kind),
                            input_preview: serde_json::to_string(&input).ok(),
                            meta,
                            images: Vec::new(),
                        },
                    },
                );
                false
            }
            EngineEvent::ToolResult {
                tool_use_id,
                is_error,
                content,
                ..
            } => {
                turn_state.streamed_assistant_text = false;
                turn_state.last_streamed_message_id = None;
                turn_state.streamed_assistant_buffer.clear();
                if let Some(id) = tool_use_id {
                    turn_state.running_tool_calls.remove(&id);
                    let tool_name = turn_state.tool_names.remove(&id);
                    let buffered = turn_state.terminal_buffers.remove(&id);
                    let status = derive_native_tool_result_status(is_error, &content);
                    let is_failed = is_error || matches!(status.as_str(), "failed" | "denied");
                    let cli_transport_blocked = if is_failed {
                        crate::engine::detect_dimo_cli_sandbox_transport_blocked(
                            tool_name.as_deref(),
                            Some(&id),
                            &content,
                            buffered.as_deref(),
                        )
                    } else {
                        None
                    };
                    let sandbox_blocked = if cli_transport_blocked.is_none()
                        && driver.kind() == Some(crate::engine::NativeEngineKind::CodexNative)
                        && is_failed
                    {
                        let additional_dirs = self.current_additional_directories().await;
                        crate::engine::detect_codex_cross_directory_sandbox_blocked(
                            tool_name.as_deref(),
                            Some(&id),
                            &content,
                            buffered.as_deref(),
                            &self.snapshot.working_dir,
                            &additional_dirs,
                        )
                    } else {
                        None
                    };
                    let formatted =
                        format_tool_result_content(tool_name.as_deref(), &content, buffered);
                    let mut meta_obj = self.fold_air_tool_meta(&id, None, false).await;
                    if let Some(ref blocked) = cli_transport_blocked
                        && let Ok(blocked_value) = serde_json::to_value(blocked)
                    {
                        meta_obj
                            .get_or_insert_with(Map::new)
                            .insert("dimoCliSandboxTransportBlocked".to_string(), blocked_value);
                    }
                    if let Some(ref blocked) = sandbox_blocked
                        && let Ok(blocked_value) = serde_json::to_value(blocked)
                    {
                        meta_obj
                            .get_or_insert_with(Map::new)
                            .insert("crossDirectorySandboxBlocked".to_string(), blocked_value);
                    }
                    let meta = meta_obj.map(Value::Object);
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::ToolCallUpdate {
                            update: AgentToolCallUpdate {
                                id,
                                title: None,
                                status: Some(status),
                                content: formatted,
                                input_preview: None,
                                meta,
                                images: Vec::new(),
                            },
                        },
                    );
                    if let Some(blocked) = cli_transport_blocked {
                        self.emit(
                            Some(session_id),
                            Some(prompt_id),
                            AgentEvent::RawAcpDiagnostic {
                                raw: crate::engine::dimo_cli_sandbox_transport_blocked_diagnostic(
                                    &blocked,
                                ),
                            },
                        );
                    }
                    if let Some(blocked) = sandbox_blocked {
                        self.emit(
                            Some(session_id),
                            Some(prompt_id),
                            AgentEvent::RawAcpDiagnostic {
                                raw: crate::engine::cross_directory_sandbox_blocked_diagnostic(
                                    &blocked,
                                ),
                            },
                        );
                    }
                }
                false
            }
            EngineEvent::TerminalOutputDelta {
                call_id: Some(id),
                delta,
                ..
            } => {
                const MAX_TERMINAL_BUFFER_BYTES: usize = 512 * 1024;
                let buf = turn_state.terminal_buffers.entry(id.clone()).or_default();
                buf.push_str(&delta);
                if buf.len() > MAX_TERMINAL_BUFFER_BYTES {
                    let mut trim_at = buf.len() - MAX_TERMINAL_BUFFER_BYTES;
                    while trim_at < buf.len() && !buf.is_char_boundary(trim_at) {
                        trim_at += 1;
                    }
                    buf.drain(..trim_at);
                }
                let cumulative = buf.clone();
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::ToolCallUpdate {
                        update: AgentToolCallUpdate {
                            id,
                            title: None,
                            status: Some("in_progress".to_string()),
                            content: Some(cumulative),
                            input_preview: None,
                            meta: None,
                            images: Vec::new(),
                        },
                    },
                );
                false
            }
            EngineEvent::PermissionRequested {
                permission_id,
                tool_name,
                input,
                decision_reason,
                blocked_path,
                options: engine_options,
                ..
            } => {
                let perm_id = uuid::Uuid::parse_str(&permission_id)
                    .map(AgentPermissionId)
                    .unwrap_or_else(|_| AgentPermissionId::new());
                let options = if engine_options.is_empty() {
                    vec![
                        AgentPermissionOption {
                            id: "allow_once".to_string(),
                            label: "Allow".to_string(),
                            kind: crate::permissions::AgentPermissionOptionKind::AllowOnce,
                            description: None,
                        },
                        AgentPermissionOption {
                            id: "allow_always".to_string(),
                            label: "Always Allow".to_string(),
                            kind: crate::permissions::AgentPermissionOptionKind::AllowAlways,
                            description: None,
                        },
                        AgentPermissionOption {
                            id: "reject_once".to_string(),
                            label: "Deny".to_string(),
                            kind: crate::permissions::AgentPermissionOptionKind::RejectOnce,
                            description: None,
                        },
                    ]
                } else {
                    engine_options
                };
                let details = Some(build_permission_details(
                    &**driver,
                    &permission_id,
                    &tool_name,
                    &input,
                    decision_reason.as_deref(),
                    blocked_path.as_deref(),
                ));
                let revision = self.allocate_permission_revision();
                let request = AgentPermissionRequest {
                    id: perm_id,
                    session_id,
                    title: tool_name,
                    details,
                    options: options.clone(),
                    revision,
                };

                let force_manual = Self::is_plan_approval_tool(&request.title)
                    || self.is_session_in_plan_mode(session_id).await;
                let auto_resp = if force_manual {
                    None
                } else {
                    let configured = *self.auto_approve_mode.lock().await;
                    let auto_mode =
                        effective_auto_approve_mode(configured, &self.session_controls, session_id)
                            .await;
                    decide_auto_permission_response(auto_mode, &request)
                };
                if let Some(auto_resp) = auto_resp {
                    let is_cancelled = matches!(auto_resp, AgentPermissionResponse::Cancelled);
                    let selected_id = match &auto_resp {
                        AgentPermissionResponse::Selected { option_id, .. } => {
                            Some(option_id.clone())
                        }
                        AgentPermissionResponse::Cancelled => None,
                    };
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::PermissionResponded {
                            permission_id: perm_id,
                            response: auto_resp,
                            auto: true,
                        },
                    );
                    let _ = driver
                        .respond_permission(
                            handle,
                            EnginePermissionDecision {
                                permission_id,
                                approved: !is_cancelled,
                                option_id: selected_id,
                                updated_input: None,
                                message: None,
                                interrupt: is_cancelled,
                            },
                        )
                        .await;
                } else {
                    let (tx, rx) = oneshot::channel();
                    self.pending_permissions.lock().await.insert(
                        perm_id.to_string(),
                        PendingPermission {
                            permission_id: perm_id,
                            session_id,
                            title: request.title.clone(),
                            details: request.details.clone(),
                            options: options.clone(),
                            revision,
                            tx,
                        },
                    );
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::PermissionRequested { request },
                    );
                    let driver = Arc::clone(driver);
                    let handle = handle.clone();
                    tokio::spawn(async move {
                        if let Ok(resp) = rx.await {
                            let (approved, selected_option_id) = match resp {
                                AgentPermissionResponse::Selected { option_id, .. } => {
                                    let is_allow = options
                                        .iter()
                                        .find(|opt| opt.id == option_id)
                                        .map(|opt| opt.kind.is_allow())
                                        .unwrap_or_else(|| {
                                            crate::permissions::is_allow_permission_option_id(
                                                &option_id,
                                            )
                                        });
                                    (is_allow, Some(option_id))
                                }
                                AgentPermissionResponse::Cancelled => (false, None),
                            };
                            let interrupt = selected_option_id.is_none();
                            let message = (!approved && !interrupt).then(|| {
                                "The user declined permission to run this tool.".to_string()
                            });
                            let _ = driver
                                .respond_permission(
                                    &handle,
                                    EnginePermissionDecision {
                                        permission_id,
                                        approved,
                                        option_id: selected_option_id,
                                        updated_input: None,
                                        message,
                                        interrupt,
                                    },
                                )
                                .await;
                        }
                    });
                }
                false
            }
            EngineEvent::QuestionRequested {
                request_id,
                questions,
                ..
            } => {
                let elicitation_id = AgentElicitationId::new();
                let (message, requested_schema, question_keys, is_raw_form) =
                    build_question_elicitation_payload(&questions);
                let (tx, rx) = oneshot::channel();
                self.pending_elicitations.lock().await.insert(
                    elicitation_id.to_string(),
                    PendingElicitation {
                        elicitation_id,
                        session_id,
                        tx,
                    },
                );
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::ElicitationRequested {
                        request: AgentElicitationRequest {
                            id: elicitation_id,
                            session_id,
                            message,
                            requested_schema,
                        },
                    },
                );
                let driver = Arc::clone(driver);
                let handle = handle.clone();
                tokio::spawn(async move {
                    match rx.await {
                        Ok(AgentElicitationResponse::Accept { content }) => {
                            let encoded = if is_raw_form {
                                content
                            } else {
                                let entries = crate::ext_question::answer_entries(&content);
                                driver.encode_question_answers(&entries, &question_keys)
                            };
                            let _ = driver
                                .respond_question(&handle, &request_id, encoded, false)
                                .await;
                        }
                        Ok(
                            AgentElicitationResponse::Decline | AgentElicitationResponse::Cancel,
                        )
                        | Err(_) => {
                            let _ = driver
                                .respond_question(&handle, &request_id, json!({}), true)
                                .await;
                        }
                    }
                });
                false
            }
            EngineEvent::PlanUpdated { entries, .. } => {
                let plan_entries: Vec<AgentPlanEntry> = entries
                    .into_iter()
                    .map(|e| AgentPlanEntry {
                        content: e.content,
                        status: e.status,
                        priority: e.priority,
                    })
                    .collect();
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::Plan {
                        plan: AgentPlan {
                            entries: plan_entries,
                        },
                    },
                );
                false
            }
            EngineEvent::UsageUpdated {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                context_used,
                context_estimated,
                context_categories,
                is_turn_summary,
                cost_usd,
                context_window,
                model,
                ..
            } => {
                let prev = turn_state.accumulated_usage.take().unwrap_or_default();
                let existing_used = (prev.used > 0).then_some(prev.used);
                let (
                    next_in,
                    next_out,
                    next_cr,
                    next_cw,
                    computed_used,
                    effective_used,
                    effective_estimated,
                ) = if is_turn_summary {
                    let ni = input_tokens.or(prev.input_tokens);
                    let no = output_tokens.or(prev.output_tokens);
                    let ncr = cache_read_tokens.or(prev.cache_read_tokens);
                    let ncw = cache_write_tokens.or(prev.cache_write_tokens);
                    let prompt_sum = ni.unwrap_or(0) + ncr.unwrap_or(0) + ncw.unwrap_or(0);
                    let (used, eff_used, eff_est) = if let Some(explicit) = context_used {
                        (explicit, Some(explicit), context_estimated)
                    } else if prev.used > 0 {
                        (prev.used, None, context_estimated)
                    } else if prompt_sum > 0 {
                        (
                            prompt_sum,
                            Some(prompt_sum),
                            context_estimated.or(Some(true)),
                        )
                    } else {
                        (0, None, context_estimated)
                    };
                    (ni, no, ncr, ncw, used, eff_used, eff_est)
                } else {
                    let is_partial_delta = input_tokens.is_none()
                        && cache_read_tokens.is_none()
                        && cache_write_tokens.is_none();
                    let (ni, no, ncr, ncw) = if is_partial_delta {
                        (
                            prev.input_tokens,
                            output_tokens.or(prev.output_tokens),
                            prev.cache_read_tokens,
                            prev.cache_write_tokens,
                        )
                    } else {
                        (
                            input_tokens,
                            output_tokens,
                            cache_read_tokens,
                            cache_write_tokens,
                        )
                    };
                    let prompt_sum = ni.unwrap_or(0) + ncr.unwrap_or(0) + ncw.unwrap_or(0);
                    let has_authoritative_prev =
                        prev.used > 0 && prev.context_estimated == Some(false);
                    let (used, eff_used, eff_est) = if let Some(explicit) = context_used {
                        (explicit, Some(explicit), context_estimated)
                    } else if has_authoritative_prev {
                        (prev.used, None, context_estimated)
                    } else if prompt_sum > 0 {
                        (
                            prompt_sum,
                            Some(prompt_sum),
                            context_estimated.or(Some(true)),
                        )
                    } else {
                        (prev.used, None, context_estimated)
                    };
                    (ni, no, ncr, ncw, used, eff_used, eff_est)
                };
                let (merged_estimated, merged_categories) =
                    crate::conversation::merge_context_metadata(
                        existing_used,
                        prev.context_estimated,
                        &prev.context_categories,
                        effective_used,
                        effective_estimated,
                        &context_categories,
                    );
                let resolved_model = model
                    .or(prev.model)
                    .or_else(|| requested_model.map(str::to_string));
                let mut resolved_limit = context_window
                    .filter(|w| *w > 0)
                    .or_else(|| prev.limit.filter(|w| *w > 0));
                let mut controls_guard = self.session_controls.try_write().ok();
                if let Some(controls) = controls_guard.as_mut() {
                    let entry = controls.entry(session_id).or_default();
                    if let Some(window) = resolved_limit {
                        entry.remember_context_window(resolved_model.as_deref(), window);
                    } else {
                        resolved_limit = entry.resolve_context_window(resolved_model.as_deref());
                    }
                }
                let usage = AgentUsage {
                    used: computed_used,
                    limit: resolved_limit,
                    input_tokens: next_in,
                    output_tokens: next_out,
                    cache_read_tokens: next_cr,
                    cache_write_tokens: next_cw,
                    cost_amount: cost_usd.or(prev.cost_amount),
                    cost_currency: if cost_usd.is_some() {
                        Some("USD".to_string())
                    } else {
                        prev.cost_currency
                    },
                    model: resolved_model,
                    context_estimated: merged_estimated,
                    context_categories: merged_categories,
                };
                if let Some(controls) = controls_guard.as_mut() {
                    controls.entry(session_id).or_default().last_turn_usage = Some(usage.clone());
                }
                drop(controls_guard);
                turn_state.accumulated_usage = Some(usage.clone());
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::Usage { usage },
                );
                false
            }
            EngineEvent::SubagentSpawned {
                subagent_id,
                parent_tool_use_id,
                subagent_type,
                description,
                ..
            } => {
                let target_id = parent_tool_use_id
                    .clone()
                    .unwrap_or_else(|| subagent_id.clone());
                let already_opened =
                    parent_tool_use_id.is_some() || turn_state.tool_names.contains_key(&target_id);
                turn_state.running_tool_calls.insert(target_id.clone());

                let clean_desc = description
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .map(str::to_string);
                let clean_type = subagent_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string);

                let mut subagent_obj = serde_json::Map::new();
                subagent_obj.insert("subagentId".to_string(), Value::String(subagent_id.clone()));
                if let Some(ref st) = clean_type {
                    subagent_obj.insert("subagentType".to_string(), Value::String(st.clone()));
                }
                if let Some(ref desc) = clean_desc {
                    subagent_obj.insert("description".to_string(), Value::String(desc.clone()));
                }
                if !already_opened {
                    subagent_obj.insert(
                        "rawToolName".to_string(),
                        Value::String("subagent".to_string()),
                    );
                }
                let mut frame = serde_json::Map::new();
                frame.insert("subagent".to_string(), Value::Object(subagent_obj));

                let mut folded = self
                    .fold_air_tool_meta(&target_id, Some(frame.clone()), !already_opened)
                    .await
                    .unwrap_or(frame);
                if let Some(ref desc) = clean_desc {
                    if let Some(mut updated) =
                        self.append_subagent_chunk(&target_id, "text", desc).await
                    {
                        if let Some(incoming_sub) =
                            folded.get("subagent").and_then(Value::as_object).cloned()
                            && let Some(target_sub) = updated
                                .entry("subagent".to_string())
                                .or_insert_with(|| Value::Object(serde_json::Map::new()))
                                .as_object_mut()
                        {
                            for (k, v) in incoming_sub {
                                target_sub.entry(k).or_insert(v);
                            }
                        }
                        for (k, v) in folded {
                            if k != "subagent" {
                                updated.entry(k).or_insert(v);
                            }
                        }
                        folded = updated;
                    } else {
                        crate::air_contract::append_subagent_chunk_to_meta(
                            &mut folded,
                            "text",
                            desc,
                        );
                    }
                }
                let meta = Some(Value::Object(folded));

                if !already_opened {
                    turn_state
                        .tool_names
                        .insert(target_id.clone(), "subagent".to_string());
                    let title = clean_desc
                        .as_deref()
                        .or(clean_type.as_deref())
                        .map(|s| s.chars().take(80).collect::<String>())
                        .unwrap_or_else(|| "Subagent".to_string());
                    let mut input_obj = serde_json::Map::new();
                    input_obj.insert("subagent_id".to_string(), Value::String(subagent_id));
                    if let Some(st) = clean_type {
                        input_obj.insert("subagent_type".to_string(), Value::String(st));
                    }
                    if let Some(desc) = clean_desc {
                        input_obj.insert("description".to_string(), Value::String(desc));
                    }
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::ToolCall {
                            tool_call: AgentToolCall {
                                id: target_id,
                                title,
                                status: Some("in_progress".to_string()),
                                content: None,
                                kind: Some("subagent".to_string()),
                                input_preview: serde_json::to_string(&Value::Object(input_obj))
                                    .ok(),
                                meta,
                                images: Vec::new(),
                            },
                        },
                    );
                } else {
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::ToolCallUpdate {
                            update: AgentToolCallUpdate {
                                id: target_id,
                                title: None,
                                status: Some("in_progress".to_string()),
                                content: None,
                                input_preview: None,
                                meta,
                                images: Vec::new(),
                            },
                        },
                    );
                }
                false
            }
            EngineEvent::SubagentUpdated {
                subagent_id,
                parent_tool_use_id,
                text_delta,
                ..
            } => {
                let target_id = parent_tool_use_id.unwrap_or(subagent_id);
                if !text_delta.trim().is_empty() {
                    let meta = self
                        .append_subagent_chunk(&target_id, "text", &text_delta)
                        .await
                        .map(Value::Object);
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::ToolCallUpdate {
                            update: AgentToolCallUpdate {
                                id: target_id,
                                title: None,
                                status: Some("in_progress".to_string()),
                                content: Some(text_delta),
                                input_preview: None,
                                meta,
                                images: Vec::new(),
                            },
                        },
                    );
                }
                false
            }
            EngineEvent::SubagentCompleted {
                subagent_id,
                parent_tool_use_id,
                status,
                summary,
                ..
            } => {
                let target_id = parent_tool_use_id.unwrap_or(subagent_id);
                turn_state.running_tool_calls.remove(&target_id);
                let failed =
                    status.eq_ignore_ascii_case("failed") || status.eq_ignore_ascii_case("error");
                let meta = match summary.as_deref().filter(|s| !s.trim().is_empty()) {
                    Some(text) => self
                        .append_subagent_chunk(&target_id, "text", text)
                        .await
                        .map(Value::Object),
                    None => self
                        .fold_air_tool_meta(&target_id, None, false)
                        .await
                        .map(Value::Object),
                };
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::ToolCallUpdate {
                        update: AgentToolCallUpdate {
                            id: target_id,
                            title: None,
                            status: Some(if failed {
                                "failed".to_string()
                            } else {
                                "completed".to_string()
                            }),
                            content: summary,
                            input_preview: None,
                            meta,
                            images: Vec::new(),
                        },
                    },
                );
                false
            }
            EngineEvent::RequestRetrying {
                attempt,
                max_attempts,
                delay_ms,
                reason,
                code,
                ..
            } => {
                turn_state.in_retry = true;
                turn_state.silence_waiting_emitted = false;
                let sanitized_reason = reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|text| {
                        crate::conversation::cap_preview_bytes(
                            crate::stderr_tail::sanitize_diagnostic(text),
                        )
                    });
                let sanitized_code = code
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|text| {
                        crate::conversation::cap_preview_bytes(
                            crate::stderr_tail::sanitize_diagnostic(text),
                        )
                    });
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::RequestActivity {
                        prompt_id,
                        activity: crate::request_status::RequestActivity {
                            phase: crate::request_status::RequestPhase::Retrying,
                            retry: Some(crate::request_status::RequestRetry {
                                attempt,
                                max_attempts,
                                delay_ms,
                                reason: sanitized_reason,
                                code: sanitized_code,
                            }),
                        },
                    },
                );
                false
            }
            EngineEvent::RateLimitsUpdated { rate_limits, .. } => {
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::SessionInfoUpdated {
                        patch: json!({ "rateLimits": rate_limits }),
                    },
                );
                false
            }
            EngineEvent::CacheStatusUpdated { cache_status, .. } => {
                if driver.capabilities().records_idle_compaction_activity {
                    self.idle_compaction.record_session_activity(
                        session_id.0,
                        Utc::now(),
                        (*char_accumulator) / 4,
                        parse_cache_tier(cache_status.cache_ttl_tier.as_deref()),
                        cache_status.prompt_cache_expires_at,
                        handle.official_session,
                    );
                }
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::SessionInfoUpdated {
                        patch: json!({ "cacheStatus": cache_status }),
                    },
                );
                false
            }
            EngineEvent::AutoCompactionChanged { in_progress, .. } => {
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::SessionInfoUpdated {
                        patch: json!({ "autoCompactionInProgress": in_progress }),
                    },
                );
                false
            }
            EngineEvent::TurnCompleted {
                stop_reason,
                served_model,
                ..
            } => {
                if driver.capabilities().records_idle_compaction_activity {
                    let cache = driver.cache_status(handle);
                    let tier =
                        parse_cache_tier(cache.as_ref().and_then(|c| c.cache_ttl_tier.as_deref()));
                    let expires = cache.and_then(|c| c.prompt_cache_expires_at).or_else(|| {
                        crate::idle_compaction::IdleCompaction::synthesize_cache_expiry(
                            Utc::now(),
                            tier,
                            handle.official_session,
                        )
                    });
                    self.idle_compaction.record_session_activity(
                        session_id.0,
                        Utc::now(),
                        (*char_accumulator) / 4,
                        tier,
                        expires,
                        handle.official_session,
                    );
                }
                let mut merged_env: HashMap<String, String> = self
                    .snapshot
                    .launch_lock
                    .env
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                merged_env.extend(self.snapshot.env.clone());
                let alias_targets = driver.model_aliases(&merged_env);
                if let Some(mismatch) =
                    crate::end_turn_usage::check_launch_vs_served_model_with_aliases(
                        requested_model,
                        served_model.as_deref(),
                        custom_base_url,
                        &alias_targets,
                    )
                {
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::SessionInfoUpdated {
                            patch: json!({ "modelConsistencyWarning": mismatch }),
                        },
                    );
                }
                self.cancel_pending_interactions(session_id).await;
                *self.active_prompt.lock().await = None;
                let final_usage = match (turn_state.accumulated_usage.take(), served_model) {
                    (Some(mut u), Some(m)) => {
                        if u.model.is_none() {
                            u.model = Some(m);
                        }
                        Some(u)
                    }
                    (Some(u), None) => Some(u),
                    (None, Some(m)) => Some(AgentUsage {
                        model: Some(m),
                        ..AgentUsage::default()
                    }),
                    (None, None) => None,
                };
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::PromptFinished {
                        finished: AgentPromptFinished {
                            prompt_id,
                            stop_reason: stop_reason.or_else(|| Some("end_turn".to_string())),
                            usage: final_usage,
                        },
                    },
                );
                true
            }
            EngineEvent::TurnInterrupted { .. } => {
                self.cancel_pending_interactions(session_id).await;
                *self.active_prompt.lock().await = None;
                self.emit(
                    Some(session_id),
                    Some(prompt_id),
                    AgentEvent::PromptFinished {
                        finished: AgentPromptFinished {
                            prompt_id,
                            stop_reason: Some("cancelled".to_string()),
                            usage: turn_state.accumulated_usage.take(),
                        },
                    },
                );
                true
            }
            EngineEvent::TurnError { message, .. } => {
                self.cancel_pending_interactions(session_id).await;
                self.fail_active_turn(session_id, prompt_id, classify_native_turn_error(message))
                    .await;
                true
            }
            _ => false,
        }
    }

    pub(in crate::manager) async fn forward_native_permission(
        &self,
        driver: &Arc<dyn NativeEngineDriver>,
        handle: &EngineHandle,
        permission_id: &str,
        response: AgentPermissionResponse,
    ) {
        if response.expected_revision().is_some()
            || self
                .pending_permissions
                .lock()
                .await
                .contains_key(permission_id)
        {
            self.respond_pending_permission(permission_id, response)
                .await;
        } else {
            let (approved, option_id) = match response {
                AgentPermissionResponse::Selected { option_id, .. } => {
                    let is_allow = crate::permissions::is_allow_permission_option_id(&option_id);
                    (is_allow, Some(option_id))
                }
                AgentPermissionResponse::Cancelled => (false, None),
            };
            let interrupt = option_id.is_none();
            let message = (!approved && !interrupt)
                .then(|| "The user declined permission to run this tool.".to_string());
            let _ = driver
                .respond_permission(
                    handle,
                    EnginePermissionDecision {
                        permission_id: permission_id.to_string(),
                        approved,
                        option_id,
                        updated_input: None,
                        message,
                        interrupt,
                    },
                )
                .await;
        }
    }
}
