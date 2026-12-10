//! Host-side Pulse Event Engine runtime, `DomainCommand::Pulse*` execution,
//! principal/mandate enforcement, webhook verification, and Temporal/Outbox background worker.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use api_types::{
    bot_v2::{BotAutomationRecord, BotHostEvent, BotWorkerRunRecord, MemoryTidyRunRecord},
    pulse::{
        EventEnvelope, EventSourceKind, EventTrace, EventTrustLevel, MandateOrigin, PulseEvalMode,
        PulseRuleSpec, PulseRuleView, PulseSourceView, PulseTemporalSpec,
    },
};
use application::{ApplicationError, DomainCommand, Principal};
use base64::Engine as _;
use bots::{
    items::WorkerExecutionAdapter,
    memory::{RuleBasedMemoryTidyModel, ToolFreeMemoryTidyModel},
};
use chrono::{DateTime, SecondsFormat, Utc};
use db::models::{
    bot_v2::ensure_bot_v2_schema,
    pulse::{PulseSourceUpsert, ensure_pulse_schema, pulse_outbox_wake},
};
use pulse::{
    BuiltinBotRuleBinding, CatchupDisposition, CoalescedCatchupPlanner, CustomSdkEventInput,
    CustomSdkEventNormalizer, DAILY_CRON_CATCHUP_GRACE_WINDOW_SECS,
    DEFAULT_CATCHUP_GRACE_WINDOW_SECS, LookAroundAutomationConfig, MAX_WEBHOOK_PAYLOAD_BYTES,
    MemoryTidyUpAutomationConfig, PulseDispatchPlan, PulseEngine, PulseError,
    StandardWebhookHeaders, TemporalEvaluator, UsageLimitResumePlan, catchup_candidate_from_rule,
    classify_builtin_bot_rule, dry_run_rule, notify_pulse_temporal, pulse_temporal_wake,
    verify_standard_webhook,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use uuid::Uuid;
use workflows::{DecideUserGate, WorkflowCore, WorkflowStore, notify_workflow_work};

#[cfg(test)]
use crate::pulse_dispatch::ServerLookAroundInspector;
use crate::{
    domains::ServerApplicationDomains,
    pulse_dispatch::{
        LookAroundDispatchOutcome, LookAroundInspector, dispatch_builtin_look_around_with,
        dispatch_builtin_memory_tidy_up_with, dispatch_usage_limit_resume_with,
    },
    pulse_http::{
        lowercase_headers, normalize_platform_webhook_payload, verify_platform_webhook_secret,
    },
};

pub const PULSE_DECK_CHANGED_EVENT: &str = "vibex://pulse-deck-changed";

static LAST_RECEIPT_PRUNE_EPOCH_SECS: AtomicI64 = AtomicI64::new(0);

pub(crate) const fn is_pulse_domain_command(command: DomainCommand) -> bool {
    matches!(
        command,
        DomainCommand::PulseDeckSnapshot
            | DomainCommand::PulseSourceList
            | DomainCommand::PulseSourceUpsert
            | DomainCommand::PulseSourceDelete
            | DomainCommand::PulseSourceTest
            | DomainCommand::PulseRuleList
            | DomainCommand::PulseRuleSave
            | DomainCommand::PulseRuleSetMode
            | DomainCommand::PulseRuleSetEnabled
            | DomainCommand::PulseRuleDelete
            | DomainCommand::PulseRuleDryRun
            | DomainCommand::PulseEventEmit
            | DomainCommand::PulseCapturedEvents
            | DomainCommand::PulseCandidatePromote
            | DomainCommand::PulseInteractionResolve
            | DomainCommand::PulseThreadSubscribe
            | DomainCommand::PulseThreadUnsubscribe
            | DomainCommand::PulseEventSchemaList
            | DomainCommand::PulseEventSchemaDefine
            | DomainCommand::PulseWebhookIngest
    )
}

const PULSE_IDLE_FALLBACK_CAP: Duration = Duration::from_secs(5 * 60);
const PULSE_GITHUB_POLL_CAP: Duration = Duration::from_secs(60);
const PULSE_USAGE_LIMIT_CAP: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PulseWorkerWakeKind {
    Tick,
    Outbox,
    TurnSettled,
}

async fn next_pulse_worker_wake<T: Clone>(
    sleep_duration: Duration,
    mut outbox_woken: std::pin::Pin<&mut tokio::sync::futures::Notified<'_>>,
    mut temporal_woken: std::pin::Pin<&mut tokio::sync::futures::Notified<'_>>,
    after_turn_rx: &mut Option<tokio::sync::broadcast::Receiver<T>>,
) -> PulseWorkerWakeKind {
    let sleep = tokio::time::sleep(sleep_duration);
    tokio::pin!(sleep);
    loop {
        let turn_branch = async {
            match after_turn_rx.as_mut() {
                Some(rx) => rx.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = &mut sleep => return PulseWorkerWakeKind::Tick,
            _ = &mut temporal_woken => return PulseWorkerWakeKind::Tick,
            _ = &mut outbox_woken => return PulseWorkerWakeKind::Outbox,
            turn_evt = turn_branch => match turn_evt {
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    return PulseWorkerWakeKind::TurnSettled;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    tracing::warn!(
                        "Pulse temporal worker after-turn broadcast closed; disabling turn-settled wake branch"
                    );
                    *after_turn_rx = None;
                }
            },
        }
    }
}

impl ServerApplicationDomains {
    pub(crate) async fn ensure_pulse_ready(&self) -> Result<&PulseEngine, ApplicationError> {
        ensure_pulse_schema(self.writer_pool())
            .await
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        Ok(self.pulse_engine.as_ref())
    }

    pub(crate) fn emit_pulse_deck_changed(&self) {
        self.events.emit(
            PULSE_DECK_CHANGED_EVENT,
            json!({ "updatedAt": Utc::now().to_rfc3339() }),
        );
    }

    async fn compute_next_pulse_sleep_duration(&self) -> Duration {
        let Ok(engine) = self.ensure_pulse_ready().await else {
            return PULSE_IDLE_FALLBACK_CAP;
        };
        deployment::Deployment::db(self.deployment.as_ref())
            .commit_fence()
            .wait_for_commit()
            .await;
        let now = Utc::now();
        let mut earliest: Option<DateTime<Utc>> = match engine.next_due_at().await {
            Ok(due) => due,
            Err(err) => {
                tracing::warn!(%err, "failed to compute PulseEngine::next_due_at()");
                None
            }
        };

        let wf_store =
            WorkflowStore::with_pools(self.reader_pool().clone(), self.writer_pool().clone());
        match wf_store.next_waiting_step_timeout().await {
            Ok(Some(wf_timeout)) => {
                earliest = Some(match earliest {
                    Some(cur) => cur.min(wf_timeout),
                    None => wf_timeout,
                });
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(%err, "failed to query workflow next_waiting_step_timeout()");
            }
        }

        match sqlx::query_scalar::<_, Option<String>>(
            "SELECT MIN(next_attempt_at) FROM pulse_outbox WHERE status = 'pending'",
        )
        .fetch_one(self.reader_pool())
        .await
        {
            Ok(Some(raw)) => {
                if let Ok(dt) = DateTime::parse_from_rfc3339(&raw) {
                    let dt_utc = dt.with_timezone(&Utc);
                    earliest = Some(match earliest {
                        Some(cur) => cur.min(dt_utc),
                        None => dt_utc,
                    });
                }
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(%err, "failed to query pending pulse_outbox next_attempt_at");
            }
        }

        let mut cap = PULSE_IDLE_FALLBACK_CAP;
        let has_github_poll: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pulse_sources WHERE enabled = 1 AND kind = 'github_poll' LIMIT 1)",
        )
        .fetch_one(self.reader_pool())
        .await
        .unwrap_or(0);
        if has_github_poll != 0 {
            cap = cap.min(PULSE_GITHUB_POLL_CAP);
        }

        let has_usage_paused: i64 = sqlx::query_scalar(
            "SELECT CASE
                 WHEN EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'bot_worker_runs')
                  AND EXISTS(SELECT 1 FROM bot_worker_runs WHERE status = 'usage_limit_paused' LIMIT 1)
                 THEN 1 ELSE 0
             END",
        )
        .fetch_one(self.reader_pool())
        .await
        .unwrap_or(0);
        if has_usage_paused != 0 {
            cap = cap.min(PULSE_USAGE_LIMIT_CAP);
        }

        automation::compute_sleep_until_due(now, earliest, cap)
    }

    pub(crate) fn spawn_pulse_temporal_worker(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        crate::chat_inbound::register_bot_v2_event_bus(self.events.clone());
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut after_turn_rx = Some(conversations::subscribe_after_turn_events());
            let mut drain_pending = true;
            let mut crash_recovered = false;
            loop {
                let outbox_woken = pulse_outbox_wake().notified();
                tokio::pin!(outbox_woken);
                outbox_woken.as_mut().enable();

                let temporal_woken = pulse_temporal_wake().notified();
                tokio::pin!(temporal_woken);
                temporal_woken.as_mut().enable();

                if !crash_recovered {
                    if let Some(host) = weak.upgrade() {
                        if host.automation_ownership.current()
                            && let Ok(engine) = host.ensure_pulse_ready().await
                        {
                            // Gate startup recovery writes with fast ReadPool EXISTS probes.
                            let has_in_flight_outbox: i64 = sqlx::query_scalar(
                                "SELECT EXISTS(SELECT 1 FROM pulse_outbox WHERE status = 'in_flight' LIMIT 1)",
                            )
                            .fetch_one(host.reader_pool())
                            .await
                            .unwrap_or(1);
                            let outbox_ok = if has_in_flight_outbox == 0 {
                                true
                            } else {
                                let now_iso = Utc::now().to_rfc3339();
                                match engine.store().recover_in_flight_outbox(&now_iso).await {
                                    Ok(count) => {
                                        if count > 0 {
                                            tracing::warn!(
                                                recovered = count,
                                                "Recovered crash-stuck in_flight Pulse outbox rows back to pending"
                                            );
                                            drain_pending = true;
                                        }
                                        true
                                    }
                                    Err(error) => {
                                        tracing::warn!(
                                            %error,
                                            "Failed to recover in_flight Pulse outbox rows on startup"
                                        );
                                        false
                                    }
                                }
                            };

                            let has_claimed_turns: i64 = sqlx::query_scalar(
                                "SELECT EXISTS(SELECT 1 FROM pulse_bot_mailbox WHERE status = 'claimed' LIMIT 1)",
                            )
                            .fetch_one(host.reader_pool())
                            .await
                            .unwrap_or(1);
                            let turns_ok = if has_claimed_turns == 0 {
                                true
                            } else {
                                match engine.store().recover_claimed_bot_turns().await {
                                    Ok(count) => {
                                        if count > 0 {
                                            tracing::warn!(
                                                recovered = count,
                                                "Recovered crash-stuck claimed Pulse bot mailbox rows back to queued"
                                            );
                                            host.drain_all_queued_bot_mailboxes().await;
                                        }
                                        true
                                    }
                                    Err(error) => {
                                        tracing::warn!(
                                            %error,
                                            "Failed to recover claimed Pulse bot mailbox rows on startup"
                                        );
                                        false
                                    }
                                }
                            };
                            if outbox_ok && turns_ok {
                                if let Err(error) = host.bots.homes.retry_pending_deletions().await
                                {
                                    tracing::warn!(%error, "Failed to retry pending bot home deletions on startup");
                                }
                                if let Err(error) = host.bots.groups.retry_pending_deletions().await
                                {
                                    tracing::warn!(%error, "Failed to retry pending group home deletions on startup");
                                }
                                crash_recovered = true;
                            }
                        }
                    } else {
                        break;
                    }
                }

                if drain_pending {
                    drain_pending = false;
                    let Some(host) = weak.upgrade() else {
                        break;
                    };
                    if host.automation_ownership.current() {
                        host.drain_pulse_outbox().await;
                        host.drain_all_queued_bot_mailboxes().await;
                    }
                    drop(host);
                }

                let sleep_duration = match weak.upgrade() {
                    Some(host) if host.automation_ownership.current() => {
                        host.compute_next_pulse_sleep_duration().await
                    }
                    Some(_) => PULSE_IDLE_FALLBACK_CAP,
                    None => break,
                };

                let wake_kind = if sleep_duration.is_zero() {
                    PulseWorkerWakeKind::Tick
                } else {
                    next_pulse_worker_wake(
                        sleep_duration,
                        outbox_woken,
                        temporal_woken,
                        &mut after_turn_rx,
                    )
                    .await
                };
                let Some(host) = weak.upgrade() else {
                    break;
                };
                if host.automation_ownership.current() {
                    match wake_kind {
                        PulseWorkerWakeKind::Outbox => {
                            drain_pending = true;
                        }
                        PulseWorkerWakeKind::TurnSettled => {
                            host.drain_all_queued_bot_mailboxes().await;
                        }
                        PulseWorkerWakeKind::Tick => {
                            if let Err(error) = host.run_pulse_temporal_tick().await {
                                tracing::warn!(?error, "background Pulse temporal tick failed");
                            }
                        }
                    }
                }
                drop(host);
            }
        })
    }

    pub(crate) async fn run_pulse_temporal_tick(&self) -> Result<(), ApplicationError> {
        let engine = self.ensure_pulse_ready().await?;
        let now = Utc::now();
        let busy_rule_ids = self.compute_busy_pulse_rule_ids().await;
        let report = engine
            .tick_temporal(now, |rule_id| busy_rule_ids.contains(rule_id))
            .await
            .map_err(map_pulse_error)?;

        let wf_core = WorkflowCore::new(WorkflowStore::with_pools(
            self.reader_pool().clone(),
            self.writer_pool().clone(),
        ));
        for envelope in &report.emitted_events {
            if let Ok(resumed) = wf_core
                .dispatch_event_to_waiting_runs(envelope, Uuid::new_v4())
                .await
                && !resumed.is_empty()
            {
                notify_workflow_work();
            }
        }
        for outcome in &report.outcomes {
            self.execute_pulse_dispatch_plan(&outcome.dispatch_plan)
                .await;
        }
        if let Ok(expired_runs) = wf_core.expire_timed_out_waiting_steps(now).await
            && !expired_runs.is_empty()
        {
            notify_workflow_work();
        }

        self.poll_github_sources(engine, now).await;
        self.drain_pulse_outbox().await;
        self.drain_all_queued_bot_mailboxes().await;

        if let Ok(resumed_workers) =
            dispatch_usage_limit_resume_with(self.writer_pool(), self.worker_resume_adapter(), now)
                .await
        {
            for worker in resumed_workers {
                self.emit_bot_v2_event(&BotHostEvent::BotWorkerUpdated {
                    bot_id: worker.bot_id,
                    item_id: worker.item_id,
                    worker_run_id: worker.id,
                    status: worker.status,
                    progress_phase: worker.progress_phase,
                });
            }
        }

        let now_epoch = now.timestamp();
        let prev_prune = LAST_RECEIPT_PRUNE_EPOCH_SECS.load(Ordering::Relaxed);
        if now_epoch.saturating_sub(prev_prune) >= 3600
            && LAST_RECEIPT_PRUNE_EPOCH_SECS
                .compare_exchange(prev_prune, now_epoch, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let cutoff = (now - chrono::Duration::days(7)).to_rfc3339();
            let _ = engine.store().prune_receipts_before(&cutoff).await;
        }

        if !report.emitted_events.is_empty() || !report.expired_interactions.is_empty() {
            self.emit_pulse_deck_changed();
        }
        Ok(())
    }

    /// Coalesced power-resume catch-up entry point for Electron `powerMonitor` wake notifications
    /// (designed to be wired directly by `/api/pulse/power-resume` or a HostCommand).
    #[allow(dead_code)]
    pub(crate) async fn handle_power_resume_catchup(
        &self,
        request: PowerResumeCatchupRequest,
    ) -> Result<PowerResumeCatchupReport, ApplicationError> {
        let engine = self.ensure_pulse_ready().await?;
        let busy_rule_ids = self.compute_busy_pulse_rule_ids().await;
        let execution = run_power_resume_catchup_with(
            self.writer_pool(),
            engine,
            &request,
            &busy_rule_ids,
            Arc::new(RuleBasedMemoryTidyModel::default()),
            self.look_around_inspector(),
            self.worker_resume_adapter(),
            Utc::now(),
        )
        .await?;

        for envelope in &execution.emitted_events {
            self.resume_waiting_workflows(envelope).await;
        }
        for plan in &execution.dispatch_plans {
            self.execute_pulse_dispatch_plan(plan).await;
        }
        for tidy in &execution.tidy_runs {
            self.emit_bot_v2_event(&BotHostEvent::BotMemoryTidyUpdated {
                bot_id: tidy.bot_id.clone(),
                run_id: tidy.id.clone(),
                status: tidy.status,
            });
        }
        for item_event in &execution.bot_item_events {
            self.emit_bot_v2_event(item_event);
        }
        for worker in &execution.resumed_workers {
            self.emit_bot_v2_event(&BotHostEvent::BotWorkerUpdated {
                bot_id: worker.bot_id.clone(),
                item_id: worker.item_id.clone(),
                worker_run_id: worker.id.clone(),
                status: worker.status,
                progress_phase: worker.progress_phase.clone(),
            });
        }

        self.drain_pulse_outbox().await;
        self.drain_all_queued_bot_mailboxes().await;

        if !execution.report.executed_rule_ids.is_empty()
            || !execution.report.resumed_worker_ids.is_empty()
            || !execution.emitted_events.is_empty()
        {
            self.emit_pulse_deck_changed();
        }
        Ok(execution.report)
    }

    /// Syncs a Bot's built-in automation file records (`memory-tidy-up.json`, `look-around.json`)
    /// into their canonical Pulse rules.
    #[allow(dead_code)]
    pub(crate) async fn sync_bot_builtin_automations(
        &self,
        bot_id: &str,
        tidy_record: Option<&BotAutomationRecord>,
        look_around_record: Option<&BotAutomationRecord>,
    ) -> Result<Vec<PulseRuleView>, ApplicationError> {
        let engine = self.ensure_pulse_ready().await?;
        let rules = sync_bot_builtin_automations_with(
            engine,
            bot_id,
            tidy_record,
            look_around_record,
            Utc::now(),
        )
        .await?;
        self.emit_pulse_deck_changed();
        Ok(rules)
    }

    /// Removes and disarms a deleted Bot's built-in Pulse rules (`memory-tidy-up`, `look-around`).
    pub(crate) async fn remove_bot_builtin_automations(
        &self,
        bot_id: &str,
    ) -> Result<(), ApplicationError> {
        let engine = self.ensure_pulse_ready().await?;
        for rule_id in [
            MemoryTidyUpAutomationConfig::rule_id_for_bot(bot_id),
            LookAroundAutomationConfig::rule_id_for_bot(bot_id),
        ] {
            engine
                .store()
                .delete_rule(&rule_id)
                .await
                .map_err(map_sqlx_error)?;
            engine.disarm_rule_sla(&rule_id);
        }
        self.emit_pulse_deck_changed();
        Ok(())
    }

    /// Registers (or updates) a one-shot Pulse timer rule that wakes a `usage_limit_paused`
    /// Bot worker when its quota reset timestamp arrives.
    #[allow(dead_code)]
    pub(crate) async fn register_usage_limit_resume_timer(
        &self,
        plan: &UsageLimitResumePlan,
    ) -> Result<PulseRuleView, ApplicationError> {
        let engine = self.ensure_pulse_ready().await?;
        let rule = register_usage_limit_resume_timer_with(engine, plan, Utc::now()).await?;
        self.emit_pulse_deck_changed();
        Ok(rule)
    }

    pub(crate) async fn execute_pulse_command(
        &self,
        principal: &Principal,
        command: DomainCommand,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let engine = self.ensure_pulse_ready().await?;
        let now = Utc::now();
        let now_iso = now.to_rfc3339();

        match command {
            DomainCommand::PulseDeckSnapshot => {
                let project_id = args
                    .get("projectId")
                    .or_else(|| args.get("project_id"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty());
                let mut snapshot = engine
                    .deck_snapshot(project_id)
                    .await
                    .map_err(map_pulse_error)?;
                let mut busy_ids: Vec<String> = self
                    .compute_busy_pulse_rule_ids()
                    .await
                    .into_iter()
                    .collect();
                busy_ids.sort();
                snapshot.busy_rule_ids = busy_ids;
                snapshot.recent_outbox = engine
                    .read_store()
                    .list_recent_outbox(30)
                    .await
                    .map_err(map_sqlx_error)?
                    .into_iter()
                    .map(|r| r.to_entry_view())
                    .collect();
                snapshot.engine_active = self.automation_ownership.current();
                to_json_value(snapshot)
            }
            DomainCommand::PulseSourceList => {
                let sources = engine
                    .read_store()
                    .list_sources()
                    .await
                    .map_err(map_sqlx_error)?;
                to_json_value(sources)
            }
            DomainCommand::PulseSourceUpsert => {
                let payload = unwrap_input(&args);
                let input: PulseSourceUpsertArgs = decode_args(payload)?;
                let title = input.title.trim().to_string();
                if title.is_empty() {
                    return Err(ApplicationError::bad_request("source title is required"));
                }
                let id = input
                    .id
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                let existing = engine
                    .read_store()
                    .get_source(&id)
                    .await
                    .map_err(map_sqlx_error)?;
                let config_json = input
                    .config_json
                    .or_else(|| existing.as_ref().map(|e| e.config_json.clone()))
                    .unwrap_or_else(|| json!({}));
                let new_secret = input
                    .signing_secret
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let should_clear_secret =
                    new_secret.is_none() && input.clear_signing_secret == Some(true);
                let effective_secret = if should_clear_secret {
                    None
                } else {
                    new_secret.or_else(|| existing.as_ref().and_then(|e| e.signing_secret.clone()))
                };
                let public_webhook_path =
                    is_webhook_source_kind(input.kind).then(|| format!("/api/pulse/webhooks/{id}"));
                let mut record = engine
                    .store()
                    .upsert_source(PulseSourceUpsert {
                        id: id.clone(),
                        kind: input.kind,
                        title,
                        enabled: input.enabled,
                        healthy: existing.as_ref().map(|e| e.view.healthy).unwrap_or(true),
                        status_message: existing
                            .as_ref()
                            .and_then(|e| e.view.status_message.clone()),
                        cursor_watermark: existing
                            .as_ref()
                            .and_then(|e| e.view.cursor_watermark.clone()),
                        public_webhook_path,
                        config_json,
                        signing_secret: effective_secret,
                        now: now_iso.clone(),
                    })
                    .await
                    .map_err(map_sqlx_error)?;
                if should_clear_secret
                    && let Some(cleared) = engine
                        .store()
                        .clear_source_signing_secret(&id, &now_iso)
                        .await
                        .map_err(map_sqlx_error)?
                {
                    record = cleared;
                }
                crate::pulse_connectors::reset_github_poll_cooldown(&id);
                notify_pulse_temporal();
                self.emit_pulse_deck_changed();
                let view: PulseSourceView = record.view;
                to_json_value(view)
            }
            DomainCommand::PulseSourceDelete => {
                let id = require_str_field_aliases(&args, &["id", "sourceId", "source_id"])?;
                engine
                    .store()
                    .delete_source(&id)
                    .await
                    .map_err(map_sqlx_error)?;
                crate::pulse_connectors::reset_github_poll_cooldown(&id);
                self.emit_pulse_deck_changed();
                Ok(Value::Null)
            }
            DomainCommand::PulseSourceTest => {
                let result = self.execute_pulse_source_test(engine, &args, now).await?;
                to_json_value(result)
            }
            DomainCommand::PulseRuleList => {
                let project_id = args
                    .get("projectId")
                    .or_else(|| args.get("project_id"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty());
                let rules = engine
                    .read_store()
                    .list_rules(project_id)
                    .await
                    .map_err(map_sqlx_error)?;
                to_json_value(rules)
            }
            DomainCommand::PulseRuleSave => {
                let payload = unwrap_input(&args);
                let input: PulseRuleSaveArgs = decode_args(payload)?;
                let mandate = resolve_effective_mandate(principal, input.mandate_origin);
                let saved = engine
                    .save_rule_with_draft(
                        input.id,
                        input.enabled.unwrap_or(true),
                        input.draft_only.unwrap_or(false),
                        mandate,
                        input.spec,
                        input.webhook_route_id,
                        now,
                    )
                    .await
                    .map_err(map_pulse_error)?;
                if !saved.enabled {
                    engine.disarm_rule_sla(&saved.id);
                }
                self.emit_pulse_deck_changed();
                to_json_value(saved)
            }
            DomainCommand::PulseRuleSetMode => {
                let payload = unwrap_input(&args);
                let input: PulseRuleSetModeArgs = decode_args(payload)?;
                let existing = engine
                    .read_store()
                    .get_rule(&input.id)
                    .await
                    .map_err(map_sqlx_error)?
                    .ok_or_else(|| {
                        ApplicationError::not_found(format!("pulse rule `{}`", input.id))
                    })?;
                if input.eval_mode == PulseEvalMode::Auto
                    && existing.draft_only
                    && is_untrusted_webhook_principal(principal)
                {
                    return Err(ApplicationError::forbidden(
                        "untrusted webhook principal cannot promote draft rule to Auto",
                    ));
                }
                let next_enabled = input.eval_mode != PulseEvalMode::Off;
                let promote_draft = next_enabled && !is_untrusted_webhook_principal(principal);
                let next_fire_owned = if next_enabled
                    && (!existing.draft_only || promote_draft)
                    && let Some(temporal) = &existing.spec.temporal
                {
                    TemporalEvaluator::compute_next_fire_at(temporal, now)
                        .map_err(|err| ApplicationError::bad_request(err.to_string()))?
                        .map(|dt| dt.to_rfc3339())
                } else {
                    None
                };
                if !next_enabled {
                    engine.disarm_rule_sla(&input.id);
                }
                let updated = engine
                    .store()
                    .set_rule_mode_with_state(
                        &input.id,
                        input.eval_mode,
                        next_enabled,
                        promote_draft,
                        Some(next_fire_owned.as_deref()),
                        &now_iso,
                    )
                    .await
                    .map_err(map_sqlx_error)?
                    .ok_or_else(|| {
                        ApplicationError::not_found(format!("pulse rule `{}`", input.id))
                    })?;
                notify_pulse_temporal();
                self.emit_pulse_deck_changed();
                to_json_value(updated)
            }
            DomainCommand::PulseRuleSetEnabled => {
                let payload = unwrap_input(&args);
                let input: PulseRuleSetEnabledArgs = decode_args(payload)?;
                let existing = engine
                    .read_store()
                    .get_rule(&input.id)
                    .await
                    .map_err(map_sqlx_error)?
                    .ok_or_else(|| {
                        ApplicationError::not_found(format!("pulse rule `{}`", input.id))
                    })?;
                let next_fire_owned = if input.enabled
                    && existing.spec.eval_mode != PulseEvalMode::Off
                    && let Some(temporal) = &existing.spec.temporal
                {
                    TemporalEvaluator::compute_next_fire_at(temporal, now)
                        .map_err(|err| ApplicationError::bad_request(err.to_string()))?
                        .map(|dt| dt.to_rfc3339())
                } else {
                    None
                };
                let next_fire_ref = if input.enabled {
                    Some(next_fire_owned.as_deref())
                } else {
                    engine.disarm_rule_sla(&input.id);
                    Some(None)
                };
                let updated = engine
                    .store()
                    .set_rule_enabled(&input.id, input.enabled, next_fire_ref, &now_iso)
                    .await
                    .map_err(map_sqlx_error)?
                    .ok_or_else(|| {
                        ApplicationError::not_found(format!("pulse rule `{}`", input.id))
                    })?;
                notify_pulse_temporal();
                self.emit_pulse_deck_changed();
                to_json_value(updated)
            }
            DomainCommand::PulseRuleDelete => {
                let id = require_str_field_aliases(&args, &["id", "ruleId", "rule_id"])?;
                engine
                    .store()
                    .delete_rule(&id)
                    .await
                    .map_err(map_sqlx_error)?;
                engine.disarm_rule_sla(&id);
                self.emit_pulse_deck_changed();
                Ok(Value::Null)
            }
            DomainCommand::PulseRuleDryRun => {
                let payload = unwrap_input(&args);
                let input: PulseRuleDryRunArgs = decode_args(payload)?;
                let report = dry_run_rule(&input.spec, &input.sample_event);
                to_json_value(report)
            }
            DomainCommand::PulseEventEmit => {
                let (effective_principal, payload_owned);
                let (emit_principal, payload) = if matches!(
                    principal,
                    Principal::Remote { subject, .. } if subject == "pulse-sdk-hmac"
                ) {
                    let (verified_source_id, event_body) =
                        self.verify_sdk_hmac_emit(engine, &args, now).await?;
                    effective_principal = Principal::remote(
                        format!("pulse-sdk:{verified_source_id}"),
                        [String::from("automation.write")],
                    );
                    payload_owned = event_body;
                    (&effective_principal, &payload_owned)
                } else {
                    (principal, unwrap_input(&args))
                };
                let envelope = build_emitted_envelope(emit_principal, payload, now)?;
                if envelope.source.kind == EventSourceKind::SdkCustom {
                    ensure_sdk_source_exists(engine, &envelope.source.instance_id, &now_iso)
                        .await?;
                }
                let outcome = engine
                    .ingest_event(envelope.clone(), now)
                    .await
                    .map_err(map_pulse_error)?;
                if !outcome.duplicate_delivery && outcome.rejected_reason.is_none() {
                    self.resume_waiting_workflows(&envelope).await;
                    self.execute_pulse_dispatch_plan(&outcome.dispatch_plan)
                        .await;
                    self.drain_pulse_outbox().await;
                    self.emit_pulse_deck_changed();
                }
                to_json_value(envelope)
            }
            DomainCommand::PulseCapturedEvents => {
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .or_else(|| {
                        args.get("limit")
                            .and_then(Value::as_str)
                            .and_then(|s| s.parse().ok())
                    })
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(25);
                let events = engine
                    .read_store()
                    .list_recent_envelopes(limit)
                    .await
                    .map_err(map_sqlx_error)?;
                to_json_value(events)
            }
            DomainCommand::PulseCandidatePromote => {
                let candidate_id =
                    require_str_field_aliases(&args, &["candidateId", "candidate_id", "id"])?;
                let (plan, envelope) = engine
                    .promote_observed_candidate_with_envelope(&candidate_id, true, now)
                    .await
                    .map_err(map_pulse_error)?;
                self.resume_waiting_workflows(&envelope).await;
                self.execute_pulse_dispatch_plan(&plan).await;
                self.drain_pulse_outbox().await;
                self.emit_pulse_deck_changed();
                Ok(json!({
                    "promoted": true,
                    "candidateId": candidate_id,
                }))
            }
            DomainCommand::PulseInteractionResolve => {
                let payload = unwrap_input(&args);
                let input: PulseResolveInteractionArgs = decode_args(payload)?;
                let existing = engine
                    .read_store()
                    .get_user_interaction(&input.interaction_id)
                    .await
                    .map_err(map_sqlx_error)?
                    .ok_or_else(|| {
                        ApplicationError::not_found(format!(
                            "pulse interaction `{}`",
                            input.interaction_id
                        ))
                    })?;

                let resolved = if let (Some(raw_run_id), Some(step_id)) = (
                    existing.view.workflow_run_id.as_deref(),
                    existing.view.step_id.as_deref(),
                ) && let Ok(wf_run_id) = Uuid::parse_str(raw_run_id)
                {
                    let wf_core = WorkflowCore::new(WorkflowStore::with_pools(
                        self.reader_pool().clone(),
                        self.writer_pool().clone(),
                    ));
                    wf_core
                        .decide_user_gate(DecideUserGate {
                            run_id: wf_run_id,
                            step_id: step_id.to_string(),
                            selected_option_id: input.option_id.clone(),
                            note: input.note.clone(),
                            form_data: input.form_values.clone(),
                            operation_id: Uuid::new_v4(),
                            principal: json!({ "source": "pulse_interaction_resolve" }),
                        })
                        .await
                        .map_err(|err| ApplicationError::bad_request(err.to_string()))?;
                    notify_workflow_work();
                    engine
                        .store()
                        .get_user_interaction(&input.interaction_id)
                        .await
                        .map_err(map_sqlx_error)?
                        .unwrap_or(existing)
                } else {
                    let resolution = json!({
                        "optionId": input.option_id,
                        "note": input.note,
                        "formValues": input.form_values,
                    });
                    engine
                        .store()
                        .resolve_user_interaction(&input.interaction_id, &resolution, &now_iso)
                        .await
                        .map_err(map_sqlx_error)?
                        .unwrap_or(existing)
                };

                self.emit_pulse_deck_changed();
                to_json_value(resolved.view)
            }
            DomainCommand::PulseThreadSubscribe => {
                let payload = unwrap_input(&args);
                let input: PulseThreadSubscribeArgs = decode_args(payload)?;
                let thread_key = input.thread_key.trim();
                let subscriber_id = input.subscriber_id.trim();
                if thread_key.is_empty() || subscriber_id.is_empty() {
                    return Err(ApplicationError::bad_request(
                        "threadKey and subscriberId are required",
                    ));
                }
                if !matches!(
                    input.subscriber_kind.as_str(),
                    "session" | "bot" | "group" | "workflow"
                ) {
                    return Err(ApplicationError::bad_request(format!(
                        "unsupported subscriberKind `{}`",
                        input.subscriber_kind
                    )));
                }
                let sub = engine
                    .store()
                    .subscribe_thread(
                        &Uuid::new_v4().to_string(),
                        thread_key,
                        &input.subscriber_kind,
                        subscriber_id,
                        &now_iso,
                    )
                    .await
                    .map_err(map_sqlx_error)?;
                if input.active == Some(false) {
                    let _ = engine
                        .store()
                        .unsubscribe_thread(&sub.id)
                        .await
                        .map_err(map_sqlx_error)?;
                }
                self.emit_pulse_deck_changed();
                to_json_value(sub)
            }
            DomainCommand::PulseThreadUnsubscribe => {
                let sub_id =
                    require_str_field_aliases(&args, &["subscriptionId", "subscription_id", "id"])?;
                engine
                    .store()
                    .unsubscribe_thread(&sub_id)
                    .await
                    .map_err(map_sqlx_error)?;
                self.emit_pulse_deck_changed();
                Ok(Value::Null)
            }
            DomainCommand::PulseEventSchemaList => {
                let schemas = engine
                    .store()
                    .list_event_schemas()
                    .await
                    .map_err(map_sqlx_error)?;
                to_json_value(schemas)
            }
            DomainCommand::PulseEventSchemaDefine => {
                let payload = unwrap_input(&args);
                let input: PulseEventSchemaDefineArgs = decode_args(payload)?;
                let event_type = input.event_type.trim();
                let summary = input.summary.trim();
                if event_type.is_empty() || summary.is_empty() {
                    return Err(ApplicationError::bad_request(
                        "eventType and summary are required",
                    ));
                }
                let schema = engine
                    .store()
                    .upsert_event_schema(event_type, summary, &input.json_schema, false, &now_iso)
                    .await
                    .map_err(map_sqlx_error)?;
                to_json_value(schema)
            }
            DomainCommand::PulseWebhookIngest => {
                let input: PulseWebhookIngestArgs = decode_args(&args)?;
                self.ingest_webhook_request(engine, input, now).await
            }
            other => Err(ApplicationError::internal(format!(
                "unexpected non-pulse command `{}` routed to pulse runtime",
                other.as_str()
            ))),
        }
    }

    pub(crate) async fn ingest_webhook_request(
        &self,
        engine: &PulseEngine,
        input: PulseWebhookIngestArgs,
        now: chrono::DateTime<Utc>,
    ) -> Result<Value, ApplicationError> {
        let now_iso = now.to_rfc3339();
        let raw_bytes = base64::engine::general_purpose::STANDARD
            .decode(input.raw_body_base64.as_bytes())
            .map_err(|err| {
                ApplicationError::bad_request(format!("invalid webhook body encoding: {err}"))
            })?;

        if raw_bytes.len() > MAX_WEBHOOK_PAYLOAD_BYTES {
            return Err(ApplicationError::bad_request(format!(
                "webhook payload exceeds {MAX_WEBHOOK_PAYLOAD_BYTES} bytes"
            )));
        }

        let webhook_path = format!("/api/pulse/webhooks/{}", input.source_id);
        let source = match engine
            .store()
            .get_source(&input.source_id)
            .await
            .map_err(map_sqlx_error)?
        {
            Some(found) => found,
            None => engine
                .store()
                .get_source_by_webhook_path(&webhook_path)
                .await
                .map_err(map_sqlx_error)?
                .ok_or_else(|| {
                    ApplicationError::not_found(format!("pulse source `{}`", input.source_id))
                })?,
        };

        if !source.view.enabled {
            return Err(ApplicationError::conflict(format!(
                "pulse source `{}` is disabled",
                source.view.id
            )));
        }

        let headers = lowercase_headers(&input.headers);
        let event_type_override = headers.get("x-pulse-event-type").map(String::as_str);

        if source.view.kind == EventSourceKind::WebhookStandard {
            let std_headers = StandardWebhookHeaders {
                webhook_id: headers.get("webhook-id").map(String::as_str).unwrap_or(""),
                webhook_timestamp: headers
                    .get("webhook-timestamp")
                    .map(String::as_str)
                    .unwrap_or(""),
                webhook_signature: headers
                    .get("webhook-signature")
                    .map(String::as_str)
                    .unwrap_or(""),
            };
            let outcome = engine
                .ingest_standard_webhook(
                    &source.view.id,
                    std_headers,
                    &raw_bytes,
                    event_type_override,
                    now,
                )
                .await
                .map_err(map_pulse_error)?;

            if !outcome.duplicate_delivery && outcome.rejected_reason.is_none() {
                if let Ok(Some(envelope)) = engine
                    .store()
                    .get_envelope_by_event_id(&outcome.dispatch_plan.event_id)
                    .await
                {
                    self.resume_waiting_workflows(&envelope).await;
                }
                self.execute_pulse_dispatch_plan(&outcome.dispatch_plan)
                    .await;
                self.drain_pulse_outbox().await;
                self.emit_pulse_deck_changed();
            }

            return Ok(json!({
                "accepted": outcome.rejected_reason.is_none(),
                "eventId": outcome.dispatch_plan.event_id,
                "duplicateDelivery": outcome.duplicate_delivery,
                "rejectedReason": outcome.rejected_reason,
            }));
        }

        let allow_unsigned = source
            .config_json
            .get("allowUnsigned")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let configured_secret = source
            .signing_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(secret) = configured_secret {
            if let Err(reason) = verify_platform_webhook_secret(secret, &headers, &raw_bytes, now) {
                let _ = engine
                    .store()
                    .increment_source_rejected(&source.view.id, Some(&reason), &now_iso)
                    .await;
                self.emit_pulse_deck_changed();
                return Err(ApplicationError::unauthorized(reason));
            }
        } else if !allow_unsigned {
            let reason = "webhook source has no signingSecret configured (set configJson.allowUnsigned=true to accept unsigned webhooks)";
            let _ = engine
                .store()
                .increment_source_rejected(&source.view.id, Some(reason), &now_iso)
                .await;
            self.emit_pulse_deck_changed();
            return Err(ApplicationError::unauthorized(reason));
        }

        let parsed_json: Value = serde_json::from_slice(&raw_bytes).map_err(|err| {
            ApplicationError::bad_request(format!("webhook body is not valid JSON: {err}"))
        })?;

        if source.view.kind == EventSourceKind::Feishu
            && let Some(challenge) = parsed_json.get("challenge").and_then(Value::as_str)
        {
            return Ok(json!({ "challenge": challenge }));
        }

        let envelope = normalize_platform_webhook_payload(
            &source.view.id,
            source.view.kind,
            &source.config_json,
            &headers,
            &parsed_json,
            now,
        )?;

        let outcome = engine
            .ingest_event(envelope.clone(), now)
            .await
            .map_err(map_pulse_error)?;
        if !outcome.duplicate_delivery && outcome.rejected_reason.is_none() {
            self.resume_waiting_workflows(&envelope).await;
            self.execute_pulse_dispatch_plan(&outcome.dispatch_plan)
                .await;
            self.drain_pulse_outbox().await;
            self.emit_pulse_deck_changed();
        }

        Ok(json!({
            "accepted": outcome.rejected_reason.is_none(),
            "eventId": envelope.event_id,
            "duplicateDelivery": outcome.duplicate_delivery,
            "rejectedReason": outcome.rejected_reason,
        }))
    }

    async fn verify_sdk_hmac_emit(
        &self,
        engine: &PulseEngine,
        args: &Value,
        now: chrono::DateTime<Utc>,
    ) -> Result<(String, Value), ApplicationError> {
        let now_iso = now.to_rfc3339();
        let hmac_meta = args
            .get("__hmacVerification")
            .ok_or_else(|| ApplicationError::unauthorized("missing HMAC verification metadata"))?;
        let raw_b64 = hmac_meta
            .get("rawBodyBase64")
            .and_then(Value::as_str)
            .ok_or_else(|| ApplicationError::unauthorized("missing rawBodyBase64"))?;
        let raw_bytes = base64::engine::general_purpose::STANDARD
            .decode(raw_b64.as_bytes())
            .map_err(|_| ApplicationError::unauthorized("invalid raw body encoding"))?;
        let raw_headers: BTreeMap<String, String> = hmac_meta
            .get("headers")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let headers = lowercase_headers(&raw_headers);
        let event_body: Value = serde_json::from_slice(&raw_bytes).map_err(|err| {
            ApplicationError::bad_request(format!("invalid signed JSON body: {err}"))
        })?;
        if !event_body.is_object() {
            return Err(ApplicationError::bad_request(
                "signed event body must be a JSON object",
            ));
        }

        let source_id = headers
            .get("x-pulse-source-id")
            .cloned()
            .or_else(|| {
                event_body
                    .get("source")
                    .and_then(|s| s.get("instanceId").or_else(|| s.get("instance_id")))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| {
                event_body
                    .get("sourceInstanceId")
                    .or_else(|| event_body.get("source_instance_id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ApplicationError::unauthorized(
                    "missing source id (`x-pulse-source-id` or `sourceInstanceId`) for HMAC emit",
                )
            })?;

        let source = engine
            .store()
            .get_source(&source_id)
            .await
            .map_err(map_sqlx_error)?
            .ok_or_else(|| {
                ApplicationError::unauthorized(format!("unknown pulse source `{source_id}`"))
            })?;
        if !source.view.enabled {
            return Err(ApplicationError::unauthorized(format!(
                "pulse source `{source_id}` is disabled"
            )));
        }
        let secret = source
            .signing_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ApplicationError::unauthorized(format!(
                    "pulse source `{source_id}` has no signingSecret configured"
                ))
            })?;

        let std_headers = StandardWebhookHeaders {
            webhook_id: headers.get("webhook-id").map(String::as_str).unwrap_or(""),
            webhook_timestamp: headers
                .get("webhook-timestamp")
                .map(String::as_str)
                .unwrap_or(""),
            webhook_signature: headers
                .get("webhook-signature")
                .map(String::as_str)
                .unwrap_or(""),
        };
        if let Err(err) = verify_standard_webhook(secret, std_headers, &raw_bytes, now) {
            let reason = err.to_string();
            let _ = engine
                .store()
                .increment_source_rejected(&source.view.id, Some(&reason), &now_iso)
                .await;
            self.emit_pulse_deck_changed();
            return Err(ApplicationError::unauthorized(reason));
        }

        let mut normalized_body = event_body;
        if let Some(obj) = normalized_body.as_object_mut() {
            obj.remove("source_instance_id");
            obj.insert(
                "sourceInstanceId".to_string(),
                Value::String(source_id.clone()),
            );
            if let Some(source_obj) = obj.get_mut("source").and_then(Value::as_object_mut) {
                source_obj.remove("instance_id");
                source_obj.insert("instanceId".to_string(), Value::String(source_id.clone()));
            }
            let has_delivery_id = obj
                .get("deliveryId")
                .or_else(|| obj.get("delivery_id"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if !has_delivery_id && !std_headers.webhook_id.trim().is_empty() {
                obj.insert(
                    "deliveryId".to_string(),
                    Value::String(std_headers.webhook_id.trim().to_string()),
                );
            }
        }
        Ok((source_id, normalized_body))
    }
}

// =============================================================================
// Request DTOs & Security Helpers
// =============================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PulseSourceUpsertArgs {
    #[serde(default)]
    id: Option<String>,
    kind: EventSourceKind,
    title: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default, alias = "config_json", alias = "config")]
    config_json: Option<Value>,
    #[serde(default, alias = "signing_secret")]
    signing_secret: Option<String>,
    #[serde(default, alias = "clear_signing_secret")]
    clear_signing_secret: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PulseRuleSaveArgs {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default, alias = "draft_only")]
    draft_only: Option<bool>,
    #[serde(default, alias = "mandate_origin")]
    mandate_origin: Option<MandateOrigin>,
    #[serde(default, alias = "webhook_route_id")]
    webhook_route_id: Option<String>,
    spec: PulseRuleSpec,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PulseRuleSetModeArgs {
    #[serde(alias = "ruleId", alias = "rule_id")]
    id: String,
    #[serde(alias = "eval_mode", alias = "mode")]
    eval_mode: PulseEvalMode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PulseRuleSetEnabledArgs {
    #[serde(alias = "ruleId", alias = "rule_id")]
    id: String,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PulseRuleDryRunArgs {
    spec: PulseRuleSpec,
    #[serde(alias = "sample_event")]
    sample_event: EventEnvelope,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PulseResolveInteractionArgs {
    #[serde(alias = "interaction_id", alias = "id")]
    interaction_id: String,
    #[serde(
        default,
        alias = "option_id",
        alias = "selectedOptionId",
        alias = "selected_option_id"
    )]
    option_id: Option<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(
        default,
        alias = "form_values",
        alias = "formData",
        alias = "form_data"
    )]
    form_values: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PulseThreadSubscribeArgs {
    #[serde(alias = "thread_key")]
    thread_key: String,
    #[serde(alias = "subscriber_kind")]
    subscriber_kind: String,
    #[serde(alias = "subscriber_id")]
    subscriber_id: String,
    #[serde(default)]
    active: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PulseEventSchemaDefineArgs {
    #[serde(alias = "event_type")]
    event_type: String,
    #[serde(alias = "title", alias = "description")]
    summary: String,
    #[serde(alias = "json_schema", alias = "schemaJson", alias = "schema_json")]
    json_schema: Value,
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

const fn default_true() -> bool {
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

fn decode_args<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, ApplicationError> {
    serde_json::from_value(value.clone())
        .map_err(|err| ApplicationError::bad_request(err.to_string()))
}

fn to_json_value<T: serde::Serialize>(value: T) -> Result<Value, ApplicationError> {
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

fn is_untrusted_webhook_principal(principal: &Principal) -> bool {
    matches!(
        principal,
        Principal::Remote { subject, .. } if subject == "pulse-webhook-intake"
    )
}

fn resolve_effective_mandate(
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

fn build_emitted_envelope(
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

#[cfg(test)]
mod trace_propagation_tests {
    use super::*;

    #[test]
    fn build_emitted_envelope_preserves_and_increments_sdk_trace_chain() {
        let now = Utc::now();
        let payload = json!({
            "eventType": "ci.followup",
            "sourceInstanceId": "dimo-mcp",
            "hopCount": 3,
            "rootEventId": "evt_root_1",
            "parentRunId": "run_parent_7",
            "payload": { "step": "lint" }
        });
        let env = build_emitted_envelope(&Principal::LocalDesktop, &payload, now)
            .expect("sdk envelope builds");
        assert_eq!(env.trace.hop_count, 3);
        assert_eq!(env.trace.root_event_id, "evt_root_1");
        assert_eq!(env.trace.parent_run_id.as_deref(), Some("run_parent_7"));

        let parent_only = json!({
            "eventType": "ci.followup",
            "parentHopCount": 2,
            "rootEventId": "evt_root_2",
            "payload": {}
        });
        let child = build_emitted_envelope(&Principal::LocalDesktop, &parent_only, now)
            .expect("parent hop increments");
        assert_eq!(child.trace.hop_count, 3);
        assert_eq!(child.trace.root_event_id, "evt_root_2");

        let overflow = json!({
            "eventType": "ci.overflow",
            "hopCount": (1u64 << 32),
            "payload": {}
        });
        let clamped = build_emitted_envelope(&Principal::LocalDesktop, &overflow, now)
            .expect("overflow clamps to u32::MAX");
        assert_eq!(clamped.trace.hop_count, u32::MAX);
    }

    #[test]
    fn build_emitted_envelope_remote_preserves_non_zero_trace_chain() {
        let now = Utc::now();
        let principal = Principal::remote("pulse-sdk:agent-1", [String::from("automation.write")]);
        let payload = json!({
            "eventId": "evt-forged-id",
            "deliveryId": "dlv-1",
            "source": {
                "kind": "sdk_custom",
                "instanceId": "agent-1",
                "trustLevel": "trusted_internal"
            },
            "eventType": "sdk.chained",
            "occurredAt": now.to_rfc3339(),
            "actor": { "id": "agent-1", "isBot": true, "isSelf": false },
            "trace": {
                "rootEventId": "evt-original-root",
                "parentRunId": "run-5",
                "hopCount": 4
            },
            "payload": {}
        });
        let env =
            build_emitted_envelope(&principal, &payload, now).expect("remote envelope builds");
        assert_ne!(env.event_id, "evt-forged-id");
        assert_eq!(env.trace.root_event_id, "evt-original-root");
        assert_eq!(env.trace.parent_run_id.as_deref(), Some("run-5"));
        assert_eq!(env.trace.hop_count, 4);
    }
}

#[cfg(test)]
mod power_resume_catchup_tests {
    use std::{fs, path::PathBuf, str::FromStr};

    use api_types::{
        bot_v2::{
            BotItemPriority, BotItemSourceKind, BotItemStatus, BotStatus, BotWorkerCompletionWake,
            BotWorkerStatus, BotWorktreeStrategy, CreateBotItemRequest, DispatchWorkerRequest,
        },
        pulse::{
            BotConversationScope, BotMailboxPolicy, GateFilterAst, GateFilterCondition,
            PresetOrchestratorKind, PulseTargetSpec,
        },
    };
    use bots::{
        items::{
            BotItemService, BotWorkerOrchestrator, DefaultBotWorkerOrchestrator,
            InMemoryWorkerExecutionAdapter, SqliteBotItemService,
        },
        memory::NoopMemoryTidyModel,
    };
    use chrono::Duration;
    use db::models::bot_v2::{
        BotDb, BotItemDb, BotItemListFilter, BotWorkerRunDb, NewBotRow, NewBotWorkerRunRow,
        UpdateBotWorkerRunRow,
    };
    use pulse::{LOOK_AROUND_AUTOMATION_REL_PATH, MEMORY_TIDY_UP_AUTOMATION_REL_PATH};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;

    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "dimo-w3b-runtime-{label}-{}",
                Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&dir).expect("create scratch dir");
            Self(dir)
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    async fn setup_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory sqlite pool");
        ensure_pulse_schema(&pool)
            .await
            .expect("ensure pulse schema");
        ensure_bot_v2_schema(&pool)
            .await
            .expect("ensure bot_v2 schema");
        pool
    }

    #[tokio::test]
    async fn power_resume_catchup_coalesces_missed_tidy_skips_stale_interval_and_resumes_worker() {
        let pool = setup_pool().await;
        let engine = PulseEngine::new(pool.clone());
        let home = ScratchDir::new("catchup");
        fs::create_dir_all(home.0.join("automations")).expect("automations dir");
        fs::create_dir_all(home.0.join("memory")).expect("memory dir");
        fs::write(
            home.0.join("MEMORY.md"),
            "# Memory\n\n- Keep catch-up coalesced.\n",
        )
        .expect("MEMORY.md");
        fs::write(home.0.join("SOUL.md"), "# Soul\n").expect("SOUL.md");

        let tidy_cfg = MemoryTidyUpAutomationConfig::default_for_bot("bot-wake");
        fs::write(
            home.0.join(MEMORY_TIDY_UP_AUTOMATION_REL_PATH),
            serde_json::to_string_pretty(&tidy_cfg.to_automation_record()).expect("tidy json"),
        )
        .expect("write tidy automation");

        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-wake".into(),
                slug: "bot-wake".into(),
                name: "Wake Bot".into(),
                home_path: home.0.to_string_lossy().into_owned(),
                default_agent_id: Some("claude_code".into()),
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");

        // Machine went to sleep at 01:00 UTC and woke at 09:00 UTC (8h sleep).
        let sleep_at = DateTime::parse_from_rfc3339("2026-11-30T01:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let wake_at = DateTime::parse_from_rfc3339("2026-11-30T09:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // 1. Sync built-in automations before sleep: memory-tidy-up scheduled for 03:00 UTC (missed by 6h, inside 24h daily grace).
        let synced = sync_bot_builtin_automations_with(&engine, "bot-wake", None, None, sleep_at)
            .await
            .expect("sync builtin automations");
        assert_eq!(synced.len(), 2);
        let tidy_rule_id = MemoryTidyUpAutomationConfig::rule_id_for_bot("bot-wake");
        let look_rule_id = LookAroundAutomationConfig::rule_id_for_bot("bot-wake");
        assert!(synced.iter().any(|r| r.id == tidy_rule_id && r.enabled));
        assert!(synced.iter().any(|r| r.id == look_rule_id && !r.enabled));

        // 2. Add a 5-minute interval rule whose scheduled fire was 01:05 UTC (missed by ~8h > 15m default grace).
        let stale_rule_id = "custom-interval-stale".to_string();
        let stale_spec = PulseRuleSpec {
            name: "Stale 5m poll".into(),
            description: None,
            project_id: None,
            workspace_id: None,
            eval_mode: PulseEvalMode::Auto,
            orchestrator: PresetOrchestratorKind::DirectReflex,
            filter: GateFilterAst {
                source_kinds: Vec::new(),
                source_instance_ids: Vec::new(),
                event_types: vec!["time.interval.tick".into()],
                allowed_actors: Vec::new(),
                conditions: vec![GateFilterCondition::Eq {
                    pointer: "/ruleId".into(),
                    value: Value::String(stale_rule_id.clone()),
                }],
            },
            temporal: Some(PulseTemporalSpec::Interval {
                every_seconds: 300,
                skip_if_busy: true,
            }),
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![PulseTargetSpec::Bot {
                member_id: "bot-wake".into(),
                thread_id: None,
                conversation_scope: BotConversationScope::FixedPrimary,
                mailbox_policy: BotMailboxPolicy::CoalesceBatch,
                subscribe_thread: false,
                prompt_template: "poll".into(),
            }],
            callback: None,
            task_meta: None,
        };
        engine
            .save_rule(
                Some(stale_rule_id.clone()),
                true,
                MandateOrigin::ExplicitHuman,
                stale_spec,
                None,
                sleep_at,
            )
            .await
            .expect("save stale interval rule");

        // 3. Pause a worker until 04:00 UTC and register its one-shot usage-limit resume timer.
        let item_service = Arc::new(SqliteBotItemService::new(pool.clone()));
        let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
        let orchestrator = DefaultBotWorkerOrchestrator::new(item_service.clone(), adapter.clone());
        let item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-wake".into(),
                group_id: None,
                parent_item_id: None,
                title: "Overnight refactor".into(),
                summary: "Resume after quota reset".into(),
                status: BotItemStatus::Working,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create item");
        let worker = orchestrator
            .dispatch_worker(DispatchWorkerRequest {
                bot_id: "bot-wake".into(),
                item_id: item.id.clone(),
                prompt: "Finish overnight refactor".into(),
                role_label: Some("worker".into()),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::NewWorktree,
                worktree_path: None,
                git_branch: None,
                agent_id: Some("claude_code".into()),
                model_id: None,
                completion_wake: BotWorkerCompletionWake::Always,
                connector_grants: Vec::new(),
            })
            .await
            .expect("dispatch worker");
        let reset_at = sleep_at + Duration::hours(3); // 04:00 UTC (missed by 5h > 15m, must ALWAYS catch up!)
        orchestrator
            .handle_usage_limit_pause(
                &worker.id,
                &reset_at.to_rfc3339_opts(SecondsFormat::Millis, true),
                Some("quota reached"),
            )
            .await
            .expect("pause worker");
        let resume_plan = UsageLimitResumePlan::new(
            "bot-wake",
            &item.id,
            &worker.id,
            worker.conversation_id.clone(),
            reset_at,
            Some("quota reached".into()),
        );
        let resume_rule = register_usage_limit_resume_timer_with(&engine, &resume_plan, sleep_at)
            .await
            .expect("register resume timer");

        // 4. Execute coalesced power-resume catch-up at 09:00 UTC.
        let req = PowerResumeCatchupRequest {
            event: Some("coalesced".into()),
            resumed_at: Some(wake_at.to_rfc3339_opts(SecondsFormat::Millis, true)),
            suspended_at: Some(sleep_at.to_rfc3339_opts(SecondsFormat::Millis, true)),
            sleep_duration_ms: Some(8 * 3600 * 1000),
            sleep_duration_secs: Some(8 * 3600),
            trigger_events: vec!["resume".into(), "unlock-screen".into()],
            ..Default::default()
        };
        let execution = run_power_resume_catchup_with(
            &pool,
            &engine,
            &req,
            &HashSet::new(),
            Arc::new(NoopMemoryTidyModel),
            Arc::new(ServerLookAroundInspector::new(pool.clone())),
            adapter.clone(),
            wake_at,
        )
        .await
        .expect("power resume catch-up succeeds");

        assert!(
            execution.report.executed_rule_ids.contains(&tidy_rule_id),
            "daily memory-tidy-up missed during sleep must catch up once"
        );
        assert!(
            execution.report.executed_rule_ids.contains(&resume_rule.id),
            "usage-limit resume one-shot timer must always catch up"
        );
        assert!(
            execution.report.skipped_rule_ids.contains(&stale_rule_id),
            "5m interval missed by 8h must be skipped outside 15m grace window"
        );
        assert_eq!(execution.tidy_runs.len(), 1);
        assert_eq!(execution.report.resumed_worker_ids, vec![worker.id.clone()]);
        assert_eq!(adapter.steered_calls().len(), 1);

        // Verify schedules advanced past wake_at so subsequent regular ticks do not re-fire.
        let stale_after = engine
            .store()
            .get_rule(&stale_rule_id)
            .await
            .expect("get stale rule")
            .expect("exists");
        let stale_next = DateTime::parse_from_rfc3339(
            stale_after.next_fire_at.as_deref().expect("next_fire_at"),
        )
        .unwrap()
        .with_timezone(&Utc);
        assert!(
            stale_next > wake_at,
            "skipped stale interval rule must be rescheduled strictly after wake_at"
        );

        let resume_rule_after = engine
            .store()
            .get_rule(&resume_rule.id)
            .await
            .expect("get resume rule")
            .expect("exists");
        assert!(
            !resume_rule_after.enabled,
            "one-shot usage-limit resume rule must be disabled after firing"
        );

        let item_after = BotItemDb::get_by_id(&pool, &item.id)
            .await
            .expect("get item")
            .expect("exists");
        assert_eq!(item_after.status, BotItemStatus::Working);

        // Running catch-up a second time immediately is a clean no-op (at most 1 catch-up execution).
        let second = run_power_resume_catchup_with(
            &pool,
            &engine,
            &req,
            &HashSet::new(),
            Arc::new(NoopMemoryTidyModel),
            Arc::new(ServerLookAroundInspector::new(pool.clone())),
            adapter,
            wake_at,
        )
        .await
        .expect("second catch-up is idempotent");
        assert!(second.report.executed_rule_ids.is_empty());
        assert!(second.report.resumed_worker_ids.is_empty());
    }

    #[tokio::test]
    async fn power_resume_catchup_runs_server_look_around_inspector_and_emits_deduped_findings() {
        let pool = setup_pool().await;
        let engine = PulseEngine::new(pool.clone());
        let home = ScratchDir::new("catchup-look-around");
        fs::create_dir_all(home.0.join("automations")).expect("automations dir");
        fs::create_dir_all(home.0.join("memory")).expect("memory dir");

        let mut look_cfg = LookAroundAutomationConfig::default_for_bot("bot-look-wake");
        look_cfg.enabled = true;
        look_cfg.catch_up_once = true;
        look_cfg.schedule = "0 */4 * * *".into();
        look_cfg.model_id = Some("claude-haiku-4-5".into());
        let look_rec = look_cfg.to_automation_record();
        fs::write(
            home.0.join(LOOK_AROUND_AUTOMATION_REL_PATH),
            serde_json::to_string_pretty(&look_rec).expect("look json"),
        )
        .expect("write look-around.json");

        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-look-wake".into(),
                slug: "bot-look-wake".into(),
                name: "Look Wake Bot".into(),
                home_path: home.0.to_string_lossy().into_owned(),
                default_agent_id: Some("claude_code".into()),
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");

        // Align sleep/wake timestamps around `Utc::now()` so item/worker timestamps are consistent.
        let now = Utc::now();
        let sleep_at = now - Duration::minutes(10);
        let wake_at = now;
        let look_rule_id = look_cfg.rule_id();

        let synced = sync_bot_builtin_automations_with(
            &engine,
            "bot-look-wake",
            None,
            Some(&look_rec),
            sleep_at,
        )
        .await
        .expect("sync look-around rule");
        assert!(synced.iter().any(|r| r.id == look_rule_id && r.enabled));

        // Force look-around rule's next_fire_at to 5 minutes before wake_at (inside 15m grace window).
        let due_fire_at = (wake_at - Duration::minutes(5)).to_rfc3339();
        let now_iso = wake_at.to_rfc3339();
        engine
            .store()
            .update_rule_schedule(&look_rule_id, Some(&due_fire_at), false, &now_iso)
            .await
            .expect("schedule look-around rule due");

        // Seed a stale NeedsYou item (waiting 3h) and a recently failed worker run.
        let item_service = SqliteBotItemService::new(pool.clone());
        let needs_you = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-look-wake".into(),
                group_id: None,
                parent_item_id: None,
                title: "Confirm staging cutover".into(),
                summary: "Waiting for approval".into(),
                status: BotItemStatus::NeedsYou,
                priority: BotItemPriority::High,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: Some("Manual approval required".into()),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create needs_you item");
        let three_hours_ago =
            (wake_at - Duration::hours(3)).to_rfc3339_opts(SecondsFormat::Millis, true);
        sqlx::query("UPDATE bot_items SET updated_at = ? WHERE id = ?")
            .bind(&three_hours_ago)
            .bind(&needs_you.id)
            .execute(&pool)
            .await
            .expect("backdate needs_you item");

        let active_item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-look-wake".into(),
                group_id: None,
                parent_item_id: None,
                title: "Run nightly smoke suite".into(),
                summary: "Execute end-to-end tests".into(),
                status: BotItemStatus::Working,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::Pulse,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create active item");
        let failed_worker = BotWorkerRunDb::insert(
            &pool,
            NewBotWorkerRunRow {
                id: "wrk-wake-fail-1".into(),
                item_id: active_item.id.clone(),
                bot_id: "bot-look-wake".into(),
                delegation_run_id: None,
                conversation_id: None,
                role_label: Some("qa-worker".into()),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::Scratch,
                worktree_path: None,
                git_branch: None,
                agent_id: "claude_code".into(),
                model_id: None,
                status: BotWorkerStatus::Running,
                progress_phase: Some("smoke tests".into()),
            },
        )
        .await
        .expect("insert worker");
        BotWorkerRunDb::update_status(
            &pool,
            &failed_worker.id,
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Failed,
                error_message: Some(Some("smoke suite exited with code 1".into())),
                ..Default::default()
            },
        )
        .await
        .expect("fail worker");

        let req = PowerResumeCatchupRequest {
            event: Some("resume".into()),
            resumed_at: Some(wake_at.to_rfc3339_opts(SecondsFormat::Millis, true)),
            sleep_duration_secs: Some(600),
            ..Default::default()
        };
        let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
        let execution = run_power_resume_catchup_with(
            &pool,
            &engine,
            &req,
            &HashSet::new(),
            Arc::new(NoopMemoryTidyModel),
            Arc::new(ServerLookAroundInspector::new(pool.clone())),
            adapter.clone(),
            wake_at,
        )
        .await
        .expect("power resume catch-up with real look-around inspector");

        assert!(execution.report.executed_rule_ids.contains(&look_rule_id));
        assert_eq!(
            execution.bot_item_events.len(),
            2,
            "expected 2 look-around findings (NeedsYou + Failed worker), got: {:?}",
            execution.bot_item_events
        );

        let all_items =
            BotItemDb::list_by_bot(&pool, "bot-look-wake", BotItemListFilter::default())
                .await
                .expect("list bot items");
        let look_around_refs: HashSet<String> = all_items
            .iter()
            .filter(|i| i.source_kind == BotItemSourceKind::LookAround)
            .filter_map(|i| i.source_ref.clone())
            .collect();
        assert!(look_around_refs.contains(&format!("look-around:needs-you:{}", needs_you.id)));
        assert!(
            look_around_refs.contains(&format!("look-around:worker-failed:{}", failed_worker.id))
        );

        // Next due catch-up slot 2h later deduplicates cleanly and emits zero duplicate events.
        let later_wake = wake_at + Duration::hours(2);
        let later_due = (later_wake - Duration::minutes(2)).to_rfc3339();
        let later_iso = later_wake.to_rfc3339();
        engine
            .store()
            .update_rule_schedule(&look_rule_id, Some(&later_due), false, &later_iso)
            .await
            .expect("reschedule look-around due again");
        let later_req = PowerResumeCatchupRequest {
            event: Some("resume".into()),
            resumed_at: Some(later_wake.to_rfc3339_opts(SecondsFormat::Millis, true)),
            sleep_duration_secs: Some(300),
            ..Default::default()
        };
        let second = run_power_resume_catchup_with(
            &pool,
            &engine,
            &later_req,
            &HashSet::new(),
            Arc::new(NoopMemoryTidyModel),
            Arc::new(ServerLookAroundInspector::new(pool.clone())),
            adapter,
            later_wake,
        )
        .await
        .expect("second catch-up deduplicates");
        assert!(second.report.executed_rule_ids.contains(&look_rule_id));
        assert!(
            second.bot_item_events.is_empty(),
            "consecutive catch-up pass must deduplicate findings without spamming"
        );
    }

    #[tokio::test]
    async fn closed_after_turn_rx_disables_branch_and_does_not_spin() {
        let (tx, rx) = tokio::sync::broadcast::channel::<()>(4);
        drop(tx);
        let mut after_turn_rx = Some(rx);

        let outbox_notify = tokio::sync::Notify::new();
        let temporal_notify = tokio::sync::Notify::new();

        let outbox_woken = outbox_notify.notified();
        tokio::pin!(outbox_woken);
        outbox_woken.as_mut().enable();

        let temporal_woken = temporal_notify.notified();
        tokio::pin!(temporal_woken);
        temporal_woken.as_mut().enable();

        let kind = {
            let wake_fut = next_pulse_worker_wake(
                std::time::Duration::from_millis(120),
                outbox_woken,
                temporal_woken,
                &mut after_turn_rx,
            );
            tokio::pin!(wake_fut);

            // If RecvError::Closed spun into WakeKind::Tick, this 40ms timeout would
            // resolve immediately instead of waiting for the 120ms sleep duration.
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(40), &mut wake_fut)
                    .await
                    .is_err(),
                "closed after_turn_rx must not spin into immediate WakeKind::Tick"
            );

            // Once the 120ms deadline elapses, the timer tick still fires normally and
            // `after_turn_rx` remains disabled (`None`).
            tokio::time::timeout(std::time::Duration::from_secs(2), wake_fut)
                .await
                .expect("deadline tick should still fire after after_turn_rx closes")
        };
        assert_eq!(kind, PulseWorkerWakeKind::Tick);
        assert!(after_turn_rx.is_none());

        // Event-driven temporal notification wakes immediately without waiting for the 5m idle cap.
        let outbox_woken2 = outbox_notify.notified();
        tokio::pin!(outbox_woken2);
        outbox_woken2.as_mut().enable();
        let temporal_woken2 = temporal_notify.notified();
        tokio::pin!(temporal_woken2);
        temporal_woken2.as_mut().enable();

        temporal_notify.notify_waiters();
        let woke = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            next_pulse_worker_wake(
                PULSE_IDLE_FALLBACK_CAP,
                outbox_woken2,
                temporal_woken2,
                &mut after_turn_rx,
            ),
        )
        .await
        .expect("temporal notify must wake idle sleeper immediately");
        assert_eq!(woke, PulseWorkerWakeKind::Tick);
    }
}
