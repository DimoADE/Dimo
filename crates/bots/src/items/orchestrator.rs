//! Concrete observable multi-Worker orchestrator (`DefaultBotWorkerOrchestrator`)
//! backed by SQLite (`bot_worker_runs` + `bot_items`), [`SqliteBotItemService`],
//! and the [`WorkerExecutionAdapter`] runtime seam (ADR-0094).

use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use api_types::bot_v2::{
    BotHostEvent, BotItemRecord, BotItemStatus, BotWorkerRunRecord, BotWorkerStatus,
    BotWorktreeStrategy, DispatchWorkerRequest, UpdateBotItemRequest, WorkspaceTopologySnapshot,
};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use db::models::bot_v2::{
    BotDb, BotItemDb, BotWorkerRunDb, NewBotWorkerRunRow, UpdateBotWorkerRunRow,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::{
    error::{BotError, BotResult},
    items::{
        BotItemService, BotWorkerOrchestrator, WorkerHandOverResult, WorkerInspectionSnapshot,
        item_service::{SqliteBotItemService, normalize_rfc3339_utc},
        runtime_adapter::{WorkerExecutionAdapter, WorkerLaunchSpec, WorkerRespondOutcome},
    },
};

const OPTIMISTIC_RETRY_ATTEMPTS: usize = 8;
const BATCH_DISPATCH_CONCURRENCY: usize = 4;
const USAGE_LIMIT_PHASE_PREFIX: &str = "usage_limit_paused until ";
const USAGE_LIMIT_EVENT_TOPIC: &str = "bot.worker.usage_limit_reset";

/// Per-request outcome returned by [`DefaultBotWorkerOrchestrator::dispatch_worker_batch_detailed`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerBatchDispatchOutcome {
    /// Worker row was persisted (either `running` on launch success or `failed` if the runtime launch failed).
    Persisted { worker: Box<BotWorkerRunRecord> },
    /// Request failed pre-persistence validation (for example invalid `item_id` or `bot_id` mismatch).
    Rejected { index: usize, error: String },
}

/// Concrete SQLite + [`WorkerExecutionAdapter`] implementation of [`BotWorkerOrchestrator`].
#[derive(Clone)]
pub struct DefaultBotWorkerOrchestrator {
    pool: SqlitePool,
    item_service: Arc<SqliteBotItemService>,
    adapter: Arc<dyn WorkerExecutionAdapter>,
    event_tx: broadcast::Sender<BotHostEvent>,
}

impl DefaultBotWorkerOrchestrator {
    /// Creates an orchestrator sharing `item_service`'s SQLite pool and [`BotHostEvent`] bus.
    pub fn new(
        item_service: Arc<SqliteBotItemService>,
        adapter: Arc<dyn WorkerExecutionAdapter>,
    ) -> Self {
        let pool = item_service.pool().clone();
        let event_tx = item_service.event_sender();
        Self {
            pool,
            item_service,
            adapter,
            event_tx,
        }
    }

    /// Creates an orchestrator directly from a SQLite pool, runtime adapter, and event sender.
    pub fn with_event_sender(
        pool: SqlitePool,
        adapter: Arc<dyn WorkerExecutionAdapter>,
        event_tx: broadcast::Sender<BotHostEvent>,
    ) -> Self {
        let item_service = Arc::new(SqliteBotItemService::with_event_sender(
            pool.clone(),
            event_tx.clone(),
        ));
        Self {
            pool,
            item_service,
            adapter,
            event_tx,
        }
    }

    /// Subscribes to [`BotHostEvent`] broadcasts emitted by this orchestrator and its item service.
    pub fn subscribe(&self) -> broadcast::Receiver<BotHostEvent> {
        self.event_tx.subscribe()
    }

    /// Returns a reference to the shared [`SqliteBotItemService`].
    pub fn item_service(&self) -> &Arc<SqliteBotItemService> {
        &self.item_service
    }

    /// Fetches a single `BotWorkerRunRecord` by ID.
    pub async fn get_worker(&self, worker_run_id: &str) -> BotResult<BotWorkerRunRecord> {
        if worker_run_id.trim().is_empty() {
            return Err(BotError::InvalidInput(
                "worker_run_id cannot be empty".into(),
            ));
        }
        BotWorkerRunDb::get_by_id(&self.pool, worker_run_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("bot_worker_run `{worker_run_id}`")))
    }

    /// Lists worker runs belonging to `bot_id`, optionally filtered by status.
    pub async fn list_bot_workers(
        &self,
        bot_id: &str,
        status: Option<BotWorkerStatus>,
    ) -> BotResult<Vec<BotWorkerRunRecord>> {
        if bot_id.trim().is_empty() {
            return Err(BotError::InvalidInput("bot_id cannot be empty".into()));
        }
        Ok(BotWorkerRunDb::list_by_bot(&self.pool, bot_id, status).await?)
    }

    /// Dispatches independent workers concurrently (bounded by
    /// `BATCH_DISPATCH_CONCURRENCY`) and returns outcomes sorted by original
    /// input index.
    async fn dispatch_batch_internal(
        &self,
        requests: Vec<DispatchWorkerRequest>,
    ) -> Vec<(usize, SingleDispatchOutcome)> {
        let total = requests.len();
        let semaphore = Arc::new(tokio::sync::Semaphore::new(BATCH_DISPATCH_CONCURRENCY));
        let mut join_set = tokio::task::JoinSet::new();
        let mut task_indices: HashMap<tokio::task::Id, usize> = HashMap::with_capacity(total);

        for (index, request) in requests.into_iter().enumerate() {
            let orchestrator = self.clone();
            let semaphore = Arc::clone(&semaphore);
            let handle = join_set.spawn(async move {
                let _permit = semaphore
                    .acquire_owned()
                    .await
                    .expect("batch dispatch semaphore is never closed");
                let outcome = orchestrator.dispatch_single_internal(request).await;
                (index, outcome)
            });
            task_indices.insert(handle.id(), index);
        }

        let mut indexed = Vec::with_capacity(total);
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(entry) => indexed.push(entry),
                Err(join_err) => {
                    let index = task_indices.remove(&join_err.id()).unwrap_or(usize::MAX);
                    tracing::error!(
                        index,
                        error = %join_err,
                        "worker batch dispatch task panicked"
                    );
                    indexed.push((
                        index,
                        SingleDispatchOutcome::Rejected(BotError::Internal(anyhow::anyhow!(
                            "worker batch dispatch task panicked: {join_err}"
                        ))),
                    ));
                }
            }
        }
        indexed.sort_by_key(|(index, _)| *index);
        indexed
    }

    /// Batch dispatch variant returning per-index outcomes including pre-validation rejections.
    pub async fn dispatch_worker_batch_detailed(
        &self,
        requests: Vec<DispatchWorkerRequest>,
    ) -> BotResult<Vec<WorkerBatchDispatchOutcome>> {
        if requests.is_empty() {
            return Err(BotError::InvalidInput(
                "dispatch_worker_batch requires at least one request".into(),
            ));
        }

        let indexed = self.dispatch_batch_internal(requests).await;
        let mut outcomes = Vec::with_capacity(indexed.len());
        for (index, outcome) in indexed {
            match outcome {
                SingleDispatchOutcome::Running(worker)
                | SingleDispatchOutcome::LaunchFailed(worker, _) => {
                    outcomes.push(WorkerBatchDispatchOutcome::Persisted {
                        worker: Box::new(worker),
                    });
                }
                SingleDispatchOutcome::Rejected(err) => {
                    tracing::warn!(
                        index,
                        error = %err,
                        "worker batch dispatch request rejected before launch"
                    );
                    outcomes.push(WorkerBatchDispatchOutcome::Rejected {
                        index,
                        error: err.to_string(),
                    });
                }
            }
        }
        Ok(outcomes)
    }

    /// Updates a live worker's `progress_phase` and emits [`BotHostEvent::BotWorkerUpdated`].
    pub async fn record_worker_progress(
        &self,
        worker_run_id: &str,
        phase: &str,
    ) -> BotResult<BotWorkerRunRecord> {
        let trimmed = phase.trim();
        if trimmed.is_empty() {
            return Err(BotError::InvalidInput(
                "progress phase cannot be empty".into(),
            ));
        }

        let worker = self.get_worker(worker_run_id).await?;
        if worker.status.is_terminal() {
            return Err(BotError::InvalidInput(format!(
                "cannot record progress for worker `{}` in terminal status `{}`",
                worker.id,
                worker.status.as_str()
            )));
        }

        let updated = BotWorkerRunDb::update_status(
            &self.pool,
            &worker.id,
            UpdateBotWorkerRunRow {
                status: worker.status,
                progress_phase: Some(Some(trimmed.to_string())),
                ..Default::default()
            },
        )
        .await?;

        self.emit_worker_updated(&updated);
        Ok(updated)
    }

    /// Transitions a live worker to `waiting_for_input` and emits [`BotHostEvent::BotWorkerUpdated`].
    pub async fn mark_worker_waiting_for_input(
        &self,
        worker_run_id: &str,
        phase: Option<&str>,
    ) -> BotResult<BotWorkerRunRecord> {
        let worker = self.get_worker(worker_run_id).await?;
        if worker.status.is_terminal() {
            return Err(BotError::InvalidInput(format!(
                "cannot mark terminal worker `{}` (`{}`) as waiting_for_input",
                worker.id,
                worker.status.as_str()
            )));
        }

        let next_phase = phase
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| "waiting_for_input".to_string());

        let updated = BotWorkerRunDb::update_status(
            &self.pool,
            &worker.id,
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::WaitingForInput,
                progress_phase: Some(Some(next_phase)),
                ..Default::default()
            },
        )
        .await?;

        self.emit_worker_updated(&updated);
        Ok(updated)
    }

    /// Marks a rate-limited worker as `usage_limit_paused` and sets the parent `BotItem`'s
    /// `waiting_until = reset_at` so Pulse / catch-up resumes it automatically instead of failing.
    pub async fn handle_usage_limit_pause(
        &self,
        worker_run_id: &str,
        reset_at: &str,
        reason: Option<&str>,
    ) -> BotResult<BotWorkerRunRecord> {
        let normalized_reset_at = normalize_rfc3339_utc(reset_at, "reset_at")?;
        let worker = self.get_worker(worker_run_id).await?;
        if worker.status.is_terminal() {
            return Err(BotError::InvalidInput(format!(
                "cannot pause worker `{}` in terminal status `{}`",
                worker.id,
                worker.status.as_str()
            )));
        }

        let trimmed_reason = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let phase = format_usage_limit_phase(&normalized_reset_at, trimmed_reason.as_deref());

        let updated = BotWorkerRunDb::update_status(
            &self.pool,
            &worker.id,
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::UsageLimitPaused,
                progress_phase: Some(Some(phase)),
                error_message: Some(trimmed_reason),
                ..Default::default()
            },
        )
        .await?;

        self.emit_worker_updated(&updated);

        let sibling_workers = BotWorkerRunDb::list_by_item(&self.pool, &worker.item_id).await?;
        let has_active_sibling = sibling_workers.iter().any(|candidate| {
            candidate.id != worker.id
                && matches!(
                    candidate.status,
                    BotWorkerStatus::Running | BotWorkerStatus::Preparing
                )
        });

        let reset_at_clone = normalized_reset_at.clone();
        self.update_parent_item_with_retry(&worker.item_id, move |item| {
            let earliest_wait = match item.waiting_until.as_deref() {
                Some(existing_ts) if existing_ts < reset_at_clone.as_str() => {
                    existing_ts.to_string()
                }
                _ => reset_at_clone.clone(),
            };
            let next_status = if item.status == BotItemStatus::NeedsYou || has_active_sibling {
                None
            } else {
                Some(BotItemStatus::Waiting)
            };
            Some(UpdateBotItemRequest {
                item_id: item.id.clone(),
                expected_version: item.version,
                title: None,
                summary: None,
                status: next_status,
                priority: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: Some(Some(earliest_wait)),
                waiting_event_topic: Some(Some(USAGE_LIMIT_EVENT_TOPIC.to_string())),
            })
        })
        .await?;

        Ok(updated)
    }

    /// Finds all `usage_limit_paused` workers whose `reset_at <= now` and resumes them cleanly,
    /// transitioning their parent `BotItem` back to `working` once no paused workers remain.
    pub async fn resume_due_usage_limit_workers(
        &self,
        now: DateTime<Utc>,
    ) -> BotResult<Vec<BotWorkerRunRecord>> {
        let now_iso = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut candidate_item_ids = BTreeSet::new();

        for item in BotItemDb::list_due_waiting(&self.pool, &now_iso).await? {
            candidate_item_ids.insert(item.id);
        }

        let paused_item_ids: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT item_id FROM bot_worker_runs WHERE status = 'usage_limit_paused'",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|err| BotError::Database(db::models::bot_v2::BotV2DbError::Sqlx(err)))?;
        for item_id in paused_item_ids {
            candidate_item_ids.insert(item_id);
        }

        let mut resumed_workers = Vec::new();

        for item_id in candidate_item_ids {
            let Some(item) = BotItemDb::get_by_id(&self.pool, &item_id).await? else {
                continue;
            };
            let item_fallback_reset = item
                .waiting_until
                .as_deref()
                .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                .map(|dt| dt.with_timezone(&Utc));

            let workers = BotWorkerRunDb::list_by_item(&self.pool, &item_id).await?;
            let mut resumed_for_item = 0usize;
            let mut earliest_future_reset: Option<DateTime<Utc>> = None;

            for worker in workers
                .into_iter()
                .filter(|w| w.status == BotWorkerStatus::UsageLimitPaused)
            {
                let worker_reset_at = worker
                    .progress_phase
                    .as_deref()
                    .and_then(parse_usage_limit_reset_at)
                    .or(item_fallback_reset);

                let is_due = match worker_reset_at {
                    Some(ts) => ts <= now,
                    None => false,
                };

                if !is_due {
                    if let Some(ts) = worker_reset_at {
                        earliest_future_reset = Some(match earliest_future_reset {
                            Some(current) => current.min(ts),
                            None => ts,
                        });
                    }
                    continue;
                }

                if let Some(ref conv_id) = worker.conversation_id
                    && let Err(err) = self
                        .adapter
                        .resume_conversation(
                            conv_id,
                            worker.target_environment_id.as_deref(),
                            "Usage limit window reset; resume task execution.",
                        )
                        .await
                {
                    tracing::warn!(
                        worker_run_id = %worker.id,
                        error = %err,
                        "failed to resume due usage-limit worker; keeping paused for retry"
                    );
                    if let Some(ts) = worker_reset_at {
                        earliest_future_reset = Some(match earliest_future_reset {
                            Some(current) => current.min(ts),
                            None => ts,
                        });
                    }
                    continue;
                }

                let updated = BotWorkerRunDb::update_status(
                    &self.pool,
                    &worker.id,
                    UpdateBotWorkerRunRow {
                        status: BotWorkerStatus::Running,
                        progress_phase: Some(Some("resumed_after_usage_limit".into())),
                        error_message: Some(None),
                        ..Default::default()
                    },
                )
                .await?;

                self.emit_worker_updated(&updated);
                resumed_workers.push(updated);
                resumed_for_item += 1;
            }

            if resumed_for_item > 0 {
                let next_wait_iso =
                    earliest_future_reset.map(|ts| ts.to_rfc3339_opts(SecondsFormat::Millis, true));
                self.update_parent_item_with_retry(&item_id, move |current_item| {
                    if current_item.status != BotItemStatus::Waiting {
                        return None;
                    }
                    match &next_wait_iso {
                        Some(ts) => Some(UpdateBotItemRequest {
                            item_id: current_item.id.clone(),
                            expected_version: current_item.version,
                            title: None,
                            summary: None,
                            status: None,
                            priority: None,
                            needs_you_reason: None,
                            needs_you_payload: None,
                            waiting_until: Some(Some(ts.clone())),
                            waiting_event_topic: None,
                        }),
                        None => Some(UpdateBotItemRequest {
                            item_id: current_item.id.clone(),
                            expected_version: current_item.version,
                            title: None,
                            summary: None,
                            status: Some(BotItemStatus::Working),
                            priority: None,
                            needs_you_reason: None,
                            needs_you_payload: None,
                            waiting_until: None,
                            waiting_event_topic: None,
                        }),
                    }
                })
                .await?;
            }
        }

        Ok(resumed_workers)
    }

    /// Records terminal completion (`completed` or `failed`) for a Worker and emits
    /// [`BotHostEvent::BotWorkerUpdated`].
    pub async fn handle_worker_completion(
        &self,
        worker_run_id: &str,
        succeeded: bool,
        summary_or_err: Option<&str>,
    ) -> BotResult<BotWorkerRunRecord> {
        let worker = self.get_worker(worker_run_id).await?;
        if worker.status.is_terminal() {
            if (succeeded && worker.status == BotWorkerStatus::Completed)
                || (!succeeded && worker.status == BotWorkerStatus::Failed)
            {
                return Ok(worker);
            }
            return Err(BotError::InvalidInput(format!(
                "worker `{}` is already in terminal status `{}`",
                worker.id,
                worker.status.as_str()
            )));
        }

        let cleaned = summary_or_err
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let patch = if succeeded {
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Completed,
                progress_phase: Some(Some("completed".into())),
                result_summary: Some(cleaned),
                error_message: Some(None),
                ..Default::default()
            }
        } else {
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Failed,
                progress_phase: Some(Some("failed".into())),
                error_message: Some(cleaned.or_else(|| Some("worker execution failed".into()))),
                ..Default::default()
            }
        };

        let updated = BotWorkerRunDb::update_status(&self.pool, &worker.id, patch).await?;
        self.emit_worker_updated(&updated);
        Ok(updated)
    }

    async fn dispatch_single_internal(
        &self,
        request: DispatchWorkerRequest,
    ) -> SingleDispatchOutcome {
        let validated = match self.validate_dispatch_request(&request).await {
            Ok(v) => v,
            Err(err) => return SingleDispatchOutcome::Rejected(err),
        };

        let worker_run_id = format!("wrk_{}", Uuid::new_v4().simple());
        let preparing = match BotWorkerRunDb::insert(
            &self.pool,
            NewBotWorkerRunRow {
                id: worker_run_id.clone(),
                item_id: request.item_id.clone(),
                bot_id: request.bot_id.clone(),
                delegation_run_id: None,
                conversation_id: None,
                role_label: request.role_label.clone(),
                target_environment_id: request.target_environment_id.clone(),
                target_project_id: request.target_project_id.clone(),
                worktree_strategy: request.worktree_strategy,
                worktree_path: request.worktree_path.clone(),
                git_branch: request.git_branch.clone(),
                agent_id: validated.agent_id.clone(),
                model_id: validated.model_id.clone(),
                status: BotWorkerStatus::Preparing,
                progress_phase: Some("preparing".into()),
            },
        )
        .await
        {
            Ok(record) => record,
            Err(err) => return SingleDispatchOutcome::Rejected(BotError::from(err)),
        };

        self.emit_worker_updated(&preparing);

        let connector_grants = request.connector_grants;
        if let Err(err) =
            persist_worker_connector_grants(&self.pool, &worker_run_id, &connector_grants).await
        {
            tracing::warn!(
                worker_run_id = %worker_run_id,
                error = %err,
                "failed to persist worker connector_grants metadata"
            );
        }

        let spec = WorkerLaunchSpec {
            worker_run_id: worker_run_id.clone(),
            bot_id: request.bot_id.clone(),
            item_id: request.item_id.clone(),
            prompt: request.prompt.clone(),
            role_label: request.role_label.clone(),
            target_environment_id: request.target_environment_id.clone(),
            target_project_id: request.target_project_id.clone(),
            worktree_strategy: request.worktree_strategy,
            worktree_path: request.worktree_path.clone(),
            git_branch: request.git_branch.clone(),
            agent_id: validated.agent_id,
            model_id: validated.model_id,
            completion_wake: request.completion_wake,
            connector_grants,
        };

        let handle = match self.adapter.launch_worker(spec).await {
            Ok(handle) => handle,
            Err(launch_err) => {
                let failed = match BotWorkerRunDb::update_status(
                    &self.pool,
                    &worker_run_id,
                    UpdateBotWorkerRunRow {
                        status: BotWorkerStatus::Failed,
                        progress_phase: Some(Some("launch_failed".into())),
                        error_message: Some(Some(launch_err.to_string())),
                        ..Default::default()
                    },
                )
                .await
                {
                    Ok(record) => {
                        self.emit_worker_updated(&record);
                        record
                    }
                    Err(db_err) => {
                        tracing::error!(
                            worker_run_id = %worker_run_id,
                            error = %db_err,
                            "failed to persist launch_failed state for bot worker"
                        );
                        preparing
                    }
                };
                return SingleDispatchOutcome::LaunchFailed(failed, launch_err);
            }
        };

        let running = match BotWorkerRunDb::update_status(
            &self.pool,
            &worker_run_id,
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Running,
                delegation_run_id: Some(handle.delegation_run_id.clone()),
                conversation_id: Some(Some(handle.conversation_id.clone())),
                worktree_path: handle.worktree_path.clone().map(Some),
                git_branch: handle.git_branch.clone().map(Some),
                progress_phase: Some(Some("running".into())),
                ..Default::default()
            },
        )
        .await
        {
            Ok(record) => record,
            Err(err) => {
                tracing::error!(
                    worker_run_id = %worker_run_id,
                    conversation_id = %handle.conversation_id,
                    error = %err,
                    "failed to persist Running state after worker launch; cancelling launched worker to avoid zombie execution"
                );
                if let Err(cancel_err) = self
                    .adapter
                    .cancel_execution(
                        Some(&handle.conversation_id),
                        handle.delegation_run_id.as_deref(),
                        request.target_environment_id.as_deref(),
                        Some("failed to persist worker running status"),
                    )
                    .await
                {
                    tracing::error!(
                        worker_run_id = %worker_run_id,
                        conversation_id = %handle.conversation_id,
                        error = %cancel_err,
                        "failed to cancel zombie worker after Running status persistence error"
                    );
                }
                return SingleDispatchOutcome::Rejected(BotError::from(err));
            }
        };

        if let Err(err) = self
            .update_parent_item_with_retry(&request.item_id, |item| {
                if item.status == BotItemStatus::Working {
                    return None;
                }
                Some(UpdateBotItemRequest {
                    item_id: item.id.clone(),
                    expected_version: item.version,
                    title: None,
                    summary: None,
                    status: Some(BotItemStatus::Working),
                    priority: None,
                    needs_you_reason: None,
                    needs_you_payload: None,
                    waiting_until: None,
                    waiting_event_topic: None,
                })
            })
            .await
        {
            tracing::warn!(
                item_id = %request.item_id,
                worker_run_id = %running.id,
                error = %err,
                "failed to transition parent bot_item to working after worker launch"
            );
        }

        self.emit_worker_updated(&running);
        SingleDispatchOutcome::Running(running)
    }

    async fn validate_dispatch_request(
        &self,
        request: &DispatchWorkerRequest,
    ) -> BotResult<ValidatedDispatchTarget> {
        if request.bot_id.trim().is_empty() {
            return Err(BotError::InvalidInput("bot_id cannot be empty".into()));
        }
        if request.item_id.trim().is_empty() {
            return Err(BotError::InvalidInput("item_id cannot be empty".into()));
        }
        if request.prompt.trim().is_empty() {
            return Err(BotError::InvalidInput("prompt cannot be empty".into()));
        }
        if request.worktree_strategy == BotWorktreeStrategy::ExistingWorktree
            && request
                .worktree_path
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(BotError::InvalidInput(
                "existing_worktree strategy requires a non-empty worktree_path".into(),
            ));
        }

        let bot = BotDb::get_by_id(&self.pool, &request.bot_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("bot `{}`", request.bot_id)))?;

        let item = BotItemDb::get_by_id(&self.pool, &request.item_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("bot_item `{}`", request.item_id)))?;

        if item.bot_id != request.bot_id {
            return Err(BotError::InvalidInput(format!(
                "bot_item `{}` belongs to bot `{}`, not `{}`",
                request.item_id, item.bot_id, request.bot_id
            )));
        }

        if item.status == BotItemStatus::Dismissed {
            return Err(BotError::InvalidInput(format!(
                "cannot dispatch worker for dismissed bot_item `{}`",
                request.item_id
            )));
        }

        let agent_id = request
            .agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                bot.default_agent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .ok_or_else(|| {
                BotError::InvalidInput(format!(
                    "agent_id is required because bot `{}` has no default_agent_id",
                    bot.id
                ))
            })?;

        let model_id = request
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(bot.default_model);

        Ok(ValidatedDispatchTarget { agent_id, model_id })
    }

    async fn update_parent_item_with_retry<F>(
        &self,
        item_id: &str,
        mut build_update: F,
    ) -> BotResult<Option<BotItemRecord>>
    where
        F: FnMut(&BotItemRecord) -> Option<UpdateBotItemRequest>,
    {
        for attempt in 0..OPTIMISTIC_RETRY_ATTEMPTS {
            let item = self.item_service.get_item(item_id).await?;
            let Some(request) = build_update(&item) else {
                return Ok(Some(item));
            };
            match self.item_service.update_item(request).await {
                Ok(updated) => return Ok(Some(updated)),
                Err(BotError::OptimisticLockConflict { .. })
                    if attempt + 1 < OPTIMISTIC_RETRY_ATTEMPTS =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
        Ok(None)
    }

    fn emit_worker_updated(&self, worker: &BotWorkerRunRecord) {
        let _ = self.event_tx.send(BotHostEvent::BotWorkerUpdated {
            bot_id: worker.bot_id.clone(),
            item_id: worker.item_id.clone(),
            worker_run_id: worker.id.clone(),
            status: worker.status,
            progress_phase: worker.progress_phase.clone(),
        });
    }
}

struct ValidatedDispatchTarget {
    agent_id: String,
    model_id: Option<String>,
}

enum SingleDispatchOutcome {
    Running(BotWorkerRunRecord),
    LaunchFailed(BotWorkerRunRecord, BotError),
    Rejected(BotError),
}

fn format_usage_limit_phase(normalized_reset_at: &str, reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("{USAGE_LIMIT_PHASE_PREFIX}{normalized_reset_at}: {reason}"),
        None => format!("{USAGE_LIMIT_PHASE_PREFIX}{normalized_reset_at}"),
    }
}

fn parse_usage_limit_reset_at(phase: &str) -> Option<DateTime<Utc>> {
    let rest = phase.strip_prefix(USAGE_LIMIT_PHASE_PREFIX)?;
    // RFC3339 timestamps contain colons, so split only on ": " reason delimiter or whitespace.
    let ts_candidate = rest
        .split_once(": ")
        .map(|(head, _)| head)
        .unwrap_or(rest)
        .split_whitespace()
        .next()?;
    DateTime::parse_from_rfc3339(ts_candidate)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

#[async_trait]
impl BotWorkerOrchestrator for DefaultBotWorkerOrchestrator {
    async fn dispatch_worker(
        &self,
        request: DispatchWorkerRequest,
    ) -> BotResult<BotWorkerRunRecord> {
        match self.dispatch_single_internal(request).await {
            SingleDispatchOutcome::Running(worker) => Ok(worker),
            SingleDispatchOutcome::LaunchFailed(_, err) | SingleDispatchOutcome::Rejected(err) => {
                Err(err)
            }
        }
    }

    async fn dispatch_worker_batch(
        &self,
        requests: Vec<DispatchWorkerRequest>,
    ) -> BotResult<Vec<BotWorkerRunRecord>> {
        if requests.is_empty() {
            return Err(BotError::InvalidInput(
                "dispatch_worker_batch requires at least one request".into(),
            ));
        }

        let indexed = self.dispatch_batch_internal(requests).await;
        let mut persisted = Vec::with_capacity(indexed.len());
        let mut first_rejection: Option<BotError> = None;

        for (index, outcome) in indexed {
            match outcome {
                SingleDispatchOutcome::Running(worker)
                | SingleDispatchOutcome::LaunchFailed(worker, _) => {
                    persisted.push(worker);
                }
                SingleDispatchOutcome::Rejected(err) => {
                    tracing::warn!(
                        index,
                        error = %err,
                        "worker batch item failed pre-validation; isolating failure"
                    );
                    if first_rejection.is_none() {
                        first_rejection = Some(err);
                    }
                }
            }
        }

        if persisted.is_empty()
            && let Some(err) = first_rejection
        {
            return Err(err);
        }

        Ok(persisted)
    }

    async fn inspect_worker(&self, worker_run_id: &str) -> BotResult<WorkerInspectionSnapshot> {
        let worker = self.get_worker(worker_run_id).await?;
        let (recent_turn_summaries, pending_question) = match worker.conversation_id.as_deref() {
            Some(conv_id) => {
                self.adapter
                    .inspect_conversation(conv_id, worker.target_environment_id.as_deref())
                    .await?
            }
            None => (Vec::new(), None),
        };

        Ok(WorkerInspectionSnapshot {
            worker,
            recent_turn_summaries,
            pending_question,
        })
    }

    async fn list_item_workers(&self, item_id: &str) -> BotResult<Vec<BotWorkerRunRecord>> {
        if item_id.trim().is_empty() {
            return Err(BotError::InvalidInput("item_id cannot be empty".into()));
        }
        Ok(BotWorkerRunDb::list_by_item(&self.pool, item_id).await?)
    }

    async fn steer_worker(
        &self,
        worker_run_id: &str,
        instruction: &str,
    ) -> BotResult<BotWorkerRunRecord> {
        let trimmed = instruction.trim();
        if trimmed.is_empty() {
            return Err(BotError::InvalidInput(
                "steer instruction cannot be empty".into(),
            ));
        }

        let worker = self.get_worker(worker_run_id).await?;
        if worker.status.is_terminal() {
            return Err(BotError::InvalidInput(format!(
                "cannot steer worker `{}` in terminal status `{}`",
                worker.id,
                worker.status.as_str()
            )));
        }

        let conv_id = worker.conversation_id.as_deref().ok_or_else(|| {
            BotError::InvalidInput(format!(
                "worker `{}` has no active conversation to steer",
                worker.id
            ))
        })?;

        self.adapter
            .steer_conversation(conv_id, worker.target_environment_id.as_deref(), trimmed)
            .await?;

        let next_status = match worker.status {
            BotWorkerStatus::WaitingForInput | BotWorkerStatus::UsageLimitPaused => {
                BotWorkerStatus::Running
            }
            other => other,
        };

        let updated = BotWorkerRunDb::update_status(
            &self.pool,
            &worker.id,
            UpdateBotWorkerRunRow {
                status: next_status,
                progress_phase: Some(Some("steered".into())),
                ..Default::default()
            },
        )
        .await?;

        self.emit_worker_updated(&updated);
        Ok(updated)
    }

    async fn respond_worker(
        &self,
        worker_run_id: &str,
        response: serde_json::Value,
    ) -> BotResult<BotWorkerRunRecord> {
        let worker = self.get_worker(worker_run_id).await?;
        if worker.status.is_terminal() {
            return Err(BotError::InvalidInput(format!(
                "cannot respond to worker `{}` in terminal status `{}`",
                worker.id,
                worker.status.as_str()
            )));
        }

        let conv_id = worker.conversation_id.as_deref().ok_or_else(|| {
            BotError::InvalidInput(format!(
                "worker `{}` has no active conversation to respond to",
                worker.id
            ))
        })?;

        let outcome = self
            .adapter
            .respond_pending_request(
                conv_id,
                worker.target_environment_id.as_deref(),
                response.clone(),
            )
            .await?;

        match outcome {
            WorkerRespondOutcome::Resolved => {
                let updated = BotWorkerRunDb::update_status(
                    &self.pool,
                    &worker.id,
                    UpdateBotWorkerRunRow {
                        status: BotWorkerStatus::Running,
                        progress_phase: Some(Some("resumed_after_response".into())),
                        ..Default::default()
                    },
                )
                .await?;
                self.emit_worker_updated(&updated);
                Ok(updated)
            }
            WorkerRespondOutcome::EscalateToHuman { reason, payload } => {
                let escalation_reason = if reason.trim().is_empty() {
                    "Worker action requires human approval".to_string()
                } else {
                    reason.trim().to_string()
                };

                let updated = BotWorkerRunDb::update_status(
                    &self.pool,
                    &worker.id,
                    UpdateBotWorkerRunRow {
                        status: BotWorkerStatus::WaitingForInput,
                        progress_phase: Some(Some(format!("escalated: {escalation_reason}"))),
                        ..Default::default()
                    },
                )
                .await?;
                self.emit_worker_updated(&updated);

                let structured_payload = json!({
                    "kind": "worker_escalation",
                    "workerRunId": updated.id,
                    "conversationId": conv_id,
                    "targetEnvironmentId": updated.target_environment_id,
                    "roleLabel": updated.role_label,
                    "agentId": updated.agent_id,
                    "reason": escalation_reason,
                    "details": payload,
                    "attemptedResponse": response,
                });

                let reason_clone = escalation_reason.clone();
                let payload_clone = structured_payload.clone();
                self.update_parent_item_with_retry(&worker.item_id, move |item| {
                    Some(UpdateBotItemRequest {
                        item_id: item.id.clone(),
                        expected_version: item.version,
                        title: None,
                        summary: None,
                        status: Some(BotItemStatus::NeedsYou),
                        priority: None,
                        needs_you_reason: Some(Some(reason_clone.clone())),
                        needs_you_payload: Some(Some(payload_clone.clone())),
                        waiting_until: None,
                        waiting_event_topic: None,
                    })
                })
                .await?;

                Ok(updated)
            }
        }
    }

    async fn cancel_worker(
        &self,
        worker_run_id: &str,
        reason: Option<&str>,
    ) -> BotResult<BotWorkerRunRecord> {
        let worker = self.get_worker(worker_run_id).await?;
        if worker.status == BotWorkerStatus::Cancelled {
            return Ok(worker);
        }
        if worker.status.is_terminal() {
            return Err(BotError::InvalidInput(format!(
                "cannot cancel worker `{}` in terminal status `{}`",
                worker.id,
                worker.status.as_str()
            )));
        }

        let trimmed_reason = reason.map(str::trim).filter(|s| !s.is_empty());

        self.adapter
            .cancel_execution(
                worker.conversation_id.as_deref(),
                worker.delegation_run_id.as_deref(),
                worker.target_environment_id.as_deref(),
                trimmed_reason,
            )
            .await?;

        let updated = BotWorkerRunDb::update_status(
            &self.pool,
            &worker.id,
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Cancelled,
                progress_phase: Some(Some("cancelled".into())),
                error_message: Some(trimmed_reason.map(str::to_string)),
                ..Default::default()
            },
        )
        .await?;

        self.emit_worker_updated(&updated);
        Ok(updated)
    }

    async fn hand_over_worker(&self, worker_run_id: &str) -> BotResult<WorkerHandOverResult> {
        let worker = self.get_worker(worker_run_id).await?;
        if worker.status == BotWorkerStatus::HandedOver {
            return Err(BotError::InvalidInput(format!(
                "worker `{}` has already been handed over",
                worker.id
            )));
        }
        if worker.status == BotWorkerStatus::Cancelled {
            return Err(BotError::InvalidInput(format!(
                "cannot hand over cancelled worker `{}`",
                worker.id
            )));
        }

        let conv_id = worker.conversation_id.as_deref().ok_or_else(|| {
            BotError::InvalidInput(format!(
                "worker `{}` has no active conversation to hand over",
                worker.id
            ))
        })?;

        let promoted_conversation_id = self
            .adapter
            .promote_to_user_thread(conv_id, worker.worktree_path.as_deref())
            .await?;

        let updated = BotWorkerRunDb::mark_handed_over(&self.pool, &worker.id).await?;
        self.emit_worker_updated(&updated);

        let worktree_path = updated.worktree_path.clone();
        Ok(WorkerHandOverResult {
            worker: updated,
            promoted_conversation_id,
            worktree_path,
        })
    }

    async fn workspace_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
        let mut snapshot = self.adapter.query_topology().await?;
        if snapshot.generated_at.is_empty() {
            snapshot.generated_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        }
        Ok(snapshot)
    }
}

const WORKER_CONNECTOR_GRANTS_TABLE_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS bot_worker_connector_grants (
    worker_run_id TEXT PRIMARY KEY NOT NULL,
    grants_json TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec'))
);
"#;

/// Persists the explicit connector binding IDs granted to a Worker run so session
/// restoration from SQLite never loses per-worker connector grants across restarts.
pub async fn persist_worker_connector_grants(
    pool: &SqlitePool,
    worker_run_id: &str,
    grants: &[String],
) -> BotResult<()> {
    let normalized: Vec<String> = grants
        .iter()
        .map(|g| g.trim())
        .filter(|g| !g.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    sqlx::query(WORKER_CONNECTOR_GRANTS_TABLE_DDL)
        .execute(pool)
        .await
        .map_err(|err| BotError::Database(db::models::bot_v2::BotV2DbError::Sqlx(err)))?;
    let grants_json = serde_json::to_string(&normalized)?;
    sqlx::query(
        r#"
        INSERT INTO bot_worker_connector_grants (worker_run_id, grants_json, updated_at)
        VALUES (?1, ?2, datetime('now', 'subsec'))
        ON CONFLICT(worker_run_id) DO UPDATE SET
            grants_json = excluded.grants_json,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(worker_run_id)
    .bind(grants_json)
    .execute(pool)
    .await
    .map_err(|err| BotError::Database(db::models::bot_v2::BotV2DbError::Sqlx(err)))?;
    Ok(())
}

/// Loads persisted connector binding IDs for a Worker run from SQLite.
///
/// Returns an empty list if no grants were recorded or the auxiliary table does not yet exist.
pub async fn load_worker_connector_grants(
    pool: &SqlitePool,
    worker_run_id: &str,
) -> BotResult<Vec<String>> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'bot_worker_connector_grants' LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .map_err(|err| BotError::Database(db::models::bot_v2::BotV2DbError::Sqlx(err)))?;
    if exists.is_none() {
        return Ok(Vec::new());
    }

    let raw: Option<String> = sqlx::query_scalar(
        "SELECT grants_json FROM bot_worker_connector_grants WHERE worker_run_id = ?1 LIMIT 1",
    )
    .bind(worker_run_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| BotError::Database(db::models::bot_v2::BotV2DbError::Sqlx(err)))?;

    match raw {
        Some(json_str) => Ok(serde_json::from_str::<Vec<String>>(&json_str)?),
        None => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod batch_parallel_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use api_types::bot_v2::{
        BotItemPriority, BotItemSourceKind, BotStatus, BotWorkerCompletionWake,
        CreateBotItemRequest,
    };
    use db::models::bot_v2::{BotDb, NewBotRow, ensure_bot_v2_schema};

    use super::*;
    use crate::items::runtime_adapter::WorkerLaunchHandle;

    struct SlowLaunchAdapter {
        delay: Duration,
        in_flight: AtomicUsize,
        peak_in_flight: AtomicUsize,
    }

    #[async_trait]
    impl WorkerExecutionAdapter for SlowLaunchAdapter {
        async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
            let current = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
            self.peak_in_flight.fetch_max(current, Ordering::AcqRel);
            tokio::time::sleep(self.delay).await;
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            Ok(WorkerLaunchHandle {
                conversation_id: format!("conv-{}", spec.role_label.unwrap_or_default()),
                delegation_run_id: None,
                worktree_path: None,
                git_branch: None,
            })
        }

        async fn inspect_conversation(
            &self,
            _conversation_id: &str,
            _target_environment_id: Option<&str>,
        ) -> BotResult<(Vec<String>, Option<serde_json::Value>)> {
            Ok((Vec::new(), None))
        }

        async fn steer_conversation(
            &self,
            _conversation_id: &str,
            _target_environment_id: Option<&str>,
            _instruction: &str,
        ) -> BotResult<()> {
            Ok(())
        }

        async fn respond_pending_request(
            &self,
            _conversation_id: &str,
            _target_environment_id: Option<&str>,
            _response: serde_json::Value,
        ) -> BotResult<WorkerRespondOutcome> {
            Ok(WorkerRespondOutcome::Resolved)
        }

        async fn cancel_execution(
            &self,
            _conversation_id: Option<&str>,
            _delegation_run_id: Option<&str>,
            _target_environment_id: Option<&str>,
            _reason: Option<&str>,
        ) -> BotResult<()> {
            Ok(())
        }

        async fn promote_to_user_thread(
            &self,
            conversation_id: &str,
            _worktree_path: Option<&str>,
        ) -> BotResult<String> {
            Ok(conversation_id.to_string())
        }

        async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
            Ok(WorkspaceTopologySnapshot {
                hosts: Vec::new(),
                projects: Vec::new(),
                agents: Vec::new(),
                generated_at: Utc::now().to_rfc3339(),
            })
        }
    }

    #[tokio::test]
    async fn dispatch_worker_batch_runs_concurrently_and_preserves_order() {
        use std::str::FromStr;
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("in-memory sqlite");
        ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");
        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-par".into(),
                slug: "bot-par".into(),
                name: "Parallel Bot".into(),
                home_path: "/tmp/bot-par".into(),
                default_agent_id: Some("claude_code".into()),
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");

        let adapter = Arc::new(SlowLaunchAdapter {
            delay: Duration::from_millis(80),
            in_flight: AtomicUsize::new(0),
            peak_in_flight: AtomicUsize::new(0),
        });
        let (event_tx, _rx) = broadcast::channel(64);
        let orchestrator = DefaultBotWorkerOrchestrator::with_event_sender(
            pool.clone(),
            adapter.clone(),
            event_tx,
        );

        let item = orchestrator
            .item_service()
            .create_item(CreateBotItemRequest {
                bot_id: "bot-par".into(),
                group_id: None,
                parent_item_id: None,
                title: "Parallel batch item".into(),
                summary: "Dispatch 4 workers concurrently".into(),
                status: BotItemStatus::Open,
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

        let requests: Vec<DispatchWorkerRequest> = (0..4)
            .map(|idx| DispatchWorkerRequest {
                bot_id: "bot-par".into(),
                item_id: item.id.clone(),
                prompt: format!("Run task {idx}"),
                role_label: Some(format!("worker-{idx}")),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::Scratch,
                worktree_path: None,
                git_branch: None,
                agent_id: Some("claude_code".into()),
                model_id: None,
                completion_wake: BotWorkerCompletionWake::Always,
                connector_grants: Vec::new(),
            })
            .collect();

        let started = Instant::now();
        let workers = orchestrator
            .dispatch_worker_batch(requests)
            .await
            .expect("parallel batch dispatch");
        let elapsed = started.elapsed();

        assert_eq!(workers.len(), 4);
        for (idx, worker) in workers.iter().enumerate() {
            assert_eq!(worker.status, BotWorkerStatus::Running);
            assert_eq!(worker.role_label.as_deref(), Some(format!("worker-{idx}").as_str()));
            assert_eq!(
                worker.conversation_id.as_deref(),
                Some(format!("conv-worker-{idx}").as_str())
            );
        }
        assert!(
            adapter.peak_in_flight.load(Ordering::Acquire) >= 2,
            "expected concurrent launches, peak_in_flight={}",
            adapter.peak_in_flight.load(Ordering::Acquire)
        );
        assert!(
            elapsed < Duration::from_millis(280),
            "4x 80ms concurrent launches should finish well under serial 320ms, took {elapsed:?}"
        );

        let updated_item = orchestrator
            .item_service()
            .get_item(&item.id)
            .await
            .expect("get updated item");
        assert_eq!(updated_item.status, BotItemStatus::Working);
    }

    struct PanickingLaunchAdapter {
        panic_role_prefix: String,
    }

    #[async_trait]
    impl WorkerExecutionAdapter for PanickingLaunchAdapter {
        async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
            let role = spec.role_label.unwrap_or_default();
            if role.starts_with(&self.panic_role_prefix) {
                panic!("simulated worker launch panic for {role}");
            }
            Ok(WorkerLaunchHandle {
                conversation_id: format!("conv-{role}"),
                delegation_run_id: None,
                worktree_path: None,
                git_branch: None,
            })
        }

        async fn inspect_conversation(
            &self,
            _conversation_id: &str,
            _target_environment_id: Option<&str>,
        ) -> BotResult<(Vec<String>, Option<serde_json::Value>)> {
            Ok((Vec::new(), None))
        }

        async fn steer_conversation(
            &self,
            _conversation_id: &str,
            _target_environment_id: Option<&str>,
            _instruction: &str,
        ) -> BotResult<()> {
            Ok(())
        }

        async fn respond_pending_request(
            &self,
            _conversation_id: &str,
            _target_environment_id: Option<&str>,
            _response: serde_json::Value,
        ) -> BotResult<WorkerRespondOutcome> {
            Ok(WorkerRespondOutcome::Resolved)
        }

        async fn cancel_execution(
            &self,
            _conversation_id: Option<&str>,
            _delegation_run_id: Option<&str>,
            _target_environment_id: Option<&str>,
            _reason: Option<&str>,
        ) -> BotResult<()> {
            Ok(())
        }

        async fn promote_to_user_thread(
            &self,
            conversation_id: &str,
            _worktree_path: Option<&str>,
        ) -> BotResult<String> {
            Ok(conversation_id.to_string())
        }

        async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
            Ok(WorkspaceTopologySnapshot {
                hosts: Vec::new(),
                projects: Vec::new(),
                agents: Vec::new(),
                generated_at: Utc::now().to_rfc3339(),
            })
        }
    }

    #[tokio::test]
    async fn dispatch_worker_batch_preserves_indices_and_surfaces_error_on_task_panic() {
        use std::str::FromStr;
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("in-memory sqlite");
        ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");
        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-panic".into(),
                slug: "bot-panic".into(),
                name: "Panic Test Bot".into(),
                home_path: "/tmp/bot-panic".into(),
                default_agent_id: Some("claude_code".into()),
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");

        let adapter = Arc::new(PanickingLaunchAdapter {
            panic_role_prefix: "panic-".into(),
        });
        let (event_tx, _rx) = broadcast::channel(64);
        let orchestrator = DefaultBotWorkerOrchestrator::with_event_sender(
            pool.clone(),
            adapter,
            event_tx,
        );

        let item = orchestrator
            .item_service()
            .create_item(CreateBotItemRequest {
                bot_id: "bot-panic".into(),
                group_id: None,
                parent_item_id: None,
                title: "Panic batch item".into(),
                summary: "Verify panic handling preserves indices and surfaces errors".into(),
                status: BotItemStatus::Open,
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

        let make_req = |role: &str| DispatchWorkerRequest {
            bot_id: "bot-panic".into(),
            item_id: item.id.clone(),
            prompt: format!("Run {role}"),
            role_label: Some(role.into()),
            target_environment_id: None,
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::Scratch,
            worktree_path: None,
            git_branch: None,
            agent_id: Some("claude_code".into()),
            model_id: None,
            completion_wake: BotWorkerCompletionWake::Always,
            connector_grants: Vec::new(),
        };

        // 1. Middle task panics: detailed outcomes must preserve length 3 and exact indices.
        let detailed = orchestrator
            .dispatch_worker_batch_detailed(vec![
                make_req("ok-0"),
                make_req("panic-1"),
                make_req("ok-2"),
            ])
            .await
            .expect("detailed batch dispatch");
        assert_eq!(detailed.len(), 3);
        match &detailed[0] {
            WorkerBatchDispatchOutcome::Persisted { worker } => {
                assert_eq!(worker.role_label.as_deref(), Some("ok-0"));
            }
            other => panic!("expected index 0 Persisted, got {other:?}"),
        }
        match &detailed[1] {
            WorkerBatchDispatchOutcome::Rejected { index, error } => {
                assert_eq!(*index, 1, "panicked task must keep original index 1");
                assert!(
                    error.contains("panicked"),
                    "expected panic message, got: {error}"
                );
            }
            other => panic!("expected index 1 Rejected, got {other:?}"),
        }
        match &detailed[2] {
            WorkerBatchDispatchOutcome::Persisted { worker } => {
                assert_eq!(worker.role_label.as_deref(), Some("ok-2"));
            }
            other => panic!("expected index 2 Persisted without index shift, got {other:?}"),
        }

        // 2. All tasks panic: `dispatch_worker_batch` must return Err, never Ok(vec![]).
        let all_panic_err = orchestrator
            .dispatch_worker_batch(vec![make_req("panic-a"), make_req("panic-b")])
            .await
            .expect_err("all-panicked batch must return Err instead of Ok(vec![])");
        match all_panic_err {
            BotError::Internal(err) => {
                let msg = err.to_string();
                assert!(
                    msg.contains("panicked"),
                    "expected panic detail in BotError::Internal, got: {msg}"
                );
            }
            other => panic!("expected BotError::Internal, got {other:?}"),
        }
    }
}
