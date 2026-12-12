use super::*;

pub(super) const BUILTIN_USAGE_LIMIT_RESUME_ID: &str = "builtin:usage-limit-resume";

pub(super) fn normalize_builtin_automation_id<'a>(raw: &str, bot_id: &str) -> Option<&'a str> {
    let trimmed = raw.trim();
    if trimmed == BUILTIN_MEMORY_TIDY_UP_ID
        || trimmed == "memory-tidy-up"
        || trimmed == format!("{BUILTIN_MEMORY_TIDY_UP_ID}:{bot_id}")
    {
        return Some(BUILTIN_MEMORY_TIDY_UP_ID);
    }
    if trimmed == BUILTIN_LOOK_AROUND_ID
        || trimmed == "look-around"
        || trimmed == format!("{BUILTIN_LOOK_AROUND_ID}:{bot_id}")
    {
        return Some(BUILTIN_LOOK_AROUND_ID);
    }
    None
}

pub(super) fn is_builtin_pulse_rule(rule: &PulseRuleView) -> bool {
    let bound_template = rule
        .spec
        .task_meta
        .as_ref()
        .and_then(|meta| meta.bound_rule_template_id.as_deref())
        .map(str::trim);
    for builtin in [
        BUILTIN_MEMORY_TIDY_UP_ID,
        BUILTIN_LOOK_AROUND_ID,
        BUILTIN_USAGE_LIMIT_RESUME_ID,
    ] {
        if bound_template == Some(builtin)
            || rule.id == builtin
            || rule.id.starts_with(&format!("{builtin}:"))
        {
            return true;
        }
    }
    false
}

pub(super) fn rule_targets_bot(rule: &PulseRuleView, bot_id: &str) -> bool {
    rule.spec.targets.iter().any(|target| {
        matches!(
            target,
            PulseTargetSpec::Bot { member_id, .. } if member_id == bot_id
        )
    })
}

pub(super) fn rule_belongs_exclusively_to_bot(rule: &PulseRuleView, bot_id: &str) -> bool {
    !rule.spec.targets.is_empty()
        && rule.spec.targets.iter().all(|target| {
            matches!(
                target,
                PulseTargetSpec::Bot { member_id, .. } if member_id == bot_id
            )
        })
}

pub(super) fn parse_event_source_kind(raw: &str) -> Result<EventSourceKind, BotMcpToolError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "github" => Ok(EventSourceKind::Github),
        "feishu" => Ok(EventSourceKind::Feishu),
        "jira" => Ok(EventSourceKind::Jira),
        "webhook_standard" => Ok(EventSourceKind::WebhookStandard),
        "webhook_custom" => Ok(EventSourceKind::WebhookCustom),
        "sdk_custom" => Ok(EventSourceKind::SdkCustom),
        "system_internal" => Ok(EventSourceKind::SystemInternal),
        other => Err(BotMcpToolError::InvalidInput(format!(
            "unsupported `source_kind` `{other}`"
        ))),
    }
}

pub(super) fn default_event_type_for_source_kind(kind: EventSourceKind) -> &'static str {
    match kind {
        EventSourceKind::TimeCron => "time.cron.tick",
        EventSourceKind::TimeOnce => "time.once.fired",
        EventSourceKind::TimeInterval => "time.interval.tick",
        EventSourceKind::TimeSla => "time.sla.breached",
        EventSourceKind::Github => "github.pull_request.opened",
        EventSourceKind::Feishu => "feishu.im.message.receive_v1",
        EventSourceKind::Jira => "jira.issue.created",
        EventSourceKind::WebhookStandard | EventSourceKind::WebhookCustom => "webhook.event",
        EventSourceKind::SdkCustom => "custom.event",
        EventSourceKind::SystemInternal => "system.task.completed",
    }
}

pub(super) fn parse_conversation_scope(raw: &str) -> Result<BotConversationScope, BotMcpToolError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fixed_primary" => Ok(BotConversationScope::FixedPrimary),
        "per_thread_topic" => Ok(BotConversationScope::PerThreadTopic),
        "new_session" => Ok(BotConversationScope::NewSession),
        "bound_thread" => Ok(BotConversationScope::BoundThread),
        other => Err(BotMcpToolError::InvalidInput(format!(
            "unsupported `conversation_scope` `{other}`"
        ))),
    }
}

pub(super) fn format_custom_automation_view(rule: &PulseRuleView, bot_id: &str) -> Value {
    let prompt = rule.spec.targets.iter().find_map(|target| match target {
        PulseTargetSpec::Bot {
            member_id,
            prompt_template,
            ..
        } if member_id == bot_id => Some(prompt_template.clone()),
        _ => None,
    });
    let conversation_scope = rule.spec.targets.iter().find_map(|target| match target {
        PulseTargetSpec::Bot {
            member_id,
            conversation_scope,
            ..
        } if member_id == bot_id => Some(*conversation_scope),
        _ => None,
    });
    let trigger_kind = match &rule.spec.temporal {
        Some(PulseTemporalSpec::Cron { .. }) => "cron",
        Some(PulseTemporalSpec::Interval { .. }) => "interval",
        Some(PulseTemporalSpec::Once { .. }) => "once",
        Some(PulseTemporalSpec::InactivitySla { .. }) => "inactivity_sla",
        None => "event",
    };

    json!({
        "id": rule.id,
        "name": rule.spec.name,
        "description": rule.spec.description,
        "kind": if rule.spec.temporal.is_some() { "schedule" } else { "event" },
        "triggerKind": trigger_kind,
        "enabled": rule.enabled,
        "draftOnly": rule.draft_only,
        "evalMode": rule.spec.eval_mode,
        "temporal": rule.spec.temporal,
        "filter": rule.spec.filter,
        "prompt": prompt,
        "conversationScope": conversation_scope,
        "nextFireAt": rule.next_fire_at,
        "matchedCount": rule.matched_count,
        "lastRunAt": rule.spec.task_meta.as_ref().and_then(|m| m.last_run_at.as_deref()),
        "updatedAt": rule.updated_at,
    })
}

pub(super) fn emit_automation_changed_events(ctx: &BotMcpToolsContext, bot_id: &str) {
    if let Some(events) = &ctx.events {
        events.emit(
            crate::pulse_runtime::PULSE_DECK_CHANGED_EVENT,
            json!({ "updatedAt": Utc::now().to_rfc3339() }),
        );
        events.emit(
            BOT_V2_HOST_EVENT,
            BotHostEvent::BotChanged {
                bot_id: bot_id.to_string(),
            },
        );
    }
}

pub(super) async fn ensure_pulse_engine_ready(
    ctx: &BotMcpToolsContext,
) -> Result<&Arc<pulse::PulseEngine>, BotMcpToolError> {
    let engine = ctx.pulse_engine.as_ref().ok_or_else(|| {
        BotMcpToolError::Internal(
            "Pulse automation engine is not attached to Bot MCP tools".to_string(),
        )
    })?;
    ensure_pulse_schema(engine.store().pool())
        .await
        .map_err(|err| BotMcpToolError::Internal(format!("failed to ensure pulse schema: {err}")))?;
    Ok(engine)
}

pub(super) async fn handle_bot_automation_list(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
) -> Result<Value, BotMcpToolError> {
    let builtins = ctx.memory.list_automations(&claims.bot_id).await?;
    let mut custom_views = Vec::new();
    if let Some(engine) = &ctx.pulse_engine {
        ensure_pulse_schema(engine.store().pool())
            .await
            .map_err(|err| {
                BotMcpToolError::Internal(format!("failed to ensure pulse schema: {err}"))
            })?;
        let rules = engine
            .store()
            .list_rules(None)
            .await
            .map_err(|err| BotMcpToolError::Internal(format!("failed to list pulse rules: {err}")))?;
        for rule in rules {
            if !is_builtin_pulse_rule(&rule) && rule_targets_bot(&rule, &claims.bot_id) {
                custom_views.push(format_custom_automation_view(&rule, &claims.bot_id));
            }
        }
    }

    Ok(json!({
        "botId": claims.bot_id,
        "builtinAutomations": builtins,
        "automations": custom_views,
    }))
}

pub(super) async fn handle_bot_automation_upsert(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let requested_id = optional_non_empty_str(args, "automation_id").map(str::to_string);
    let requested_enabled = args.get("enabled").and_then(Value::as_bool);
    let requested_cron = optional_non_empty_str(args, "cron").map(str::to_string);

    // Case 1: Built-in Bot Home automation (`builtin:memory-tidy-up` / `builtin:look-around`).
    if let Some(ref raw_id) = requested_id
        && let Some(builtin_id) = normalize_builtin_automation_id(raw_id, &claims.bot_id)
    {
        let updated = ctx
            .memory
            .update_automation(
                &claims.bot_id,
                builtin_id,
                UpdateBotAutomationPatch {
                    enabled: requested_enabled,
                    schedule: requested_cron.map(Some),
                    model_id: None,
                    config_json: None,
                },
            )
            .await?;

        if let Some(engine) = &ctx.pulse_engine {
            ensure_pulse_schema(engine.store().pool())
                .await
                .map_err(|err| {
                    BotMcpToolError::Internal(format!("failed to ensure pulse schema: {err}"))
                })?;
            let all = ctx.memory.list_automations(&claims.bot_id).await?;
            let tidy = all.iter().find(|item| item.kind == BUILTIN_MEMORY_TIDY_UP_ID);
            let look_around = all.iter().find(|item| item.kind == BUILTIN_LOOK_AROUND_ID);
            crate::pulse_runtime::sync_bot_builtin_automations_with(
                engine,
                &claims.bot_id,
                tidy,
                look_around,
                Utc::now(),
            )
            .await
            .map_err(|err| BotMcpToolError::InvalidInput(err.to_string()))?;
        }

        emit_automation_changed_events(ctx, &claims.bot_id);
        return Ok(json!({
            "builtin": true,
            "automation": updated,
        }));
    }

    // Case 2: Custom Pulse automation scoped strictly to this Bot.
    let engine = ensure_pulse_engine_ready(ctx).await?;
    let existing_rule = if let Some(ref rule_id) = requested_id {
        let found = engine
            .store()
            .get_rule(rule_id)
            .await
            .map_err(|err| BotMcpToolError::Internal(format!("failed to load pulse rule: {err}")))?;
        if let Some(ref rule) = found {
            if is_builtin_pulse_rule(rule) {
                return Err(BotMcpToolError::InvalidInput(format!(
                    "automation `{rule_id}` is a host-managed built-in rule; pass `builtin:memory-tidy-up` or `builtin:look-around`"
                )));
            }
            if !rule_belongs_exclusively_to_bot(rule, &claims.bot_id) {
                return Err(BotMcpToolError::Forbidden(format!(
                    "cross-bot access denied: automation `{rule_id}` does not belong exclusively to bot `{}`",
                    claims.bot_id
                )));
            }
        }
        found
    } else {
        None
    };

    let requested_name = optional_non_empty_str(args, "name").map(str::to_string);
    let requested_description = optional_non_empty_str(args, "description").map(str::to_string);
    let requested_prompt = optional_non_empty_str(args, "prompt").map(str::to_string);
    let requested_trigger_kind = optional_non_empty_str(args, "trigger_kind");
    let requested_timezone = optional_non_empty_str(args, "timezone").map(str::to_string);
    let requested_weekdays_only = args.get("weekdays_only").and_then(Value::as_bool);
    let requested_every_seconds = args
        .get("every_seconds")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let requested_fire_at = optional_non_empty_str(args, "fire_at").map(str::to_string);
    let requested_source_kind = optional_non_empty_str(args, "source_kind");
    let requested_event_types: Option<Vec<String>> = args
        .get("event_types")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        });
    let requested_scope = match optional_non_empty_str(args, "conversation_scope") {
        Some(raw) => Some(parse_conversation_scope(raw)?),
        None => None,
    };

    let has_trigger_patch = requested_trigger_kind.is_some()
        || requested_cron.is_some()
        || requested_timezone.is_some()
        || requested_weekdays_only.is_some()
        || requested_every_seconds.is_some()
        || requested_fire_at.is_some()
        || requested_source_kind.is_some()
        || requested_event_types.is_some();

    let (enabled, mut spec, webhook_route_id) = if let Some(existing) = existing_rule {
        let next_enabled = requested_enabled.unwrap_or(existing.enabled);
        let mut spec = existing.spec;
        if let Some(name) = requested_name {
            spec.name = name;
        }
        if let Some(desc) = requested_description {
            spec.description = Some(desc);
        }
        for target in &mut spec.targets {
            if let PulseTargetSpec::Bot {
                prompt_template,
                conversation_scope,
                ..
            } = target
            {
                if let Some(ref prompt) = requested_prompt {
                    *prompt_template = prompt.clone();
                }
                if let Some(scope) = requested_scope {
                    *conversation_scope = scope;
                }
            }
        }
        if has_trigger_patch {
            apply_trigger_update(
                &mut spec,
                requested_trigger_kind,
                requested_cron.as_deref(),
                requested_timezone.as_deref(),
                requested_weekdays_only,
                requested_every_seconds,
                requested_fire_at.as_deref(),
                requested_source_kind,
                requested_event_types.as_deref(),
            )?;
        }
        spec.eval_mode = if next_enabled {
            PulseEvalMode::Auto
        } else {
            PulseEvalMode::Off
        };
        if let Some(meta) = spec.task_meta.as_mut() {
            meta.lifecycle_state = Some(if next_enabled {
                PulseTaskLifecycleState::Published
            } else {
                PulseTaskLifecycleState::Editing
            });
        }
        (next_enabled, spec, existing.webhook_route_id)
    } else {
        let name = requested_name.ok_or_else(|| {
            BotMcpToolError::InvalidInput(
                "`name` is required when creating a new custom automation".to_string(),
            )
        })?;
        let prompt = requested_prompt.ok_or_else(|| {
            BotMcpToolError::InvalidInput(
                "`prompt` is required when creating a new custom automation".to_string(),
            )
        })?;
        let next_enabled = requested_enabled.unwrap_or(true);
        let mut spec = PulseRuleSpec {
            name,
            description: requested_description,
            project_id: None,
            workspace_id: None,
            eval_mode: if next_enabled {
                PulseEvalMode::Auto
            } else {
                PulseEvalMode::Off
            },
            orchestrator: PresetOrchestratorKind::DirectReflex,
            filter: GateFilterAst::default(),
            temporal: None,
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![PulseTargetSpec::Bot {
                member_id: claims.bot_id.clone(),
                conversation_scope: requested_scope.unwrap_or(BotConversationScope::FixedPrimary),
                mailbox_policy: BotMailboxPolicy::FifoSerial,
                subscribe_thread: false,
                prompt_template: prompt,
                thread_id: None,
            }],
            callback: None,
            task_meta: Some(PulseTaskMeta {
                task_kind: Some(PulseTaskKind::FastTask),
                lifecycle_state: Some(if next_enabled {
                    PulseTaskLifecycleState::Published
                } else {
                    PulseTaskLifecycleState::Editing
                }),
                ..Default::default()
            }),
        };
        apply_trigger_update(
            &mut spec,
            requested_trigger_kind,
            requested_cron.as_deref(),
            requested_timezone.as_deref(),
            requested_weekdays_only,
            requested_every_seconds,
            requested_fire_at.as_deref(),
            requested_source_kind,
            requested_event_types.as_deref(),
        )?;
        (next_enabled, spec, None)
    };

    // Ensure `eval_mode` stays consistent with `enabled` and rule is live (never stuck in draftOnly).
    spec.eval_mode = if enabled {
        PulseEvalMode::Auto
    } else {
        PulseEvalMode::Off
    };

    let saved = engine
        .save_rule_with_draft(
            requested_id,
            enabled,
            false,
            MandateOrigin::ExplicitHuman,
            spec,
            webhook_route_id,
            Utc::now(),
        )
        .await
        .map_err(|err| BotMcpToolError::InvalidInput(err.to_string()))?;

    if !saved.enabled {
        engine.disarm_rule_sla(&saved.id);
    }

    emit_automation_changed_events(ctx, &claims.bot_id);

    Ok(json!({
        "builtin": false,
        "automation": format_custom_automation_view(&saved, &claims.bot_id),
        "rule": saved,
    }))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_trigger_update(
    spec: &mut PulseRuleSpec,
    requested_trigger_kind: Option<&str>,
    cron: Option<&str>,
    timezone: Option<&str>,
    weekdays_only: Option<bool>,
    every_seconds: Option<u32>,
    fire_at: Option<&str>,
    source_kind: Option<&str>,
    event_types: Option<&[String]>,
) -> Result<(), BotMcpToolError> {
    let inferred_kind = requested_trigger_kind
        .map(str::to_ascii_lowercase)
        .or_else(|| {
            if cron.is_some() || timezone.is_some() || weekdays_only.is_some() {
                Some("cron".to_string())
            } else if every_seconds.is_some() {
                Some("interval".to_string())
            } else if fire_at.is_some() {
                Some("once".to_string())
            } else if source_kind.is_some() || event_types.is_some() {
                Some("event".to_string())
            } else {
                None
            }
        })
        .ok_or_else(|| {
            BotMcpToolError::InvalidInput(
                "specify a trigger (`cron`, `every_seconds`, `fire_at`, or `source_kind` + `event_types`)"
                    .to_string(),
            )
        })?;

    match inferred_kind.as_str() {
        "cron" => {
            let (prev_expr, prev_tz, prev_weekdays) = match &spec.temporal {
                Some(PulseTemporalSpec::Cron {
                    expression,
                    timezone,
                    weekdays_only,
                    ..
                }) => (
                    Some(expression.clone()),
                    Some(timezone.clone()),
                    *weekdays_only,
                ),
                _ => (None, None, false),
            };
            let expression = cron
                .map(str::to_string)
                .or(prev_expr)
                .ok_or_else(|| {
                    BotMcpToolError::InvalidInput(
                        "`cron` expression is required for cron automations (e.g. '0 8 * * *')"
                            .to_string(),
                    )
                })?;
            let tz = timezone
                .map(str::to_string)
                .or(prev_tz)
                .unwrap_or_else(|| "UTC".to_string());
            spec.temporal = Some(PulseTemporalSpec::Cron {
                expression,
                timezone: tz,
                weekdays_only: weekdays_only.unwrap_or(prev_weekdays),
                catch_up_once: true,
            });
            spec.filter.source_kinds = vec![EventSourceKind::TimeCron];
            spec.filter.event_types = vec![default_event_type_for_source_kind(EventSourceKind::TimeCron).to_string()];
        }
        "interval" => {
            let prev_secs = match &spec.temporal {
                Some(PulseTemporalSpec::Interval { every_seconds, .. }) => Some(*every_seconds),
                _ => None,
            };
            let secs = every_seconds.or(prev_secs).ok_or_else(|| {
                BotMcpToolError::InvalidInput(
                    "`every_seconds` (>= 60) is required for interval automations".to_string(),
                )
            })?;
            if secs < 60 {
                return Err(BotMcpToolError::InvalidInput(
                    "`every_seconds` must be at least 60".to_string(),
                ));
            }
            spec.temporal = Some(PulseTemporalSpec::Interval {
                every_seconds: secs,
                skip_if_busy: true,
            });
            spec.filter.source_kinds = vec![EventSourceKind::TimeInterval];
            spec.filter.event_types =
                vec![default_event_type_for_source_kind(EventSourceKind::TimeInterval).to_string()];
        }
        "once" => {
            let prev_fire_at = match &spec.temporal {
                Some(PulseTemporalSpec::Once { fire_at }) => Some(fire_at.clone()),
                _ => None,
            };
            let target_fire_at = fire_at
                .map(str::to_string)
                .or(prev_fire_at)
                .ok_or_else(|| {
                    BotMcpToolError::InvalidInput(
                        "`fire_at` (RFC3339 timestamp) is required for one-shot automations"
                            .to_string(),
                    )
                })?;
            spec.temporal = Some(PulseTemporalSpec::Once {
                fire_at: target_fire_at,
            });
            spec.filter.source_kinds = vec![EventSourceKind::TimeOnce];
            spec.filter.event_types =
                vec![default_event_type_for_source_kind(EventSourceKind::TimeOnce).to_string()];
        }
        "event" => {
            let kind = match source_kind {
                Some(raw) => parse_event_source_kind(raw)?,
                None => spec
                    .filter
                    .source_kinds
                    .first()
                    .copied()
                    .unwrap_or(EventSourceKind::WebhookStandard),
            };
            let resolved_events = match event_types {
                Some(list) if !list.is_empty() => list.to_vec(),
                _ if !spec.filter.event_types.is_empty() => spec.filter.event_types.clone(),
                _ => vec![default_event_type_for_source_kind(kind).to_string()],
            };
            spec.temporal = None;
            spec.filter.source_kinds = vec![kind];
            spec.filter.event_types = resolved_events;
        }
        other => {
            return Err(BotMcpToolError::InvalidInput(format!(
                "unsupported `trigger_kind` `{other}` (expected 'cron', 'interval', 'once', or 'event')"
            )));
        }
    }
    Ok(())
}

pub(super) async fn handle_bot_automation_delete(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let automation_id = required_non_empty_str(args, "automation_id")?;
    if normalize_builtin_automation_id(automation_id, &claims.bot_id).is_some() {
        return Err(BotMcpToolError::InvalidInput(
            "built-in automations cannot be deleted; disable them with `bot_automation_upsert(enabled: false)`"
                .to_string(),
        ));
    }

    let engine = ensure_pulse_engine_ready(ctx).await?;
    let existing = engine
        .store()
        .get_rule(automation_id)
        .await
        .map_err(|err| BotMcpToolError::Internal(format!("failed to load pulse rule: {err}")))?
        .ok_or_else(|| BotMcpToolError::NotFound(format!("automation `{automation_id}`")))?;

    if is_builtin_pulse_rule(&existing) {
        return Err(BotMcpToolError::InvalidInput(
            "built-in automations cannot be deleted; disable them with `bot_automation_upsert(enabled: false)`"
                .to_string(),
        ));
    }
    if !rule_belongs_exclusively_to_bot(&existing, &claims.bot_id) {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: automation `{automation_id}` does not belong exclusively to bot `{}`",
            claims.bot_id
        )));
    }

    let deleted = engine
        .store()
        .delete_rule(automation_id)
        .await
        .map_err(|err| BotMcpToolError::Internal(format!("failed to delete pulse rule: {err}")))?;
    engine.disarm_rule_sla(automation_id);
    emit_automation_changed_events(ctx, &claims.bot_id);

    Ok(json!({
        "deleted": deleted,
        "automationId": automation_id,
    }))
}
