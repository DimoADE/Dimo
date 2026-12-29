use super::*;

pub(super) async fn find_active_turn_id(
    pool: &sqlx::SqlitePool,
    conversation_id: Uuid,
) -> Option<Uuid> {
    ConversationTurnRecord::list_for_conversation(pool, conversation_id)
        .await
        .ok()?
        .into_iter()
        .rev()
        .find(|turn| {
            matches!(
                turn.status.as_str(),
                "pending" | "queued" | "running" | "blocked"
            )
        })
        .map(|turn| turn.id)
}

pub(crate) fn resolve_fallback_agent_id_with_default(
    raw: &str,
    global_default: Option<AgentId>,
) -> Result<AgentId, String> {
    let trimmed = raw.trim();
    if let Some(kind) = agents::AgentKind::from_lenient(trimmed)
        && let Ok(canonical) = AgentId::parse(kind.as_str())
    {
        return Ok(canonical);
    }
    if !trimmed.is_empty()
        && let Ok(parsed) = AgentId::parse(trimmed)
    {
        return Ok(parsed);
    }
    if let Some(default_agent) = global_default {
        return Ok(default_agent);
    }
    AgentId::parse("claude_code").map_err(|err| err.to_string())
}

#[allow(dead_code)]
pub(crate) fn resolve_fallback_agent_id(raw: &str) -> Result<AgentId, String> {
    resolve_fallback_agent_id_with_default(raw, None)
}

pub(super) fn action_rule_id(action: &PulseDispatchAction) -> Option<&str> {
    match action {
        PulseDispatchAction::SpawnOrSendSession { rule_id, .. }
        | PulseDispatchAction::EnqueueBotMailbox { rule_id, .. }
        | PulseDispatchAction::DispatchGroupStage { rule_id, .. }
        | PulseDispatchAction::CreateUserInteraction { rule_id, .. }
        | PulseDispatchAction::StartOrResumeWorkflow { rule_id, .. }
        | PulseDispatchAction::EnqueueOutbox { rule_id, .. } => rule_id.as_deref(),
    }
}

/// Strictly read-only inspection seam used by `builtin:look-around`.
#[async_trait]
pub(crate) trait LookAroundInspector: Send + Sync {
    async fn inspect(
        &self,
        ctx: &LookAroundExecutionContext,
        bot_home: &Path,
        now: DateTime<Utc>,
    ) -> Result<Vec<SuggestionCandidate>, String>;
}

/// Read-only staleness and lookback thresholds for [`ServerLookAroundInspector`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct LookAroundThresholds {
    /// Minimum wait before an unresolved `NeedsYou` item emits a reminder.
    pub needs_you_stale_secs: i64,
    /// Minimum inactivity before a `Working` item without a healthy active worker is flagged.
    pub working_item_stale_secs: i64,
    /// Minimum inactivity before a `Waiting` item without an explicit `waiting_until` is flagged.
    pub waiting_item_stale_secs: i64,
    /// Minimum inactivity before an active worker (`Preparing` / `Running` / `WaitingForInput`)
    /// is considered stalled.
    pub worker_stalled_secs: i64,
    /// Lookback window for reporting recently `Failed` worker runs.
    pub failed_worker_lookback_secs: i64,
    /// Lookback window for reporting recently `Failed` memory tidy runs.
    pub failed_tidy_lookback_secs: i64,
}

impl Default for LookAroundThresholds {
    fn default() -> Self {
        Self {
            needs_you_stale_secs: 2 * 60 * 60,
            working_item_stale_secs: 4 * 60 * 60,
            waiting_item_stale_secs: 24 * 60 * 60,
            worker_stalled_secs: 60 * 60,
            failed_worker_lookback_secs: 24 * 60 * 60,
            failed_tidy_lookback_secs: 24 * 60 * 60,
        }
    }
}

/// Production read-only `builtin:look-around` inspector backed by SQLite Bot v2 stores
/// and the Bot's automation descriptors on disk.
///
/// Performs strictly read-only queries (zero mutations or shell executions) across:
/// 1. Unresolved `NeedsYou` items waiting beyond threshold.
/// 2. Stale `Working` items (without a healthy active worker) and overdue/blocked `Waiting` items.
/// 3. Recently `Failed` or stalled active `BotWorkerRun`s on non-terminal items.
/// 4. Unhealthy enabled connector bindings and failing Bot automations / recent failed tidy runs.
#[derive(Debug, Clone)]
pub(crate) struct ServerLookAroundInspector {
    pub(super) pool: SqlitePool,
    pub(super) thresholds: LookAroundThresholds,
}

impl ServerLookAroundInspector {
    pub(crate) fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            thresholds: LookAroundThresholds::default(),
        }
    }
}

#[async_trait]
impl LookAroundInspector for ServerLookAroundInspector {
    async fn inspect(
        &self,
        ctx: &LookAroundExecutionContext,
        bot_home: &Path,
        now: DateTime<Utc>,
    ) -> Result<Vec<SuggestionCandidate>, String> {
        ctx.ensure_read_only().map_err(|err| err.to_string())?;

        let items = BotItemDb::list_by_bot(
            &self.pool,
            &ctx.bot_id,
            BotItemListFilter {
                status: None,
                limit: Some(500),
            },
        )
        .await
        .map_err(|err| err.to_string())?;
        let workers = BotWorkerRunDb::list_by_bot(&self.pool, &ctx.bot_id, None)
            .await
            .map_err(|err| err.to_string())?;
        let bindings =
            BotConnectorBindingDb::list_by_owner(&self.pool, ConnectorOwnerKind::Bot, &ctx.bot_id)
                .await
                .map_err(|err| err.to_string())?;
        let latest_tidy = MemoryTidyRunDb::list_by_bot(&self.pool, &ctx.bot_id, 1)
            .await
            .map_err(|err| err.to_string())?;

        let items_by_id: HashMap<&str, &BotItemRecord> =
            items.iter().map(|item| (item.id.as_str(), item)).collect();
        let mut items_with_healthy_active_worker: HashSet<&str> = HashSet::new();
        for worker in &workers {
            if matches!(
                worker.status,
                BotWorkerStatus::Preparing
                    | BotWorkerStatus::Running
                    | BotWorkerStatus::WaitingForInput
            ) && let Some(updated_at) = parse_utc_timestamp(&worker.updated_at)
                .or_else(|| parse_utc_timestamp(&worker.created_at))
                && now.signed_duration_since(updated_at).num_seconds()
                    < self.thresholds.worker_stalled_secs
            {
                items_with_healthy_active_worker.insert(worker.item_id.as_str());
            }
        }

        let mut findings = Vec::new();

        // 1 & 2. Inspect unresolved `NeedsYou` items and stale/blocked active `BotItem`s.
        // Skip `LookAround`-sourced items so LookAround never creates self-amplifying reminders.
        for item in &items {
            if item.source_kind == BotItemSourceKind::LookAround {
                continue;
            }
            let updated_at = parse_utc_timestamp(&item.updated_at)
                .or_else(|| parse_utc_timestamp(&item.created_at));
            let elapsed_secs = updated_at
                .map(|ts| now.signed_duration_since(ts).num_seconds())
                .unwrap_or(0);

            match item.status {
                BotItemStatus::NeedsYou => {
                    if elapsed_secs >= self.thresholds.needs_you_stale_secs {
                        let wait_label = format_elapsed_duration(elapsed_secs);
                        let reason_detail = item
                            .needs_you_reason
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|r| format!(" Reason: {r}."))
                            .unwrap_or_default();
                        findings.push(SuggestionCandidate {
                            title: format!("Needs You reminder: {}", item.title),
                            summary: format!(
                                "Item `{}` (priority: {}) has been awaiting user input for {wait_label}.{reason_detail}",
                                item.id,
                                item.priority.as_str(),
                            ),
                            source_ref: Some(format!("look-around:needs-you:{}", item.id)),
                            category: Some("needs_you".to_string()),
                        });
                    }
                }
                BotItemStatus::Working => {
                    if !items_with_healthy_active_worker.contains(item.id.as_str())
                        && elapsed_secs >= self.thresholds.working_item_stale_secs
                    {
                        let idle_label = format_elapsed_duration(elapsed_secs);
                        findings.push(SuggestionCandidate {
                            title: format!("Stale active item: {}", item.title),
                            summary: format!(
                                "Item `{}` has remained `working` with no updates or active worker progress for {idle_label} (priority: {}).",
                                item.id,
                                item.priority.as_str(),
                            ),
                            source_ref: Some(format!("look-around:stale-item:{}", item.id)),
                            category: Some("stale_item".to_string()),
                        });
                    }
                }
                BotItemStatus::Waiting => {
                    if let Some(until_raw) = item
                        .waiting_until
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if let Some(until_ts) = parse_utc_timestamp(until_raw)
                            && until_ts <= now
                        {
                            let overdue_label = format_elapsed_duration(
                                now.signed_duration_since(until_ts).num_seconds(),
                            );
                            let topic_detail = item
                                .waiting_event_topic
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|t| format!(" Waiting topic: `{t}`."))
                                .unwrap_or_default();
                            findings.push(SuggestionCandidate {
                                title: format!("Overdue waiting item: {}", item.title),
                                summary: format!(
                                    "Item `{}` passed its waiting deadline ({until_raw}) {overdue_label} ago.{topic_detail}",
                                    item.id,
                                ),
                                source_ref: Some(format!(
                                    "look-around:waiting-overdue:{}",
                                    item.id
                                )),
                                category: Some("waiting_overdue".to_string()),
                            });
                        }
                    } else if elapsed_secs >= self.thresholds.waiting_item_stale_secs {
                        let idle_label = format_elapsed_duration(elapsed_secs);
                        let topic_detail = item
                            .waiting_event_topic
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|t| format!(" Waiting on topic `{t}`."))
                            .unwrap_or_default();
                        findings.push(SuggestionCandidate {
                            title: format!("Blocked waiting item: {}", item.title),
                            summary: format!(
                                "Item `{}` has been blocked in `waiting` state for {idle_label} with no deadline.{topic_detail}",
                                item.id,
                            ),
                            source_ref: Some(format!("look-around:stale-waiting:{}", item.id)),
                            category: Some("stale_item".to_string()),
                        });
                    }
                }
                BotItemStatus::Open | BotItemStatus::Done | BotItemStatus::Dismissed => {}
            }
        }

        // 3. Inspect recently failed or stalled active `BotWorkerRun`s on non-terminal items.
        for worker in &workers {
            let parent_item = items_by_id.get(worker.item_id.as_str()).copied();
            if let Some(parent) = parent_item
                && matches!(
                    parent.status,
                    BotItemStatus::Done | BotItemStatus::Dismissed
                )
            {
                continue;
            }
            let item_label = parent_item
                .map(|item| item.title.as_str())
                .or_else(|| {
                    worker
                        .role_label
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or(worker.id.as_str());

            match worker.status {
                BotWorkerStatus::Failed => {
                    let failed_at = worker
                        .finished_at
                        .as_deref()
                        .and_then(parse_utc_timestamp)
                        .or_else(|| parse_utc_timestamp(&worker.updated_at))
                        .or_else(|| parse_utc_timestamp(&worker.created_at));
                    if let Some(ts) = failed_at {
                        let elapsed_secs = now.signed_duration_since(ts).num_seconds();
                        if (-60..=self.thresholds.failed_worker_lookback_secs)
                            .contains(&elapsed_secs)
                        {
                            let error_detail = worker
                                .error_message
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("no error message recorded");
                            let phase_detail = worker
                                .progress_phase
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|p| format!(" (phase: {p})"))
                                .unwrap_or_default();
                            findings.push(SuggestionCandidate {
                                title: format!("Failed worker run: {item_label}"),
                                summary: format!(
                                    "Worker `{}` (agent `{}`) for item `{}` failed{phase_detail}: {error_detail}.",
                                    worker.id, worker.agent_id, worker.item_id,
                                ),
                                source_ref: Some(format!("look-around:worker-failed:{}", worker.id)),
                                category: Some("worker_failed".to_string()),
                            });
                        }
                    }
                }
                BotWorkerStatus::Preparing
                | BotWorkerStatus::Running
                | BotWorkerStatus::WaitingForInput => {
                    let updated_at = parse_utc_timestamp(&worker.updated_at)
                        .or_else(|| parse_utc_timestamp(&worker.created_at));
                    if let Some(ts) = updated_at {
                        let elapsed_secs = now.signed_duration_since(ts).num_seconds();
                        if elapsed_secs >= self.thresholds.worker_stalled_secs {
                            let idle_label = format_elapsed_duration(elapsed_secs);
                            let phase_detail = worker
                                .progress_phase
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|p| format!(" in phase `{p}`"))
                                .unwrap_or_default();
                            findings.push(SuggestionCandidate {
                                title: format!(
                                    "Stalled worker ({}): {item_label}",
                                    worker.status.as_str()
                                ),
                                summary: format!(
                                    "Worker `{}` (agent `{}`) for item `{}` has stayed `{}`{phase_detail} without updates for {idle_label}.",
                                    worker.id,
                                    worker.agent_id,
                                    worker.item_id,
                                    worker.status.as_str(),
                                ),
                                source_ref: Some(format!(
                                    "look-around:worker-stalled:{}:{}",
                                    worker.id,
                                    worker.status.as_str()
                                )),
                                category: Some("worker_stalled".to_string()),
                            });
                        }
                    }
                }
                BotWorkerStatus::UsageLimitPaused
                | BotWorkerStatus::Completed
                | BotWorkerStatus::Cancelled
                | BotWorkerStatus::HandedOver => {}
            }
        }

        // 4a. Inspect enabled connector bindings whose Vault account is missing or unhealthy.
        for binding in &bindings {
            if !binding.enabled {
                continue;
            }
            let Some(account_id) = binding
                .account_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            match ConnectorAccountDb::get_by_id(&self.pool, account_id)
                .await
                .map_err(|err| err.to_string())?
            {
                None => {
                    findings.push(SuggestionCandidate {
                        title: format!("Missing connector account for {}", binding.binding_id),
                        summary: format!(
                            "Enabled {} binding `{}` references missing connector account `{account_id}`.",
                            binding.connector_kind.as_str(),
                            binding.binding_id,
                        ),
                        source_ref: Some(format!(
                            "look-around:connector-missing:{}:{}",
                            binding.binding_id, account_id
                        )),
                        category: Some("connector_health".to_string()),
                    });
                }
                Some(account) if account.status != ConnectorAccountStatus::Active => {
                    findings.push(SuggestionCandidate {
                        title: format!(
                            "Connector {} requires attention ({})",
                            binding.binding_id,
                            account.status.as_str()
                        ),
                        summary: format!(
                            "Enabled {} binding `{}` uses {} account `{}` (`{}`) which is currently `{}`.",
                            binding.connector_kind.as_str(),
                            binding.binding_id,
                            account.provider,
                            account.label,
                            account.id,
                            account.status.as_str(),
                        ),
                        source_ref: Some(format!(
                            "look-around:connector-status:{}:{}:{}",
                            binding.binding_id,
                            account.id,
                            account.status.as_str()
                        )),
                        category: Some("connector_health".to_string()),
                    });
                }
                Some(_) => {}
            }
        }

        // 4b. Inspect read-only Bot automation files for consecutive failures.
        let automations_dir = bot_home.join("automations");
        if let Ok(entries) = fs::read_dir(&automations_dir) {
            let mut paths: Vec<_> = entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
                .collect();
            paths.sort();
            for path in paths {
                let Some(record) = read_automation_record(&path) else {
                    continue;
                };
                if record.id == BUILTIN_LOOK_AROUND_ID || record.kind == BUILTIN_LOOK_AROUND_ID {
                    continue;
                }
                if record.enabled && record.consecutive_failures > 0 {
                    let last_run_detail = record
                        .last_run_at
                        .as_deref()
                        .map(|ts| format!(" Last run: {ts}."))
                        .unwrap_or_default();
                    findings.push(SuggestionCandidate {
                        title: format!("Automation `{}` is failing", record.name),
                        summary: format!(
                            "Enabled automation `{}` (kind: `{}`) has {} consecutive failure(s).{last_run_detail}",
                            record.id, record.kind, record.consecutive_failures,
                        ),
                        source_ref: Some(format!("look-around:automation-failing:{}", record.id)),
                        category: Some("automation_health".to_string()),
                    });
                }
            }
        }

        // 4c. Inspect latest Memory Tidy-Up run for recent failure.
        if let Some(latest) = latest_tidy.first()
            && latest.status == MemoryTidyRunStatus::Failed
        {
            let failed_at = latest
                .finished_at
                .as_deref()
                .and_then(parse_utc_timestamp)
                .or_else(|| parse_utc_timestamp(&latest.created_at));
            if let Some(ts) = failed_at {
                let elapsed_secs = now.signed_duration_since(ts).num_seconds();
                if (-60..=self.thresholds.failed_tidy_lookback_secs).contains(&elapsed_secs) {
                    let error_detail = latest
                        .error_message
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("no error message recorded");
                    findings.push(SuggestionCandidate {
                        title: "Memory Tidy-Up last run failed".to_string(),
                        summary: format!(
                            "Memory tidy-up run `{}` failed: {error_detail}.",
                            latest.id,
                        ),
                        source_ref: Some(format!("look-around:memory-tidy-failed:{}", latest.id)),
                        category: Some("automation_health".to_string()),
                    });
                }
            }
        }

        // Ensure deterministic ordering across ticks for stable dedup & testability.
        findings.sort_by(|a, b| {
            a.category
                .cmp(&b.category)
                .then_with(|| a.source_ref.cmp(&b.source_ref))
                .then_with(|| a.title.cmp(&b.title))
        });

        tracing::debug!(
            bot_id = %ctx.bot_id,
            read_only = ctx.read_only,
            model_override = ctx.model_id.as_deref().unwrap_or("default"),
            finding_count = findings.len(),
            "ServerLookAroundInspector read-only inspection completed"
        );

        Ok(findings)
    }
}

pub(super) fn parse_utc_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S"))
        .ok()
        .map(|ndt| ndt.and_utc())
}

pub(super) fn format_elapsed_duration(elapsed_secs: i64) -> String {
    let secs = elapsed_secs.max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        if mins == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {mins}m")
        }
    } else {
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3600;
        if hours == 0 {
            format!("{days}d")
        } else {
            format!("{days}d {hours}h")
        }
    }
}

/// Outcome of a single `builtin:look-around` dispatch pass.
#[derive(Debug, Clone)]
pub(crate) enum LookAroundDispatchOutcome {
    Completed {
        created_items: Vec<BotItemRecord>,
        deduplicated_count: usize,
    },
    Failed {
        consecutive_failures: u32,
        remaining_before_pause: u32,
        error: String,
    },
    AutoPausedNeedsYou {
        consecutive_failures: u32,
        alert_item: Box<BotItemRecord>,
        error: String,
    },
}
