//! Durable projection of agent-runtime events into the conversation event log.
//!
//! Both desktop and headless hosts consume the same `AgentRuntime` protocol. This
//! recorder keeps persistence independent of either Tauri or an HTTP transport;
//! adapters can observe the resulting conversation log through their normal
//! snapshot/replay seam.

mod coalescer;
mod mapping;
#[cfg(test)]
mod tests_coalescer;
#[cfg(test)]
mod tests_recorder;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use agents::{
    AgentConnectionStatus, AgentEvent, AgentEventEnvelope,
    conversation::{ConversationEvent, ConversationEventEnvelope},
};
use chrono::Utc;
use db::models::{
    conversation::{ConversationAgentBindingRecord, DbConversationSummary},
    conversation_event::{CURRENT_EVENT_VERSION, ConversationEventRecord},
    conversation_turn::ConversationTurnRecord,
};
use deployment::Deployment;
use sqlx::SqlitePool;
use tokio::{sync::mpsc, task::JoinHandle};
use uuid::Uuid;

pub(crate) use self::mapping::space_turn_conclusion_text;
use self::{
    coalescer::{StreamingThrottleCoalescer, is_coalesceable_conversation_event},
    mapping::{
        MappedConversationEventRecord, attach_cached_plan_usage, bind_prompt_turn,
        binds_only_to_in_flight_turn, conversation_event_idempotency_key, conversation_event_kind,
        conversation_event_source, in_flight_active_turn_id, is_terminal_conversation_event,
        is_turn_scoped_content, is_unpersisted_conversation_event, map_agent_event,
        persist_session_linked_external_id, request_activity_turn_id, resolve_agent_event_turn_id,
        should_publish_unpersisted_diagnostic,
    },
};
use crate::{
    BatchConversationEvent, ConversationContext, ConversationEventAppender,
    ConversationEventPublisher, ConversationProjector, ConversationServiceError,
    ConversationSessionService,
    commit_reminder::{is_complete_ai_reply, start_commit_reminder_if_needed},
    prepare_checkpoint_file_changes,
};

/// Transport-neutral recorder used by all application hosts.
pub struct ConversationAgentEventRecorder {
    pool: SqlitePool,
    read_pool: SqlitePool,
    deployment: Option<Arc<dyn Deployment>>,
    conversation_context: Option<ConversationContext>,
    event_publisher: Option<Arc<dyn ConversationEventPublisher>>,
    coalescer: StreamingThrottleCoalescer,
    active_turn_cache: HashMap<Uuid, Option<Uuid>>,
    cached_turn_epoch: u64,
    active_binding_cache: HashMap<Uuid, Option<ConversationAgentBindingRecord>>,
    cached_binding_epoch: u64,
    pending_step_text: HashMap<Uuid, String>,
    turn_had_tool_call: HashSet<Uuid>,
    last_available_commands_digest: HashMap<Uuid, [u8; 32]>,
    #[cfg(test)]
    turn_db_lookups: usize,
}

/// Events committed by one recorder operation plus completion effects claimed by
/// the conversation core. Host adapters may react to this result, but never map or
/// append the runtime event themselves.
#[derive(Debug, Default)]
pub struct RecordedConversationBatch {
    pub events: Vec<ConversationEventEnvelope>,
    pub completions: Vec<RecordedConversationCompletion>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedConversationCompletion {
    pub conversation_id: Uuid,
    pub turn_id: Uuid,
    pub origin: String,
}

enum PendingBatchEntry {
    CheckpointFileChange {
        event: Arc<ConversationEvent>,
        batch_event: BatchConversationEvent,
    },
    Mapped {
        mapped: Box<MappedConversationEventRecord>,
        event: Arc<ConversationEvent>,
        batch_event: BatchConversationEvent,
    },
}

impl PendingBatchEntry {
    fn batch_event(&self) -> &BatchConversationEvent {
        match self {
            Self::CheckpointFileChange { batch_event, .. } | Self::Mapped { batch_event, .. } => {
                batch_event
            }
        }
    }

    fn emit_kind(&self) -> &str {
        match self {
            Self::CheckpointFileChange { .. } => "file_change",
            Self::Mapped { mapped, .. } => &mapped.event_kind,
        }
    }

    fn typed_event_arc(&self) -> &Arc<ConversationEvent> {
        match self {
            Self::CheckpointFileChange { event, .. } | Self::Mapped { event, .. } => event,
        }
    }
}

impl ConversationAgentEventRecorder {
    pub fn new(pool: SqlitePool, deployment: Arc<dyn Deployment>) -> Self {
        let read_pool = deployment.db().reader().as_pool().clone();
        Self {
            pool,
            read_pool,
            deployment: Some(deployment),
            conversation_context: None,
            event_publisher: None,
            coalescer: StreamingThrottleCoalescer::new(),
            active_turn_cache: HashMap::new(),
            cached_turn_epoch: db::models::conversation::active_turn_mutation_epoch(),
            active_binding_cache: HashMap::new(),
            cached_binding_epoch: db::models::conversation::active_binding_mutation_epoch(),
            pending_step_text: HashMap::new(),
            turn_had_tool_call: HashSet::new(),
            last_available_commands_digest: HashMap::new(),
            #[cfg(test)]
            turn_db_lookups: 0,
        }
    }

    pub fn with_context(context: ConversationContext) -> Self {
        Self {
            pool: context.deployment.db().pool.clone(),
            read_pool: context.deployment.db().reader().as_pool().clone(),
            deployment: Some(context.deployment.clone()),
            event_publisher: Some(context.event_publisher.clone()),
            conversation_context: Some(context),
            coalescer: StreamingThrottleCoalescer::new(),
            active_turn_cache: HashMap::new(),
            cached_turn_epoch: db::models::conversation::active_turn_mutation_epoch(),
            active_binding_cache: HashMap::new(),
            cached_binding_epoch: db::models::conversation::active_binding_mutation_epoch(),
            pending_step_text: HashMap::new(),
            turn_had_tool_call: HashSet::new(),
            last_available_commands_digest: HashMap::new(),
            #[cfg(test)]
            turn_db_lookups: 0,
        }
    }

    /// Adaptive idle deadline for buffered streaming deltas (`IDLE_FLUSH_CEILING = 800ms`).
    pub fn next_idle_deadline(&self) -> Option<tokio::time::Instant> {
        self.coalescer.next_idle_deadline()
    }

    /// Flush only conversations whose throttle/idle deadline has elapsed.
    pub async fn flush_due(
        &mut self,
    ) -> Result<RecordedConversationBatch, RuntimeEventRecordError> {
        let records = self.coalescer.flush_due(tokio::time::Instant::now());
        self.append_records(records).await
    }

    /// Persist one runtime envelope immediately, flushing any buffered deltas ahead of it.
    pub async fn record(
        &mut self,
        envelope: &AgentEventEnvelope,
    ) -> Result<RecordedConversationBatch, RuntimeEventRecordError> {
        let mut records = self.coalescer.flush_all();
        if let Some(record) = self.map_record(envelope).await? {
            records.push(record);
        }
        self.append_records(records).await
    }

    /// Throttle and coalesce streaming chunks (400ms Markdown block boundary / 800ms idle /
    /// 64 KiB cap / strict non-delta barrier) and batch-commit every ready record.
    pub async fn record_buffered(
        &mut self,
        envelope: &AgentEventEnvelope,
    ) -> Result<RecordedConversationBatch, RuntimeEventRecordError> {
        let Some(record) = self.map_record(envelope).await? else {
            return Ok(RecordedConversationBatch::default());
        };
        let records = self.coalescer.push(record);
        self.append_records(records).await
    }

    /// Force-persist all buffered streaming tails (used on cancel, EOF, and shutdown).
    pub async fn flush_buffered(
        &mut self,
    ) -> Result<RecordedConversationBatch, RuntimeEventRecordError> {
        let records = self.coalescer.flush_all();
        self.append_records(records).await
    }

    /// Force-persist buffered streaming tails for one conversation.
    pub async fn flush_conversation(
        &mut self,
        conversation_id: Uuid,
    ) -> Result<RecordedConversationBatch, RuntimeEventRecordError> {
        let records = self.coalescer.flush_conversation(conversation_id);
        self.append_records(records).await
    }

    async fn is_duplicate_available_commands(
        &mut self,
        conversation_id: Uuid,
        normalized_json: &str,
    ) -> Result<bool, sqlx::Error> {
        use sha2::{Digest, Sha256};

        let (capped, _) = db::models::conversation_event::cap_stored_event_payloads(
            "available_commands_updated",
            normalized_json,
            None,
        );
        let digest: [u8; 32] = Sha256::digest(capped.as_bytes()).into();
        if self.last_available_commands_digest.get(&conversation_id) == Some(&digest) {
            return Ok(true);
        }

        if let Some(latest) = ConversationEventRecord::latest_of_kind(
            &self.read_pool,
            conversation_id,
            "available_commands_updated",
        )
        .await?
        {
            let handoff_seq = ConversationEventRecord::latest_agent_handoff_sequence(
                &self.read_pool,
                conversation_id,
            )
            .await?;
            if latest.sequence > handoff_seq {
                let latest_digest: [u8; 32] =
                    Sha256::digest(latest.normalized_json.as_bytes()).into();
                if latest_digest == digest {
                    self.remember_available_commands_digest(conversation_id, digest);
                    return Ok(true);
                }
            }
        }

        self.remember_available_commands_digest(conversation_id, digest);
        Ok(false)
    }

    fn remember_available_commands_digest(&mut self, conversation_id: Uuid, digest: [u8; 32]) {
        if self.last_available_commands_digest.len() >= 512
            && !self
                .last_available_commands_digest
                .contains_key(&conversation_id)
        {
            self.last_available_commands_digest.clear();
        }
        self.last_available_commands_digest
            .insert(conversation_id, digest);
    }

    async fn active_binding_cached(
        &mut self,
        conversation_id: Uuid,
    ) -> Result<Option<ConversationAgentBindingRecord>, sqlx::Error> {
        let current_epoch = db::models::conversation::active_binding_mutation_epoch();
        if current_epoch != self.cached_binding_epoch {
            self.active_binding_cache.clear();
            self.cached_binding_epoch = current_epoch;
        }
        if let Some(cached) = self.active_binding_cache.get(&conversation_id) {
            return Ok(cached.clone());
        }
        let fetched = ConversationAgentBindingRecord::active_for_conversation(
            &self.read_pool,
            conversation_id,
        )
        .await?;
        if self.active_binding_cache.len() >= 512 {
            self.active_binding_cache.clear();
        }
        self.active_binding_cache
            .insert(conversation_id, fetched.clone());
        Ok(fetched)
    }

    async fn map_record(
        &mut self,
        envelope: &AgentEventEnvelope,
    ) -> Result<Option<MappedConversationEventRecord>, RuntimeEventRecordError> {
        let Some(session_id) = envelope.session_id else {
            return Ok(None);
        };
        let conversation_id = session_id.0;
        if let AgentEvent::SessionInvalidated { reason } = &envelope.event {
            ConversationAgentBindingRecord::invalidate_connection(
                &self.pool,
                conversation_id,
                &envelope.connection_id.to_string(),
                reason,
            )
            .await?;
            self.active_binding_cache.remove(&conversation_id);
            return Ok(None);
        }
        if agents::transcript_target::is_retired(envelope.connection_id) {
            return Ok(None);
        }
        let active_binding = self.active_binding_cached(conversation_id).await?;
        let connection = envelope.connection_id.to_string();
        if let Some(context) = &self.conversation_context
            && matches!(envelope.event, AgentEvent::SessionLinked { .. })
            && active_binding
                .as_ref()
                .and_then(|b| b.connection_id.as_deref())
                != Some(connection.as_str())
            && context.agent_runtime.live_connection_id(session_id).await
                != Some(envelope.connection_id)
        {
            return Ok(None);
        }
        if active_binding
            .as_ref()
            .and_then(|b| b.connection_id.as_deref())
            .is_some_and(|id| id != connection)
        {
            let is_current_runtime = if let Some(context) = &self.conversation_context {
                context.agent_runtime.live_connection_id(session_id).await
                    == Some(envelope.connection_id)
            } else {
                false
            };
            if !is_current_runtime {
                tracing::debug!(%conversation_id, %connection, "dropped retired binding event");
                return Ok(None);
            }
        }
        let mut binding_id = active_binding.as_ref().map(|b| b.id);
        if active_binding.as_ref().is_some_and(|b| !b.resume_allowed) {
            let is_current_runtime = if let Some(context) = &self.conversation_context {
                context.agent_runtime.live_connection_id(session_id).await
                    == Some(envelope.connection_id)
            } else {
                false
            };
            if !is_current_runtime {
                return Ok(None);
            }
        }
        if let AgentEvent::PromptAccepted { prompt_id } = &envelope.event {
            crate::handoff::accept(
                &self.pool,
                conversation_id,
                &connection,
                &prompt_id.to_string(),
            )
            .await?;
            return Ok(None);
        }
        let turn_id = self.event_turn_id(conversation_id, &envelope.event).await?;
        if turn_id.is_none()
            && (is_turn_scoped_content(&envelope.event)
                || matches!(envelope.event, AgentEvent::RequestActivity { .. }))
        {
            tracing::debug!(
                %conversation_id,
                event = %conversation_event_source(&envelope.event),
                "dropped agent turn content that has no in-flight turn"
            );
            return Ok(None);
        }
        if let AgentEvent::ConfigOptionRejected {
            config_id,
            actual_value,
            ..
        } = &envelope.event
        {
            let trimmed = actual_value.trim();
            if !trimmed.is_empty() {
                if config_id == "mode" {
                    if let Err(error) =
                        ConversationAgentBindingRecord::update_session_controls_selection(
                            &self.pool,
                            conversation_id,
                            Some(trimmed),
                            None,
                        )
                        .await
                    {
                        tracing::warn!(
                            %conversation_id,
                            %error,
                            "failed to sync binding mode after ConfigOptionRejected"
                        );
                    }
                } else if let Ok(config_json) =
                    serde_json::to_string(&serde_json::json!({ config_id: trimmed }))
                    && let Err(error) =
                        ConversationAgentBindingRecord::update_session_controls_selection(
                            &self.pool,
                            conversation_id,
                            None,
                            Some(&config_json),
                        )
                        .await
                {
                    tracing::warn!(
                        %conversation_id,
                        %error,
                        "failed to sync binding config after ConfigOptionRejected"
                    );
                }
            }
        }
        if let AgentEvent::SessionModes {
            current: Some(current_mode),
            ..
        } = &envelope.event
            && let Err(error) = ConversationAgentBindingRecord::backfill_initial_mode(
                &self.pool,
                conversation_id,
                current_mode,
            )
            .await
        {
            tracing::warn!(
                %conversation_id,
                %error,
                "failed to backfill initial session mode on conversation binding"
            );
        }
        let Some(mut event) = map_agent_event(envelope, turn_id) else {
            return Ok(None);
        };
        if let ConversationEvent::AgentBindingLoadFailed { reason } = &event
            && matches!(
                reason,
                agents::conversation::SessionLoadFailureReason::ResourceNotFound
                    | agents::conversation::SessionLoadFailureReason::SessionUnavailable
            )
            && !crate::service::binding::conversation_has_recorded_turns(
                &self.pool,
                conversation_id,
            )
            .await?
        {
            tracing::debug!(
                %conversation_id,
                code = reason.code(),
                "skipping AgentBindingLoadFailed notice for unprompted 0-turn conversation"
            );
            return Ok(None);
        }
        attach_cached_plan_usage(&self.read_pool, conversation_id, &mut event).await;

        if let AgentEvent::SessionLinked {
            acp_session_id,
            agent_id,
            ..
        } = &envelope.event
        {
            if agents::is_placeholder_acp_session_id(acp_session_id) {
                tracing::error!(
                    %conversation_id,
                    acp_session_id,
                    "refusing to persist a placeholder ACP session id via SessionLinked"
                );
            } else {
                let binding = ConversationAgentBindingRecord::link_native_session(
                    &self.pool,
                    conversation_id,
                    agent_id,
                    "",
                    acp_session_id,
                    &connection,
                )
                .await?;
                binding_id = Some(binding.id);
                persist_session_linked_external_id(
                    &self.pool,
                    conversation_id,
                    acp_session_id,
                    agent_id,
                )
                .await?;
                self.last_available_commands_digest.remove(&conversation_id);
            }
        }

        if let AgentEvent::SessionInfoUpdated { patch } = &envelope.event
            && let Some(title) = crate::session_info::agent_session_title_from_patch(patch)
        {
            DbConversationSummary::backfill_title(&self.pool, conversation_id, &title).await?;
        }

        let source = conversation_event_source(&envelope.event);
        let event_kind = conversation_event_kind(&event);
        if is_terminal_conversation_event(&event) {
            self.active_turn_cache.remove(&conversation_id);
        }
        let raw_json = if is_unpersisted_conversation_event(&event)
            || is_coalesceable_conversation_event(&event)
            || matches!(
                envelope.event,
                AgentEvent::ConnectionStatusChanged { .. }
                    | AgentEvent::RequestActivity { .. }
                    | AgentEvent::AvailableCommands { .. }
            ) {
            None
        } else {
            Some(serde_json::to_string(&envelope.event)?)
        };
        let connection_id = envelope.connection_id.to_string();
        let idempotency_key = conversation_event_idempotency_key(
            conversation_id,
            envelope.connection_id,
            envelope.sequence,
            &event,
        );
        let complete_reply = matches!(
            &envelope.event,
            AgentEvent::PromptFinished { finished }
                if is_complete_ai_reply(finished.stop_reason.as_deref())
        );

        Ok(Some(MappedConversationEventRecord {
            conversation_id,
            turn_id,
            binding_id,
            connection_id,
            prompt_id: match &envelope.event {
                AgentEvent::RequestActivity { prompt_id, .. } => Some(prompt_id.to_string()),
                AgentEvent::PromptStarted { snapshot } => Some(snapshot.id.to_string()),
                AgentEvent::PromptFinished { finished } => Some(finished.prompt_id.to_string()),
                _ => None,
            },
            source,
            event_kind,
            event,
            raw_json,
            idempotency_key,
            first_agent_sequence: envelope.sequence,
            last_agent_sequence: envelope.sequence,
            complete_reply,
        }))
    }

    async fn append_records(
        &mut self,
        records: Vec<MappedConversationEventRecord>,
    ) -> Result<RecordedConversationBatch, RuntimeEventRecordError> {
        let mut batch = RecordedConversationBatch::default();
        if records.is_empty() {
            return Ok(batch);
        }

        let mut streaming_updated_conversations = std::collections::BTreeSet::new();
        let mut entries: Vec<PendingBatchEntry> = Vec::with_capacity(records.len());

        // Phase 1 (outside `BEGIN IMMEDIATE`): serialize, emit pure transient hints, and
        // pre-compute git checkpoint diffs on ReadPool + filesystem before taking any write lock.
        for mapped in records {
            if self.observe_space_mid_turn(&mapped) {
                streaming_updated_conversations.insert(mapped.conversation_id);
            }
            if matches!(
                mapped.event,
                ConversationEvent::RawDiagnosticRecorded { .. }
            ) {
                let should_publish = match &mapped.event {
                    ConversationEvent::RawDiagnosticRecorded { label, payload } => {
                        tracing::debug!(
                            conversation_id = %mapped.conversation_id,
                            label = %label,
                            "skipping SQLite persistence for raw_diagnostic_recorded"
                        );
                        should_publish_unpersisted_diagnostic(label, payload.as_ref())
                    }
                    _ => false,
                };
                if should_publish && let Some(publisher) = &self.event_publisher {
                    let normalized_json = serde_json::to_string(&mapped.event)?;
                    let record = ephemeral_record(&mapped, &normalized_json);
                    let typed = crate::TypedLiveEvent::new(record, Arc::new(mapped.event));
                    publisher.publish_unpersisted_typed(&typed).await;
                }
                continue;
            }
            let normalized_json = serde_json::to_string(&mapped.event)?;
            if is_unpersisted_conversation_event(&mapped.event) {
                if let Some(publisher) = &self.event_publisher {
                    let record = ephemeral_record(&mapped, &normalized_json);
                    let typed = crate::TypedLiveEvent::new(record, Arc::new(mapped.event));
                    publisher.publish_unpersisted_typed(&typed).await;
                }
                continue;
            }
            if matches!(
                mapped.event,
                ConversationEvent::AvailableCommandsUpdated { .. }
            ) && self
                .is_duplicate_available_commands(mapped.conversation_id, &normalized_json)
                .await?
            {
                tracing::debug!(
                    conversation_id = %mapped.conversation_id,
                    "skipping duplicate consecutive available_commands_updated"
                );
                continue;
            }

            let terminal = is_terminal_conversation_event(&mapped.event);
            let mut checkpoint_update = None;
            if terminal
                && let Some(turn_id) = mapped.turn_id
                && let Some(deployment) = self.deployment.as_deref()
                && let Some(prepared) =
                    prepare_checkpoint_file_changes(deployment, mapped.conversation_id, turn_id)
                        .await?
            {
                match prepared.event {
                    Some((file_ev, mut file_batch_ev)) => {
                        let event = file_batch_ev
                            .parsed_event
                            .clone()
                            .unwrap_or_else(|| Arc::new(file_ev));
                        file_batch_ev.parsed_event = Some(Arc::clone(&event));
                        entries.push(PendingBatchEntry::CheckpointFileChange {
                            event,
                            batch_event: file_batch_ev,
                        });
                    }
                    None => {
                        checkpoint_update = Some(prepared.metadata);
                    }
                }
            }

            let event_arc = Arc::new(mapped.event.clone());
            let batch_event = batch_event_from_mapped(
                &mapped,
                normalized_json,
                mapped.turn_id,
                checkpoint_update,
                Some(Arc::clone(&event_arc)),
            );
            entries.push(PendingBatchEntry::Mapped {
                mapped: Box::new(mapped),
                event: event_arc,
                batch_event,
            });
        }

        // Phase 2: Single micro-batch `BEGIN IMMEDIATE` write transaction + SAVEPOINT isolation.
        if !entries.is_empty() {
            let batch_inputs: Vec<BatchConversationEvent> = entries
                .iter()
                .map(|entry| entry.batch_event().clone())
                .collect();
            let outcome =
                ConversationEventAppender::append_batch(&self.pool, &batch_inputs).await?;

            let mut committed_pairs: Vec<(usize, ConversationEventRecord)> = outcome
                .committed
                .into_iter()
                .filter(|c| !c.duplicate)
                .map(|c| (c.index, c.record))
                .collect();

            let mut fk_retry_indices: Vec<usize> = Vec::new();
            let mut fk_retry_inputs: Vec<BatchConversationEvent> = Vec::new();
            for (failed_idx, error) in outcome.failed {
                if !is_foreign_key_constraint(&error) {
                    return Err(error.into());
                }
                let src = entries[failed_idx].batch_event();
                if src.turn_id.is_some() {
                    let mut retry = src.clone();
                    retry.id = Uuid::new_v4();
                    retry.turn_id = None;
                    retry.checkpoint_update = None;
                    fk_retry_indices.push(failed_idx);
                    fk_retry_inputs.push(retry);
                } else {
                    tracing::debug!(
                        conversation_id = %src.conversation_id,
                        %error,
                        "skipped conversation event that could not be persisted"
                    );
                }
            }

            if !fk_retry_inputs.is_empty() {
                let retry_outcome =
                    ConversationEventAppender::append_batch(&self.pool, &fk_retry_inputs).await?;
                for committed in retry_outcome.committed {
                    if !committed.duplicate {
                        committed_pairs.push((fk_retry_indices[committed.index], committed.record));
                    }
                }
                for (retry_idx, error) in retry_outcome.failed {
                    if !is_foreign_key_constraint(&error) {
                        return Err(error.into());
                    }
                    let orig_idx = fk_retry_indices[retry_idx];
                    let src = entries[orig_idx].batch_event();
                    tracing::debug!(
                        conversation_id = %src.conversation_id,
                        %error,
                        "skipped conversation event that could not be persisted after turnless retry"
                    );
                }
            }

            committed_pairs.sort_by_key(|(_, rec)| rec.sequence);

            // Phase 3 (post-`COMMIT`): plugin runtime event notifications, single batched live
            // row-op publish, and async collaboration/completion side effects.
            let mut typed_events: Vec<crate::TypedLiveEvent> =
                Vec::with_capacity(committed_pairs.len());
            for (entry_idx, record) in &committed_pairs {
                let entry = &entries[*entry_idx];
                let event_arc = if record.normalized_json == entry.batch_event().normalized_json {
                    Arc::clone(entry.typed_event_arc())
                } else {
                    serde_json::from_str::<ConversationEvent>(&record.normalized_json)
                        .map(Arc::new)
                        .unwrap_or_else(|_| Arc::clone(entry.typed_event_arc()))
                };
                let durable = ConversationEventEnvelope {
                    id: record.id,
                    conversation_id: record.conversation_id,
                    turn_id: record.turn_id,
                    sequence: record.sequence,
                    source: record.source.clone(),
                    event: (*event_arc).clone(),
                    created_at: record.created_at,
                };
                crate::service::emit_runtime_event(&durable, entry.emit_kind());
                batch.events.push(durable);
                typed_events.push(crate::TypedLiveEvent::new(record.clone(), event_arc));
            }

            if let Some(publisher) = &self.event_publisher
                && !typed_events.is_empty()
            {
                publisher.publish_typed_batch(&typed_events).await;
            }

            for (entry_idx, _record) in committed_pairs {
                let PendingBatchEntry::Mapped { mapped, .. } = &entries[entry_idx] else {
                    continue;
                };
                self.run_post_commit_side_effects(
                    mapped,
                    &mut streaming_updated_conversations,
                    &mut batch,
                )
                .await?;
            }
        }

        if !streaming_updated_conversations.is_empty() {
            let read_pool = self.read_pool.clone();
            let delivery_ctx = self.delivery_context();
            tokio::spawn(async move {
                for conversation_id in streaming_updated_conversations {
                    crate::collaboration::notify_space_turn_streaming(
                        &read_pool,
                        conversation_id,
                        &delivery_ctx,
                    )
                    .await;
                }
            });
        }
        Ok(batch)
    }
}

mod post_commit;
pub use post_commit::*;
