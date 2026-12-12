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


mod args_and_catchup;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
use args_and_catchup::*;

#[allow(unused_imports)]
pub use args_and_catchup::{PowerResumeCatchupReport, PowerResumeCatchupRequest};
#[allow(unused_imports)]
pub(crate) use args_and_catchup::{
    PowerResumeCatchupExecution, PulseWebhookIngestArgs, ensure_sdk_source_exists,
    is_webhook_source_kind, map_pulse_error, map_sqlx_error, register_usage_limit_resume_timer_with,
    require_str_field_aliases, run_power_resume_catchup_with, sync_bot_builtin_automations_with,
    unwrap_input,
};
