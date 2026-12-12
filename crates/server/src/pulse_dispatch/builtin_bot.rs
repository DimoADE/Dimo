use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GroupPulseV2Plan {
    BroadcastLogOnly,
    DirectSeats(Vec<BotRecord>),
    GovernanceScheduler,
}

pub(super) fn match_active_group_bot<'a>(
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

pub(super) async fn find_bot_v2_coordinator_conversation_ids(pool: &SqlitePool, bot_ref: &str) -> Vec<Uuid> {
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

pub(super) async fn find_group_v2_conversation_ids(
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

pub(super) fn read_automation_record(path: &Path) -> Option<BotAutomationRecord> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub(super) fn patch_automation_file(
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
