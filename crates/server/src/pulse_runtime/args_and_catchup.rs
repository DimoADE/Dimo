use super::*;

// =============================================================================
// Request DTOs & Security Helpers
// =============================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PulseSourceUpsertArgs {
    #[serde(default)]
    pub(super) id: Option<String>,
    pub(super) kind: EventSourceKind,
    pub(super) title: String,
    #[serde(default = "default_true")]
    pub(super) enabled: bool,
    #[serde(default, alias = "config_json", alias = "config")]
    pub(super) config_json: Option<Value>,
    #[serde(default, alias = "signing_secret")]
    pub(super) signing_secret: Option<String>,
    #[serde(default, alias = "clear_signing_secret")]
    pub(super) clear_signing_secret: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PulseRuleSaveArgs {
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) enabled: Option<bool>,
    #[serde(default, alias = "draft_only")]
    pub(super) draft_only: Option<bool>,
    #[serde(default, alias = "mandate_origin")]
    pub(super) mandate_origin: Option<MandateOrigin>,
    #[serde(default, alias = "webhook_route_id")]
    pub(super) webhook_route_id: Option<String>,
    pub(super) spec: PulseRuleSpec,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PulseRuleSetModeArgs {
    #[serde(alias = "ruleId", alias = "rule_id")]
    pub(super) id: String,
    #[serde(alias = "eval_mode", alias = "mode")]
    pub(super) eval_mode: PulseEvalMode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PulseRuleSetEnabledArgs {
    #[serde(alias = "ruleId", alias = "rule_id")]
    pub(super) id: String,
    pub(super) enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PulseRuleDryRunArgs {
    pub(super) spec: PulseRuleSpec,
    #[serde(alias = "sample_event")]
    pub(super) sample_event: EventEnvelope,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PulseResolveInteractionArgs {
    #[serde(alias = "interaction_id", alias = "id")]
    pub(super) interaction_id: String,
    #[serde(
        default,
        alias = "option_id",
        alias = "selectedOptionId",
        alias = "selected_option_id"
    )]
    pub(super) option_id: Option<String>,
    #[serde(default)]
    pub(super) note: Option<String>,
    #[serde(
        default,
        alias = "form_values",
        alias = "formData",
        alias = "form_data"
    )]
    pub(super) form_values: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PulseThreadSubscribeArgs {
    #[serde(alias = "thread_key")]
    pub(super) thread_key: String,
    #[serde(alias = "subscriber_kind")]
    pub(super) subscriber_kind: String,
    #[serde(alias = "subscriber_id")]
    pub(super) subscriber_id: String,
    #[serde(default)]
    pub(super) active: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PulseEventSchemaDefineArgs {
    #[serde(alias = "event_type")]
    pub(super) event_type: String,
    #[serde(alias = "title", alias = "description")]
    pub(super) summary: String,
    #[serde(alias = "json_schema", alias = "schemaJson", alias = "schema_json")]
    pub(super) json_schema: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PulseWebhookIngestArgs {
    #[serde(alias = "source_id")]
    pub(crate) source_id: String,
    #[serde(default)]
    pub(crate) headers: BTreeMap<String, String>,
    #[serde(alias = "raw_body_base64")]
    pub(crate) raw_body_base64: String,
}

pub(super) const fn default_true() -> bool {
    true
}

pub(crate) const fn is_webhook_source_kind(kind: EventSourceKind) -> bool {
    matches!(
        kind,
        EventSourceKind::Feishu
            | EventSourceKind::Jira
            | EventSourceKind::Github
            | EventSourceKind::WebhookStandard
            | EventSourceKind::WebhookCustom
    )
}

pub(crate) fn unwrap_input(args: &Value) -> &Value {
    args.get("input").unwrap_or(args)
}

pub(super) fn decode_args<T: serde::de::DeserializeOwned>(
    value: &Value,
) -> Result<T, ApplicationError> {
    serde_json::from_value(value.clone())
        .map_err(|err| ApplicationError::bad_request(err.to_string()))
}

pub(super) fn to_json_value<T: serde::Serialize>(value: T) -> Result<Value, ApplicationError> {
    serde_json::to_value(value).map_err(|err| ApplicationError::internal(err.to_string()))
}

pub(crate) fn require_str_field_aliases(
    value: &Value,
    keys: &[&str],
) -> Result<String, ApplicationError> {
    let inner = unwrap_input(value);
    for target in [inner, value] {
        for key in keys {
            if let Some(found) = target
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Ok(found.to_string());
            }
        }
    }
    Err(ApplicationError::bad_request(format!(
        "missing required string field `{}`",
        keys.first().copied().unwrap_or("id")
    )))
}

pub(super) fn is_untrusted_webhook_principal(principal: &Principal) -> bool {
    matches!(
        principal,
        Principal::Remote { subject, .. } if subject == "pulse-webhook-intake"
    )
}

pub(super) fn resolve_effective_mandate(
    principal: &Principal,
    requested: Option<MandateOrigin>,
) -> MandateOrigin {
    if is_untrusted_webhook_principal(principal) {
        return MandateOrigin::UntrustedExternal;
    }
    match requested {
        Some(explicit) => explicit,
        None => match principal {
            Principal::LocalDesktop | Principal::Remote { .. } => MandateOrigin::ExplicitHuman,
        },
    }
}

pub(super) fn build_emitted_envelope(
    principal: &Principal,
    payload: &Value,
    now: chrono::DateTime<Utc>,
) -> Result<EventEnvelope, ApplicationError> {
    if (payload.get("eventId").is_some() || payload.get("event_id").is_some())
        && payload.get("source").is_some()
    {
        let mut envelope = decode_args::<EventEnvelope>(payload)?;
        if !matches!(principal, Principal::LocalDesktop) {
            let original_event_id = envelope.event_id.clone();
            let fresh_event_id = uuid::Uuid::new_v4().to_string();
            envelope.event_id = fresh_event_id.clone();
            let preserved_root_id = if envelope.trace.root_event_id.trim().is_empty()
                || (envelope.trace.hop_count == 0
                    && envelope.trace.root_event_id == original_event_id)
            {
                fresh_event_id
            } else {
                envelope.trace.root_event_id.clone()
            };
            envelope.trace = EventTrace {
                root_event_id: preserved_root_id,
                parent_run_id: envelope.trace.parent_run_id.clone(),
                hop_count: envelope.trace.hop_count,
            };
            if let Principal::Remote { subject, .. } = principal {
                envelope.actor.id = subject.clone();
                if let Some(verified_source_id) = subject.strip_prefix("pulse-sdk:") {
                    envelope.source.instance_id = verified_source_id.to_string();
                }
            }
            if is_untrusted_webhook_principal(principal) {
                envelope.source.trust_level = EventTrustLevel::UntrustedExternal;
            } else if envelope.source.trust_level == EventTrustLevel::TrustedHuman {
                envelope.source.trust_level = EventTrustLevel::TrustedInternal;
            }
        }
        return Ok(envelope);
    }

    let event_type = payload
        .get("eventType")
        .or_else(|| payload.get("event_type"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let thread_key = payload
        .get("threadKey")
        .or_else(|| payload.get("thread_key"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let instance_id = if let Principal::Remote { subject, .. } = principal
        && let Some(verified_source_id) = subject.strip_prefix("pulse-sdk:")
    {
        verified_source_id.to_string()
    } else {
        payload
            .get("sourceInstanceId")
            .or_else(|| payload.get("source_instance_id"))
            .and_then(Value::as_str)
            .unwrap_or("sdk:default")
            .to_string()
    };
    let actor_id = match principal {
        Principal::LocalDesktop => "user:local-desktop".to_string(),
        Principal::Remote { subject, .. } => subject.clone(),
    };
    let trust_level = if is_untrusted_webhook_principal(principal) {
        EventTrustLevel::UntrustedExternal
    } else {
        match principal {
            Principal::LocalDesktop => EventTrustLevel::TrustedHuman,
            Principal::Remote { .. } => EventTrustLevel::TrustedInternal,
        }
    };

    let trace_obj = payload.get("trace").and_then(Value::as_object);
    let root_event_id = payload
        .get("rootEventId")
        .or_else(|| payload.get("root_event_id"))
        .or_else(|| trace_obj.and_then(|t| t.get("rootEventId").or_else(|| t.get("root_event_id"))))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let parent_run_id = payload
        .get("parentRunId")
        .or_else(|| payload.get("parent_run_id"))
        .or_else(|| trace_obj.and_then(|t| t.get("parentRunId").or_else(|| t.get("parent_run_id"))))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let explicit_hop_count = payload
        .get("hopCount")
        .or_else(|| payload.get("hop_count"))
        .or_else(|| trace_obj.and_then(|t| t.get("hopCount").or_else(|| t.get("hop_count"))))
        .and_then(Value::as_u64)
        .map(|v| u32::try_from(v).unwrap_or(u32::MAX));
    let parent_hop_count = payload
        .get("parentHopCount")
        .or_else(|| payload.get("parent_hop_count"))
        .and_then(Value::as_u64)
        .map(|v| u32::try_from(v).unwrap_or(u32::MAX));
    let effective_hop_count = match (parent_hop_count, explicit_hop_count) {
        (Some(parent), Some(explicit)) => parent.saturating_add(1).max(explicit),
        (Some(parent), None) => parent.saturating_add(1),
        (None, Some(explicit)) => explicit,
        (None, None) => u32::from(root_event_id.is_some() || parent_run_id.is_some()),
    };

    let mut envelope = CustomSdkEventNormalizer::normalize(
        CustomSdkEventInput {
            instance_id,
            event_type,
            delivery_id: payload
                .get("deliveryId")
                .or_else(|| payload.get("delivery_id"))
                .and_then(Value::as_str)
                .map(str::to_string),
            actor_id,
            actor_display_name: None,
            trust_level,
            thread_key,
            correlations: Vec::new(),
            reply_channels: Vec::new(),
            parent_envelope: None,
            parent_run_id: parent_run_id.clone(),
            payload: payload.get("payload").cloned().unwrap_or_else(|| json!({})),
        },
        now,
    )
    .map_err(|err| ApplicationError::bad_request(err.to_string()))?;

    if let Some(root_id) = root_event_id {
        envelope.trace.root_event_id = root_id;
    }
    envelope.trace.parent_run_id = parent_run_id;
    envelope.trace.hop_count = effective_hop_count;
    Ok(envelope)
}

pub(crate) async fn ensure_sdk_source_exists(
    engine: &PulseEngine,
    instance_id: &str,
    now_iso: &str,
) -> Result<(), ApplicationError> {
    if engine
        .store()
        .get_source(instance_id)
        .await
        .map_err(map_sqlx_error)?
        .is_some()
    {
        return Ok(());
    }
    engine
        .store()
        .upsert_source(PulseSourceUpsert {
            id: instance_id.to_string(),
            kind: EventSourceKind::SdkCustom,
            title: format!("SDK Custom ({instance_id})"),
            enabled: true,
            healthy: true,
            status_message: None,
            cursor_watermark: None,
            public_webhook_path: None,
            config_json: json!({}),
            signing_secret: None,
            now: now_iso.to_string(),
        })
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

pub(crate) fn map_sqlx_error(err: sqlx::Error) -> ApplicationError {
    ApplicationError::internal(err.to_string())
}

pub(crate) fn map_pulse_error(err: PulseError) -> ApplicationError {
    match err {
        PulseError::Database(db_err) => ApplicationError::internal(db_err.to_string()),
        PulseError::ValidationFailed(violations) => ApplicationError::bad_request(format!(
            "Pulse rule validation failed with {} violation(s)",
            violations.len()
        ))
        .with_detail(json!({ "violations": violations })),
        PulseError::WebhookRejected(verify_err) => {
            ApplicationError::unauthorized(verify_err.to_string())
        }
        PulseError::Temporal(temp_err) => ApplicationError::bad_request(temp_err.to_string()),
        PulseError::NotFound(entity) => ApplicationError::not_found(entity),
    }
}

/// Request payload accepted by `handle_power_resume_catchup` (wire-compatible with
/// Electron `PowerResumeBridge` JSON payloads on `/api/pulse/power-resume`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerResumeCatchupRequest {
    #[serde(default, alias = "reason")]
    pub event: Option<String>,
    #[serde(default)]
    pub resumed_at: Option<String>,
    #[serde(default)]
    pub suspended_at: Option<String>,
    #[serde(default)]
    pub sleep_duration_ms: Option<u64>,
    #[serde(default)]
    pub sleep_duration_secs: Option<u64>,
    #[serde(default)]
    pub trigger_events: Vec<String>,
    #[serde(default)]
    pub default_grace_window_secs: Option<i64>,
    #[serde(default)]
    pub daily_cron_grace_window_secs: Option<i64>,
}

/// Summary returned by `handle_power_resume_catchup` after coalescing missed sleep triggers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerResumeCatchupReport {
    pub event: String,
    pub evaluated_at: String,
    pub sleep_duration_secs: Option<u64>,
    pub executed_rule_ids: Vec<String>,
    pub skipped_rule_ids: Vec<String>,
    pub failed_rule_ids: Vec<String>,
    pub coalesced_missed_slots: usize,
    pub resumed_worker_ids: Vec<String>,
}

pub(crate) struct PowerResumeCatchupExecution {
    pub report: PowerResumeCatchupReport,
    pub emitted_events: Vec<EventEnvelope>,
    pub dispatch_plans: Vec<PulseDispatchPlan>,
    pub tidy_runs: Vec<MemoryTidyRunRecord>,
    pub bot_item_events: Vec<BotHostEvent>,
    pub resumed_workers: Vec<BotWorkerRunRecord>,
}

/// Syncs a Bot's built-in `memory-tidy-up` and `look-around` automation definitions into
/// `PulseEngine` rules.
#[allow(dead_code)]
pub(crate) async fn sync_bot_builtin_automations_with(
    engine: &PulseEngine,
    bot_id: &str,
    tidy_record: Option<&BotAutomationRecord>,
    look_around_record: Option<&BotAutomationRecord>,
    now: DateTime<Utc>,
) -> Result<Vec<PulseRuleView>, ApplicationError> {
    let mut saved = Vec::with_capacity(2);

    let tidy_cfg = tidy_record
        .map(MemoryTidyUpAutomationConfig::from_automation_record)
        .unwrap_or_else(|| MemoryTidyUpAutomationConfig::default_for_bot(bot_id));
    let tidy_rule = engine
        .save_rule(
            Some(tidy_cfg.rule_id()),
            tidy_cfg.enabled,
            MandateOrigin::ExplicitHuman,
            tidy_cfg.to_pulse_rule_spec(),
            None,
            now,
        )
        .await
        .map_err(map_pulse_error)?;
    saved.push(tidy_rule);

    let look_cfg = look_around_record
        .map(LookAroundAutomationConfig::from_automation_record)
        .unwrap_or_else(|| LookAroundAutomationConfig::default_for_bot(bot_id));
    let look_spec = look_cfg
        .to_pulse_rule_spec()
        .map_err(|err| ApplicationError::bad_request(err.to_string()))?;
    let look_rule = engine
        .save_rule(
            Some(look_cfg.rule_id()),
            look_cfg.enabled,
            MandateOrigin::ExplicitHuman,
            look_spec,
            None,
            now,
        )
        .await
        .map_err(map_pulse_error)?;
    saved.push(look_rule);

    Ok(saved)
}

/// Registers a one-shot `PulseTemporalSpec::Once` rule for resuming a `usage_limit_paused` worker.
#[allow(dead_code)]
pub(crate) async fn register_usage_limit_resume_timer_with(
    engine: &PulseEngine,
    plan: &UsageLimitResumePlan,
    now: DateTime<Utc>,
) -> Result<PulseRuleView, ApplicationError> {
    engine
        .save_rule(
            Some(plan.rule_id.clone()),
            true,
            MandateOrigin::ExplicitHuman,
            plan.to_pulse_rule_spec(),
            None,
            now,
        )
        .await
        .map_err(map_pulse_error)
}

/// Evaluates all due temporal rules under [`CoalescedCatchupPlanner`] after machine wake,
/// advancing skipped stale rules past `now`, executing each approved rule at most once,
/// and waking any due `usage_limit_paused` workers.
#[allow(clippy::too_many_arguments, dead_code)]
pub(crate) async fn run_power_resume_catchup_with(
    pool: &SqlitePool,
    engine: &PulseEngine,
    request: &PowerResumeCatchupRequest,
    busy_rule_ids: &HashSet<String>,
    tidy_model: Arc<dyn ToolFreeMemoryTidyModel>,
    look_around_inspector: Arc<dyn LookAroundInspector>,
    worker_adapter: Arc<dyn WorkerExecutionAdapter>,
    now_fallback: DateTime<Utc>,
) -> Result<PowerResumeCatchupExecution, ApplicationError> {
    ensure_pulse_schema(pool).await.map_err(map_sqlx_error)?;
    ensure_bot_v2_schema(pool).await.map_err(map_sqlx_error)?;

    let now = request
        .resumed_at
        .as_deref()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or(now_fallback);
    let now_iso = now.to_rfc3339_opts(SecondsFormat::Millis, true);
    let sleep_duration_secs = request
        .sleep_duration_secs
        .or_else(|| request.sleep_duration_ms.map(|ms| ms / 1000));

    let planner = CoalescedCatchupPlanner::new(
        request
            .default_grace_window_secs
            .unwrap_or(DEFAULT_CATCHUP_GRACE_WINDOW_SECS),
        request
            .daily_cron_grace_window_secs
            .unwrap_or(DAILY_CRON_CATCHUP_GRACE_WINDOW_SECS),
    );

    let due_rules = engine
        .store()
        .list_due_temporal_rules(&now_iso)
        .await
        .map_err(map_sqlx_error)?;

    let mut rules_by_id: HashMap<String, PulseRuleView> = HashMap::with_capacity(due_rules.len());
    let mut candidates = Vec::with_capacity(due_rules.len());
    for rule in due_rules {
        if let Some(candidate) =
            catchup_candidate_from_rule(&rule, busy_rule_ids.contains(&rule.id))
        {
            candidates.push(candidate);
        }
        rules_by_id.insert(rule.id.clone(), rule);
    }

    let plan = planner.plan(&candidates, sleep_duration_secs, now);
    let mut report = PowerResumeCatchupReport {
        event: request
            .event
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "resume".to_string()),
        evaluated_at: now_iso.clone(),
        sleep_duration_secs,
        coalesced_missed_slots: plan.coalesced_missed_slots,
        ..Default::default()
    };

    // Advance stale/non-catch-up skipped rules past `now` so the regular 15s temporal worker
    // does not immediately fire expired sleep slots right after catch-up finishes.
    for disposition in &plan.skipped {
        match disposition {
            CatchupDisposition::SkippedTooOld { rule_id, .. }
            | CatchupDisposition::SkippedCatchUpDisabled { rule_id, .. } => {
                report.skipped_rule_ids.push(rule_id.clone());
                if let Some(rule) = rules_by_id.get(rule_id)
                    && let Some(temporal_spec) = rule.spec.temporal.as_ref()
                {
                    let (next_iso, disable_rule) = match temporal_spec {
                        PulseTemporalSpec::Once { .. } => (None, true),
                        other => {
                            let next = TemporalEvaluator::compute_next_fire_at(other, now)
                                .ok()
                                .flatten()
                                .map(|dt| dt.to_rfc3339());
                            (next, false)
                        }
                    };
                    let _ = engine
                        .store()
                        .update_rule_schedule(&rule.id, next_iso.as_deref(), disable_rule, &now_iso)
                        .await;
                }
            }
            CatchupDisposition::SkippedBusy { rule_id }
            | CatchupDisposition::SkippedNotDue { rule_id, .. } => {
                report.skipped_rule_ids.push(rule_id.clone());
            }
            CatchupDisposition::ExecuteOnce { .. } => {}
        }
    }

    let mut emitted_events = Vec::new();
    let mut dispatch_plans = Vec::new();
    let mut tidy_runs = Vec::new();
    let mut bot_item_events = Vec::new();

    for exec in &plan.to_execute {
        let Some(rule) = rules_by_id.get(&exec.rule_id) else {
            continue;
        };
        let Some(temporal_spec) = rule.spec.temporal.as_ref() else {
            continue;
        };

        let (next_iso, disable_after_fire) = match temporal_spec {
            PulseTemporalSpec::Once { .. } => (None, true),
            other => {
                let next = TemporalEvaluator::compute_next_fire_at(other, now)
                    .ok()
                    .flatten()
                    .map(|dt| dt.to_rfc3339());
                (next, false)
            }
        };
        let _ = engine
            .store()
            .update_rule_schedule(&rule.id, next_iso.as_deref(), disable_after_fire, &now_iso)
            .await;

        if let Some(binding) = classify_builtin_bot_rule(&rule.id, Some(&rule.spec)) {
            match binding {
                BuiltinBotRuleBinding::MemoryTidyUp {
                    bot_id,
                    model_override,
                    dry_run,
                } => match dispatch_builtin_memory_tidy_up_with(
                    pool,
                    &bot_id,
                    model_override,
                    dry_run,
                    tidy_model.clone(),
                    now,
                )
                .await
                {
                    Ok(record) => {
                        let summary = format!("Caught up memory tidy-up run `{}`", record.id);
                        let _ = engine
                            .store()
                            .record_rule_task_run(&rule.id, "succeeded", &summary, &now_iso)
                            .await;
                        tidy_runs.push(record);
                        report.executed_rule_ids.push(rule.id.clone());
                    }
                    Err(err) => {
                        let _ = engine
                            .store()
                            .record_rule_task_run(&rule.id, "failed", &err, &now_iso)
                            .await;
                        report.failed_rule_ids.push(rule.id.clone());
                    }
                },
                BuiltinBotRuleBinding::LookAround {
                    bot_id,
                    read_only,
                    model_override,
                } => match dispatch_builtin_look_around_with(
                    pool,
                    engine,
                    &rule.id,
                    &bot_id,
                    read_only,
                    model_override,
                    look_around_inspector.clone(),
                    now,
                )
                .await
                {
                    Ok(LookAroundDispatchOutcome::Completed { created_items, .. }) => {
                        let summary = format!(
                            "Caught up look-around pass ({} suggestion(s))",
                            created_items.len()
                        );
                        let _ = engine
                            .store()
                            .record_rule_task_run(&rule.id, "succeeded", &summary, &now_iso)
                            .await;
                        for item in created_items {
                            bot_item_events.push(BotHostEvent::BotItemChanged {
                                bot_id: item.bot_id,
                                group_id: item.group_id,
                                item_id: item.id,
                                status: item.status,
                                version: item.version,
                            });
                        }
                        report.executed_rule_ids.push(rule.id.clone());
                    }
                    Ok(LookAroundDispatchOutcome::Failed { error, .. }) => {
                        let _ = engine
                            .store()
                            .record_rule_task_run(&rule.id, "failed", &error, &now_iso)
                            .await;
                        report.failed_rule_ids.push(rule.id.clone());
                    }
                    Ok(LookAroundDispatchOutcome::AutoPausedNeedsYou {
                        alert_item, error, ..
                    }) => {
                        let _ = engine
                            .store()
                            .record_rule_task_run(&rule.id, "failed", &error, &now_iso)
                            .await;
                        bot_item_events.push(BotHostEvent::BotItemChanged {
                            bot_id: alert_item.bot_id,
                            group_id: alert_item.group_id,
                            item_id: alert_item.id,
                            status: alert_item.status,
                            version: alert_item.version,
                        });
                        report.failed_rule_ids.push(rule.id.clone());
                    }
                    Err(err) => {
                        let _ = engine
                            .store()
                            .record_rule_task_run(&rule.id, "failed", &err, &now_iso)
                            .await;
                        report.failed_rule_ids.push(rule.id.clone());
                    }
                },
                BuiltinBotRuleBinding::UsageLimitResume { .. } => {
                    // Handled once below via `dispatch_usage_limit_resume_with` so multiple expired
                    // worker timers coalesce cleanly.
                    let _ = engine
                        .store()
                        .record_rule_task_run(
                            &rule.id,
                            "succeeded",
                            "Triggered usage-limit worker resume on power wake",
                            &now_iso,
                        )
                        .await;
                    report.executed_rule_ids.push(rule.id.clone());
                }
            }
            continue;
        }

        // Non-builtin temporal rule: emit one synthetic temporal envelope and ingest into Pulse.
        let tick_result = TemporalEvaluator::evaluate_due_rule(
            &rule.id,
            temporal_spec,
            exec.scheduled_fire_at,
            now,
            false,
        );
        match tick_result {
            Ok(tick) => {
                if let Some(envelope) = tick.emitted_envelope {
                    match engine.ingest_event(envelope.clone(), now).await {
                        Ok(outcome) => {
                            emitted_events.push(envelope);
                            dispatch_plans.push(outcome.dispatch_plan);
                            report.executed_rule_ids.push(rule.id.clone());
                        }
                        Err(_) => {
                            report.failed_rule_ids.push(rule.id.clone());
                        }
                    }
                }
            }
            Err(_) => {
                report.failed_rule_ids.push(rule.id.clone());
            }
        }
    }

    // Always scan due `usage_limit_paused` workers once on wake so quota-reset workers resume
    // immediately even if sleep lasted past their reset window.
    let resumed_workers = dispatch_usage_limit_resume_with(pool, worker_adapter, now)
        .await
        .map_err(ApplicationError::internal)?;
    report.resumed_worker_ids = resumed_workers.iter().map(|w| w.id.clone()).collect();

    Ok(PowerResumeCatchupExecution {
        report,
        emitted_events,
        dispatch_plans,
        tidy_runs,
        bot_item_events,
        resumed_workers,
    })
}
