//! Unified conversation live-event pipeline shared across desktop and headless transports.
//! Owns per-conversation serialization locks, [`ConversationRowProjectors`] LRU cache,
//! typed `Arc<ConversationEvent>` folding, session-control extraction, and workbench notifications.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use agents::conversation::{
    ConversationEvent, ConversationPromptSuggestion, ConversationRowOp, ConversationRowOpBatch,
    ConversationSessionGoal, ConversationSessionModes,
};
use db::models::{conversation_event::ConversationEventRecord, session::Session};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::projection::{
    CachedRowProjector, ConversationRowProjectors, IncrementalRowProjector,
    evict_least_recently_used_projectors, extend_coalesced_row_ops,
    fetch_hydrated_turns_for_projector,
};

/// Emitted when a workbench-affecting event lands (turn queued / started / completed / …).
/// The frontend uses this to refresh the session list without refetching every conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSessionsChanged {
    pub workspace_id: Uuid,
    pub conversation_id: Uuid,
}

/// Emitted when a session is reassigned to a different workspace/worktree
/// (whether initiated manually in the UI or by an Agent via MCP).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionWorkspaceSwitched {
    pub session_id: Uuid,
    pub project_id: Uuid,
    pub from_workspace_id: Uuid,
    pub to_workspace_id: Uuid,
    pub task_id: Option<Uuid>,
    pub branch: Option<String>,
    pub use_worktree: bool,
    pub working_dir: Option<String>,
}

/// A persisted or unpersisted conversation event paired with its pre-parsed typed
/// [`ConversationEvent`] so the in-process live pipeline folds and extracts control state
/// without redundant `serde_json` round-trips.
#[derive(Debug, Clone)]
pub struct TypedLiveEvent {
    pub record: ConversationEventRecord,
    pub event: Arc<ConversationEvent>,
}

impl TypedLiveEvent {
    pub fn new(record: ConversationEventRecord, event: Arc<ConversationEvent>) -> Self {
        Self { record, event }
    }

    /// Parse `record.normalized_json` once into a typed carrier.
    pub fn from_record(record: ConversationEventRecord) -> Option<Self> {
        let event = serde_json::from_str::<ConversationEvent>(&record.normalized_json).ok()?;
        Some(Self {
            record,
            event: Arc::new(event),
        })
    }
}

/// Transport adapter. The pipeline computes the batch; the sink broadcasts it.
///
/// Implementations must be cheap to call (non-blocking) — the pipeline runs inside
/// the per-conversation lock, so any blocking here serialises unrelated conversations.
pub trait ConversationEventSink: Send + Sync + 'static {
    /// Emit a row-op batch to listeners of a specific conversation.
    fn emit_conversation_batch(&self, conversation_id: Uuid, batch: &ConversationRowOpBatch);

    /// Emit a row-op batch to the global conversation-events channel (all conversations).
    /// Only called when the batch contains non-append-text ops or session-control state.
    fn emit_global_batch(&self, batch: &ConversationRowOpBatch);

    /// Notify listeners that a session's workbench state changed.
    fn emit_workspaces_sessions_changed(&self, payload: WorkspaceSessionsChanged);

    /// Notify listeners that a session switched to a different workspace/worktree.
    fn emit_session_workspace_switched(&self, _payload: SessionWorkspaceSwitched) {}
}

/// The unified conversation live pipeline. Both Tauri desktop and headless server
/// construct one of these with their transport-specific sink.
pub struct ConversationLivePipeline {
    pool: SqlitePool,
    projectors: ConversationRowProjectors,
    coalescer: crate::live_coalescer::LiveRowOpCoalescer,
    conversation_locks: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
}

impl ConversationLivePipeline {
    /// Create a new pipeline.
    ///
    /// - `pool`: SQLite connection pool for reading events
    /// - `projectors`: Shared LRU cache of incremental row projectors
    /// - `sink`: Transport adapter for broadcasting batches
    pub fn new(
        pool: SqlitePool,
        projectors: ConversationRowProjectors,
        sink: Arc<dyn ConversationEventSink>,
    ) -> Self {
        Self {
            pool,
            projectors,
            coalescer: crate::live_coalescer::LiveRowOpCoalescer::new(sink),
            conversation_locks: Mutex::new(HashMap::new()),
        }
    }

    /// Flush any buffered streaming row ops for `conversation_id` immediately.
    pub fn flush_conversation(&self, conversation_id: Uuid) {
        self.coalescer.flush_conversation(conversation_id);
    }

    /// Broadcast that a session switched workspaces/worktrees, along with
    /// invalidations for both source and target workspace session lists.
    pub fn publish_session_workspace_switched(&self, payload: SessionWorkspaceSwitched) {
        let from_ws = payload.from_workspace_id;
        let to_ws = payload.to_workspace_id;
        let session_id = payload.session_id;
        self.coalescer.emit_session_workspace_switched(payload);
        for workspace_id in [from_ws, to_ws] {
            self.coalescer
                .emit_workspaces_sessions_changed(WorkspaceSessionsChanged {
                    workspace_id,
                    conversation_id: session_id,
                });
        }
    }

    /// Emit a `reset: true` barrier batch after truncation/edit/rollback so live clients
    /// re-open the authoritative timeline window cleanly.
    pub async fn publish_reset(&self, conversation_id: Uuid, last_sequence: i64) {
        let conv_lock = self.conversation_lock(conversation_id);
        let _conv_guard = conv_lock.lock().await;
        self.projectors.lock().await.remove(&conversation_id);
        let batch = ConversationRowOpBatch {
            conversation_id,
            last_sequence,
            previous_sequence: None,
            live_sequence: None,
            reset: true,
            ops: Vec::new(),
            session_modes: None,
            session_config_options: None,
            available_commands: None,
            session_goal: None,
            async_tasks: None,
            prompt_suggestion: None,
        };
        self.coalescer
            .submit(conversation_id, batch, true, true, false);
    }

    /// Acquire the per-conversation serialisation lock. Creates one on first access.
    fn conversation_lock(&self, conversation_id: Uuid) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self
            .conversation_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.entry(conversation_id)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// Drop locks for conversations no longer in the projector cache, unless
    /// another task holds a reference (strong_count > 1 means someone is waiting).
    fn prune_conversation_locks(&self, active: &HashMap<Uuid, CachedRowProjector>) {
        let mut map = self
            .conversation_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.retain(|id, lock| active.contains_key(id) || Arc::strong_count(lock) > 1);
    }

    async fn ensure_projector_turns_hydrated(
        &self,
        conversation_id: Uuid,
        records: &[ConversationEventRecord],
    ) {
        let missing_info = {
            let map = self.projectors.lock().await;
            map.get(&conversation_id).and_then(|entry| {
                let missing = entry.projector.missing_turns_for_records(records);
                if missing.is_empty() {
                    None
                } else {
                    Some((
                        entry.projector.complete_antigravity_reads(),
                        entry.projector.denied_tool_calls().clone(),
                        missing,
                    ))
                }
            })
        };
        let Some((complete_antigravity_reads, denied_tool_calls, missing)) = missing_info else {
            return;
        };
        match fetch_hydrated_turns_for_projector(
            &self.pool,
            conversation_id,
            complete_antigravity_reads,
            &denied_tool_calls,
            &missing,
        )
        .await
        {
            Ok(hydrated) => {
                let mut map = self.projectors.lock().await;
                if let Some(entry) = map.get_mut(&conversation_id) {
                    entry.projector.insert_hydrated_turns(hydrated);
                }
            }
            Err(error) => {
                tracing::warn!(%conversation_id, %error, "row-op emit: turn hydration failed");
            }
        }
    }

    /// Publish committed events as frontend row operations in durable sequence order.
    ///
    /// This is the single realtime path to the frontend: the frontend consumes
    /// `ConversationRowOpBatch` and never folds raw events. It feeds the conversation's
    /// cached incremental projector so ops are produced in O(1) amortized (no per-frame
    /// re-projection). `after_sequence` seeds a missing projector. Once active, the
    /// database cursor — not the fold sequence — decides which durable rows are new.
    /// Transcript deltas advance the fold without moving that cursor. Best-effort — a
    /// dropped batch is healed by reloading the transcript window.
    pub async fn publish(&self, record: &ConversationEventRecord) {
        let conversation_id = record.conversation_id;
        let conv_lock = self.conversation_lock(conversation_id);
        let _conv_guard = conv_lock.lock().await;

        let after_sequence = record.sequence.saturating_sub(1);
        let (mut publish_after, mut has_projector, mut pin_guard) = {
            let mut map = self.projectors.lock().await;
            match map.get_mut(&conversation_id) {
                Some(entry) => {
                    entry.sync_if_rebuilt(conversation_id);
                    let guard = entry.pin();
                    (entry.db_cursor, true, Some(guard))
                }
                None => (after_sequence, false, None),
            }
        };

        let mut new_records = match ConversationEventRecord::events_since_for_projection(
            &self.pool,
            conversation_id,
            publish_after,
            2000,
        )
        .await
        {
            Ok(records) => records,
            Err(error) => {
                tracing::warn!(%conversation_id, %error, "row-op emit: reading events failed");
                return;
            }
        };

        // Handle the reset case: if the client's cursor is behind the projector's
        // and there are no new events, the projector may have been invalidated
        // (e.g., truncation). Drop it and re-read from the client's position.
        if new_records.is_empty()
            && has_projector
            && after_sequence < publish_after
            && let Ok(max_seq) =
                ConversationEventRecord::max_sequence(&self.pool, conversation_id).await
            && max_seq < publish_after
        {
            pin_guard = None;
            self.projectors.lock().await.remove(&conversation_id);
            publish_after = after_sequence;
            has_projector = false;
            new_records = match ConversationEventRecord::events_since_for_projection(
                &self.pool,
                conversation_id,
                publish_after,
                2000,
            )
            .await
            {
                Ok(records) => records,
                Err(error) => {
                    tracing::warn!(%conversation_id, %error, "row-op emit: reading events failed");
                    return;
                }
            };
        }

        // If still nothing, the event was already covered by the projector.
        if new_records.is_empty() && record.sequence > publish_after {
            // Edge case: the record is newer than our cursor but events_since
            // returned nothing (transaction not yet visible). Include it directly.
            new_records.push(record.clone());
        }
        if new_records.is_empty() {
            return;
        }

        // Fold and emit records using typed `Arc<ConversationEvent>` where available.
        self.fold_and_emit_locked(
            conversation_id,
            publish_after,
            has_projector,
            pin_guard,
            &new_records,
            None,
        )
        .await;
    }

    /// Publish one already-parsed [`TypedLiveEvent`] without re-deserializing JSON.
    pub async fn publish_typed(&self, item: &TypedLiveEvent) {
        self.publish_typed_batch(std::slice::from_ref(item)).await;
    }

    /// Publish pre-parsed [`TypedLiveEvent`]s grouped by conversation with zero JSON round-trips.
    pub async fn publish_typed_batch(&self, items: &[TypedLiveEvent]) {
        if items.is_empty() {
            return;
        }
        let mut order: Vec<Uuid> = Vec::new();
        let mut by_conv: HashMap<Uuid, Vec<&TypedLiveEvent>> = HashMap::new();
        for item in items {
            let cid = item.record.conversation_id;
            by_conv
                .entry(cid)
                .or_insert_with(|| {
                    order.push(cid);
                    Vec::new()
                })
                .push(item);
        }
        for cid in order {
            if let Some(mut conv_items) = by_conv.remove(&cid) {
                conv_items.sort_by_key(|item| item.record.sequence);
                let records: Vec<&ConversationEventRecord> =
                    conv_items.iter().map(|item| &item.record).collect();
                let typed: HashMap<i64, Arc<ConversationEvent>> = conv_items
                    .iter()
                    .map(|item| (item.record.sequence, Arc::clone(&item.event)))
                    .collect();
                self.publish_conversation_batch_inner(cid, &records, Some(&typed))
                    .await;
            }
        }
    }

    /// Publish newly committed events directly in memory, grouped by conversation.
    pub async fn publish_batch(&self, records: &[ConversationEventRecord]) {
        if records.is_empty() {
            return;
        }
        let mut order: Vec<Uuid> = Vec::new();
        let mut by_conv: HashMap<Uuid, Vec<&ConversationEventRecord>> = HashMap::new();
        for record in records {
            let cid = record.conversation_id;
            by_conv
                .entry(cid)
                .or_insert_with(|| {
                    order.push(cid);
                    Vec::new()
                })
                .push(record);
        }
        for cid in order {
            if let Some(mut conv_records) = by_conv.remove(&cid) {
                conv_records.sort_by_key(|r| r.sequence);
                self.publish_conversation_batch_inner(cid, &conv_records, None)
                    .await;
            }
        }
    }

    async fn publish_conversation_batch_inner(
        &self,
        conversation_id: Uuid,
        conv_records: &[&ConversationEventRecord],
        typed_events: Option<&HashMap<i64, Arc<ConversationEvent>>>,
    ) {
        if conv_records.is_empty() {
            return;
        }
        let conv_lock = self.conversation_lock(conversation_id);
        let _conv_guard = conv_lock.lock().await;

        let first_seq = conv_records[0].sequence;
        let last_seq = conv_records[conv_records.len() - 1].sequence;
        let before_first = first_seq.saturating_sub(1);

        let (mut publish_after, mut has_projector, mut pin_guard) = {
            let mut map = self.projectors.lock().await;
            match map.get_mut(&conversation_id) {
                Some(entry) => {
                    entry.sync_if_rebuilt(conversation_id);
                    let guard = entry.pin();
                    (entry.db_cursor, true, Some(guard))
                }
                None => (before_first, false, None),
            }
        };

        // Reset cached projector if the conversation was truncated behind `db_cursor`.
        if has_projector
            && last_seq <= publish_after
            && let Ok(max_seq) =
                ConversationEventRecord::max_sequence(&self.pool, conversation_id).await
            && max_seq < publish_after
        {
            pin_guard = None;
            self.projectors.lock().await.remove(&conversation_id);
            publish_after = before_first;
            has_projector = false;
        }

        let mut new_records: Vec<ConversationEventRecord> = Vec::with_capacity(conv_records.len());
        if publish_after < before_first {
            match ConversationEventRecord::events_since_for_projection(
                &self.pool,
                conversation_id,
                publish_after,
                2000,
            )
            .await
            {
                Ok(gap_records) => {
                    for gap in gap_records {
                        if gap.sequence < first_seq {
                            publish_after = gap.sequence;
                            new_records.push(gap);
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        %conversation_id,
                        %error,
                        "row-op batch emit: reading gap events failed"
                    );
                    return;
                }
            }
        }

        let mut prev_seq = publish_after;
        for &rec in conv_records {
            if rec.sequence <= prev_seq {
                continue;
            }
            if rec.sequence > prev_seq + 1
                && let Ok(mid_gap) = ConversationEventRecord::events_since_for_projection(
                    &self.pool,
                    conversation_id,
                    prev_seq,
                    2000,
                )
                .await
            {
                for gap in mid_gap {
                    if gap.sequence < rec.sequence && gap.sequence > prev_seq {
                        prev_seq = gap.sequence;
                        new_records.push(gap);
                    }
                }
            }
            prev_seq = rec.sequence;
            new_records.push(rec.clone());
        }

        if new_records.is_empty() {
            return;
        }

        self.fold_and_emit_locked(
            conversation_id,
            publish_after,
            has_projector,
            pin_guard,
            &new_records,
            typed_events,
        )
        .await;
    }

    async fn fold_and_emit_locked(
        &self,
        conversation_id: Uuid,
        publish_after: i64,
        has_projector: bool,
        mut pin_guard: Option<Arc<()>>,
        new_records: &[ConversationEventRecord],
        typed_events: Option<&HashMap<i64, Arc<ConversationEvent>>>,
    ) {
        let control = extract_session_control_state(new_records, typed_events);
        let queue_changed = new_records
            .iter()
            .any(|item| item.event_kind == "conversation_input");

        let loaded_projector = if !has_projector {
            match IncrementalRowProjector::load(&self.pool, conversation_id, publish_after).await {
                Ok(projector) => Some(CachedRowProjector::new(projector)),
                Err(error) => {
                    tracing::warn!(%conversation_id, %error, "row-op emit: projector load failed");
                    return;
                }
            }
        } else {
            None
        };
        if let Some(projector) = loaded_projector {
            let mut map = self.projectors.lock().await;
            let entry = map.entry(conversation_id).or_insert(projector);
            pin_guard = Some(entry.pin());
        }
        self.ensure_projector_turns_hydrated(conversation_id, new_records)
            .await;

        let mut fallback_projector = None;
        if !self.projectors.lock().await.contains_key(&conversation_id) {
            match IncrementalRowProjector::load(&self.pool, conversation_id, publish_after).await {
                Ok(projector) => {
                    fallback_projector = Some(CachedRowProjector::new(projector));
                }
                Err(error) => {
                    tracing::warn!(%conversation_id, %error, "row-op emit: projector reload failed");
                    return;
                }
            }
        }

        let mut ops = Vec::new();
        let should_emit = {
            let mut map = self.projectors.lock().await;
            let entry = match map.entry(conversation_id) {
                std::collections::hash_map::Entry::Occupied(occupied) => occupied.into_mut(),
                std::collections::hash_map::Entry::Vacant(vacant) => {
                    let Some(projector) = fallback_projector else {
                        return;
                    };
                    vacant.insert(projector)
                }
            };
            entry.touch();
            let previous_sequence = entry.last_emitted_sequence;
            for item in new_records {
                let fold_res =
                    if let Some(typed) = typed_events.and_then(|map| map.get(&item.sequence)) {
                        entry.apply_persisted_typed(item, typed)
                    } else {
                        entry.apply_persisted(item)
                    };
                match fold_res {
                    Ok(Some(record_ops)) => extend_coalesced_row_ops(&mut ops, record_ops),
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(sequence = item.sequence, %error, "row-op emit: fold failed");
                    }
                }
            }
            let last_sequence = entry.db_cursor;
            let will_emit = !ops.is_empty() || !control.is_empty() || queue_changed;
            let result = if will_emit {
                entry.last_emitted_sequence = last_sequence;
                Some((previous_sequence, last_sequence))
            } else {
                None
            };
            drop(pin_guard);
            evict_least_recently_used_projectors(&mut map, conversation_id);
            self.prune_conversation_locks(&map);
            result
        };

        if let Some((previous_sequence, last_sequence)) = should_emit {
            let emit_global = should_emit_global(&ops, &control, queue_changed);
            let immediate_barrier =
                is_immediate_barrier(new_records, &ops, &control, queue_changed);
            let is_streaming = !immediate_barrier && is_streaming_batch(new_records, &ops);
            let batch = ConversationRowOpBatch {
                conversation_id,
                last_sequence,
                previous_sequence: Some(previous_sequence),
                live_sequence: None,
                reset: false,
                ops,
                session_modes: control.session_modes,
                session_config_options: control.session_config_options,
                available_commands: control.available_commands,
                session_goal: control.session_goal,
                async_tasks: control.async_tasks,
                prompt_suggestion: control.prompt_suggestion,
            };
            self.coalescer.submit(
                conversation_id,
                batch,
                emit_global,
                immediate_barrier,
                is_streaming,
            );
        }

        if is_workbench_changed(new_records)
            && let Ok(Some(session)) = Session::find_by_id(&self.pool, conversation_id).await
        {
            self.coalescer
                .emit_workspaces_sessions_changed(WorkspaceSessionsChanged {
                    workspace_id: session.workspace_id,
                    conversation_id,
                });
        }
    }

    /// Fold one unpersisted typed delta without any JSON deserialization round-trip.
    pub async fn publish_unpersisted_typed(&self, item: &TypedLiveEvent) {
        self.publish_unpersisted_inner(&item.record, Some(item.event.as_ref()))
            .await;
    }

    /// Fold one transcript delta that was not inserted into `conversation_events`.
    ///
    /// The database cursor stays put, and the batch reports `last_emitted_sequence`
    /// for both `previous_sequence` and `last_sequence` so empty persisted records
    /// never cause a sequence gap.
    pub async fn publish_unpersisted(&self, record: &ConversationEventRecord) {
        self.publish_unpersisted_inner(record, None).await;
    }

    async fn publish_unpersisted_inner(
        &self,
        record: &ConversationEventRecord,
        typed_event: Option<&ConversationEvent>,
    ) {
        let conversation_id = record.conversation_id;
        let conv_lock = self.conversation_lock(conversation_id);
        let _conv_guard = conv_lock.lock().await;

        let (has_projector, mut pin_guard) = {
            let mut map = self.projectors.lock().await;
            match map.get_mut(&conversation_id) {
                Some(entry) => (true, Some(entry.pin())),
                None => (false, None),
            }
        };
        let loaded_projector = if !has_projector {
            match IncrementalRowProjector::load_through_latest(&self.pool, conversation_id).await {
                Ok(projector) => Some(CachedRowProjector::new(projector)),
                Err(error) => {
                    tracing::warn!(%conversation_id, %error, "row-op emit: projector load failed");
                    return;
                }
            }
        } else {
            None
        };
        if let Some(projector) = loaded_projector {
            let mut map = self.projectors.lock().await;
            let entry = map.entry(conversation_id).or_insert(projector);
            pin_guard = Some(entry.pin());
        }
        self.ensure_projector_turns_hydrated(conversation_id, std::slice::from_ref(record))
            .await;

        let mut fallback_projector = None;
        if !self.projectors.lock().await.contains_key(&conversation_id) {
            match IncrementalRowProjector::load_through_latest(&self.pool, conversation_id).await {
                Ok(projector) => {
                    fallback_projector = Some(CachedRowProjector::new(projector));
                }
                Err(error) => {
                    tracing::warn!(%conversation_id, %error, "row-op emit: projector reload failed");
                    return;
                }
            }
        }

        let (cursor, live_sequence, ops) = {
            let mut map = self.projectors.lock().await;
            let entry = match map.entry(conversation_id) {
                std::collections::hash_map::Entry::Occupied(occupied) => occupied.into_mut(),
                std::collections::hash_map::Entry::Vacant(vacant) => {
                    let Some(projector) = fallback_projector else {
                        return;
                    };
                    vacant.insert(projector)
                }
            };
            entry.touch();
            let cursor = entry.last_emitted_sequence;
            let fold_res = if let Some(event) = typed_event {
                entry.apply_unpersisted_typed(record, event)
            } else {
                entry.apply_unpersisted(record)
            };
            let record_ops = match fold_res {
                Ok(ops) => ops,
                Err(error) => {
                    tracing::warn!(%error, "row-op emit: unpersisted fold failed");
                    return;
                }
            };
            let live_sequence = entry.live_sequence;
            let mut ops = Vec::new();
            extend_coalesced_row_ops(&mut ops, record_ops);
            drop(pin_guard);
            evict_least_recently_used_projectors(&mut map, conversation_id);
            self.prune_conversation_locks(&map);
            (cursor, live_sequence, ops)
        };

        let prompt_suggestion = if let Some(event) = typed_event {
            match event {
                ConversationEvent::PromptSuggestionUpdated { suggestion } => {
                    Some(ConversationPromptSuggestion {
                        suggestion: suggestion.clone(),
                    })
                }
                _ => None,
            }
        } else if record.event_kind == "prompt_suggestion_updated" {
            match serde_json::from_str::<ConversationEvent>(&record.normalized_json) {
                Ok(ConversationEvent::PromptSuggestionUpdated { suggestion }) => {
                    Some(ConversationPromptSuggestion { suggestion })
                }
                _ => None,
            }
        } else {
            None
        };

        if ops.is_empty() && prompt_suggestion.is_none() {
            return;
        }

        let emit_global = prompt_suggestion.is_some();
        let immediate_barrier = prompt_suggestion.is_some()
            || ops
                .iter()
                .any(|op| matches!(op, ConversationRowOp::Delete { .. }));
        let is_streaming = !immediate_barrier && !ops.is_empty();
        let batch = ConversationRowOpBatch {
            conversation_id,
            last_sequence: cursor,
            previous_sequence: Some(cursor),
            live_sequence: (live_sequence > 0).then_some(live_sequence),
            reset: false,
            ops,
            session_modes: None,
            session_config_options: None,
            available_commands: None,
            session_goal: None,
            async_tasks: None,
            prompt_suggestion,
        };
        self.coalescer.submit(
            conversation_id,
            batch,
            emit_global,
            immediate_barrier,
            is_streaming,
        );
    }
}

fn is_immediate_barrier(
    records: &[ConversationEventRecord],
    ops: &[ConversationRowOp],
    control: &SessionControlState,
    queue_changed: bool,
) -> bool {
    queue_changed
        || !control.is_empty()
        || ops
            .iter()
            .any(|op| matches!(op, ConversationRowOp::Delete { .. }))
        || records.iter().any(|record| {
            matches!(
                record.event_kind.as_str(),
                "user_turn_created"
                    | "user_turn_queued"
                    | "user_turn_started"
                    | "turn_blocked"
                    | "turn_completed"
                    | "turn_failed"
                    | "turn_cancelled"
                    | "turn_interrupted"
                    | "conversation_input"
                    | "conversation_steering"
                    | "permission_requested"
                    | "permission_resolved"
                    | "question_requested"
                    | "question_resolved"
            )
        })
}

fn is_streaming_batch(records: &[ConversationEventRecord], ops: &[ConversationRowOp]) -> bool {
    !ops.is_empty()
        && records.iter().all(|record| {
            matches!(
                record.event_kind.as_str(),
                "assistant_text_delta"
                    | "assistant_reasoning_delta"
                    | "assistant_content_appended"
                    | "tool_call_upsert"
                    | "tool_call_update"
                    | "tool_call_completed"
                    | "tool_call_failed"
                    | "terminal_output_delta"
                    | "plan_updated"
            )
        })
}

fn is_session_control_event_kind(kind: &str) -> bool {
    matches!(
        kind,
        "session_mode_updated"
            | "session_config_options_updated"
            | "available_commands_updated"
            | "session_goal_updated"
            | "async_tasks_updated"
            | "prompt_suggestion_updated"
    )
}

fn apply_control_event(state: &mut SessionControlState, event: &ConversationEvent) {
    match event {
        ConversationEvent::SessionModeUpdated { current, modes } => {
            state.session_modes = Some(ConversationSessionModes {
                current: current.clone(),
                modes: modes.clone(),
            });
        }
        ConversationEvent::SessionConfigOptionsUpdated { options } => {
            state.session_config_options = Some(options.clone());
        }
        ConversationEvent::AvailableCommandsUpdated { commands } => {
            state.available_commands = Some(commands.clone());
        }
        ConversationEvent::SessionGoalUpdated { goal, actions } => {
            state.session_goal = Some(ConversationSessionGoal {
                goal: goal.clone(),
                actions: actions.clone(),
            });
        }
        ConversationEvent::AsyncTasksUpdated { tasks } => state.async_tasks = Some(tasks.clone()),
        ConversationEvent::PromptSuggestionUpdated { suggestion } => {
            state.prompt_suggestion = Some(ConversationPromptSuggestion {
                suggestion: suggestion.clone(),
            });
        }
        _ => {}
    }
}

/// Extract session-control state using pre-parsed typed `Arc<ConversationEvent>` entries
/// when available and skipping JSON deserialization for non-control event kinds.
fn extract_session_control_state(
    records: &[ConversationEventRecord],
    typed_events: Option<&HashMap<i64, Arc<ConversationEvent>>>,
) -> SessionControlState {
    let mut state = SessionControlState::default();
    for record in records {
        if !is_session_control_event_kind(&record.event_kind) {
            continue;
        }
        if let Some(event) = typed_events.and_then(|map| map.get(&record.sequence)) {
            apply_control_event(&mut state, event);
        } else if let Ok(event) = serde_json::from_str::<ConversationEvent>(&record.normalized_json)
        {
            apply_control_event(&mut state, &event);
        }
    }
    state
}

/// Session-control state extracted from a batch of events. Not timeline rows.
#[derive(Default)]
struct SessionControlState {
    session_modes: Option<ConversationSessionModes>,
    session_config_options: Option<Vec<agents::AgentSessionConfigOption>>,
    available_commands: Option<Vec<agents::AgentAvailableCommand>>,
    session_goal: Option<ConversationSessionGoal>,
    async_tasks: Option<Vec<agents::AsyncTaskRecord>>,
    prompt_suggestion: Option<ConversationPromptSuggestion>,
}

impl SessionControlState {
    fn is_empty(&self) -> bool {
        self.session_modes.is_none()
            && self.session_config_options.is_none()
            && self.available_commands.is_none()
            && self.session_goal.is_none()
            && self.async_tasks.is_none()
            && self.prompt_suggestion.is_none()
    }
}

/// Whether a batch should be emitted on the global channel (not just the per-conversation one).
///
/// Append-text-only batches stay on the per-conversation channel — the global fan-out
/// is expensive and UI panels that need it (session list) don't render streaming text.
fn should_emit_global(
    ops: &[ConversationRowOp],
    control: &SessionControlState,
    queue_changed: bool,
) -> bool {
    !ops.iter()
        .all(|op| matches!(op, ConversationRowOp::AppendText { .. }))
        || !control.is_empty()
        || queue_changed
}

/// Event kinds that affect the workbench (session list, turn state indicators).
const WORKBENCH_EVENT_KINDS: &[&str] = &[
    "user_turn_queued",
    "user_turn_started",
    "turn_blocked",
    "turn_completed",
    "turn_failed",
    "turn_cancelled",
    "turn_interrupted",
    "conversation_input",
    "user_turn_created",
    "agent_binding_ready",
    "session_config_options_updated",
];

/// Check if any record in the batch affects the workbench.
fn is_workbench_changed(records: &[ConversationEventRecord]) -> bool {
    records
        .iter()
        .any(|record| WORKBENCH_EVENT_KINDS.contains(&record.event_kind.as_str()))
}

#[cfg(test)]
mod tests {
    use std::{str::FromStr, sync::Arc};

    use agents::conversation::{ConversationEvent, ConversationInputBlock, ConversationRowOpBatch};
    use db::models::{
        conversation_event::{AppendConversationEvent, ConversationEventRecord},
        conversation_turn::{ConversationTurnRecord, CreateConversationTurn},
    };
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use uuid::Uuid;

    use super::{ConversationEventSink, ConversationLivePipeline, WorkspaceSessionsChanged};
    use crate::ConversationRowProjectors;

    /// Test sink that captures emitted batches for assertion.
    type CapturedBatches = Arc<std::sync::Mutex<Vec<(String, ConversationRowOpBatch)>>>;
    type CapturedWorkbench = Arc<std::sync::Mutex<Vec<WorkspaceSessionsChanged>>>;

    struct CapturingSink {
        batches: CapturedBatches,
        workbench: CapturedWorkbench,
    }

    impl CapturingSink {
        fn new() -> (Self, CapturedBatches, CapturedWorkbench) {
            let batches = Arc::new(std::sync::Mutex::new(Vec::new()));
            let workbench = Arc::new(std::sync::Mutex::new(Vec::new()));
            (
                Self {
                    batches: batches.clone(),
                    workbench: workbench.clone(),
                },
                batches,
                workbench,
            )
        }
    }

    impl ConversationEventSink for CapturingSink {
        fn emit_conversation_batch(&self, conversation_id: Uuid, batch: &ConversationRowOpBatch) {
            self.batches.lock().unwrap().push((
                format!("conversation-events:{conversation_id}"),
                batch.clone(),
            ));
        }

        fn emit_global_batch(&self, batch: &ConversationRowOpBatch) {
            self.batches
                .lock()
                .unwrap()
                .push(("conversation-events".to_string(), batch.clone()));
        }

        fn emit_workspaces_sessions_changed(&self, payload: WorkspaceSessionsChanged) {
            self.workbench.lock().unwrap().push(payload);
        }
    }

    async fn test_pool() -> sqlx::SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite memory options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("connect sqlite memory pool");
        sqlx::migrate!("../db/migrations")
            .run(&pool)
            .await
            .expect("migrations");
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&pool)
            .await
            .expect("disable fk");
        pool
    }

    async fn append_event(
        pool: &sqlx::SqlitePool,
        conversation_id: Uuid,
        turn_id: Uuid,
        event_kind: &str,
        event: &ConversationEvent,
    ) -> ConversationEventRecord {
        let normalized_json = serde_json::to_string(event).expect("serialize event");
        ConversationEventRecord::append(
            pool,
            AppendConversationEvent {
                id: Uuid::new_v4(),
                conversation_id,
                turn_id: Some(turn_id),
                binding_id: None,
                connection_id: None,
                prompt_id: None,
                source: "acp",
                event_kind,
                normalized_json: &normalized_json,
                raw_json: None,
                idempotency_key: None,
            },
        )
        .await
        .expect("append event")
    }

    #[tokio::test]
    async fn unified_pipeline_previous_sequence_tracks_last_emitted_sequence() {
        let pool = test_pool().await;
        let projectors = ConversationRowProjectors::default();
        let (sink, batches, _workbench) = CapturingSink::new();
        let pipeline = ConversationLivePipeline::new(pool.clone(), projectors, Arc::new(sink));

        let conversation_id = Uuid::new_v4();
        let turn_id = Uuid::new_v4();
        ConversationTurnRecord::create_pending(
            &pool,
            turn_id,
            CreateConversationTurn {
                conversation_id,
                prompt_id: None,
                text_preview: Some("hello"),
                input_blocks_json: "[]",
            },
        )
        .await
        .expect("create pending turn");
        let channel = format!("conversation-events:{conversation_id}");

        // First event: user_turn_created
        let rec1 = append_event(
            &pool,
            conversation_id,
            turn_id,
            "user_turn_created",
            &ConversationEvent::UserTurnCreated {
                blocks: vec![ConversationInputBlock::Text {
                    text: "hello".to_string(),
                }],
                workflow_refs: Vec::new(),
                visibility: agents::ConversationInputVisibility::User,
                internal_event_kind: None,
            },
        )
        .await;
        pipeline.publish(&rec1).await;

        let captured = batches.lock().unwrap().clone();
        let first_batches: Vec<_> = captured.iter().filter(|(ch, _)| ch == &channel).collect();
        assert_eq!(first_batches.len(), 1);
        assert_eq!(first_batches[0].1.previous_sequence, Some(0));
        assert_eq!(first_batches[0].1.last_sequence, 1);

        // Second event: raw_diagnostic_recorded (no row ops, should not emit)
        batches.lock().unwrap().clear();
        let rec2 = append_event(
            &pool,
            conversation_id,
            turn_id,
            "raw_diagnostic_recorded",
            &ConversationEvent::RawDiagnosticRecorded {
                label: "user_message_acknowledged".to_string(),
                payload: None,
            },
        )
        .await;
        pipeline.publish(&rec2).await;

        let captured = batches.lock().unwrap().clone();
        let per_conv: Vec<_> = captured.iter().filter(|(ch, _)| ch == &channel).collect();
        assert!(per_conv.is_empty(), "empty ops record must not emit batch");

        // Third event: unpersisted assistant_text_delta
        batches.lock().unwrap().clear();
        let unpersisted = ConversationEventRecord {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: Some(turn_id),
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            sequence: 2,
            source: "acp".to_string(),
            event_kind: "assistant_text_delta".to_string(),
            event_version: 1,
            normalized_json: serde_json::to_string(&ConversationEvent::AssistantTextDelta {
                text: "streaming chunk".to_string(),
                message_id: None,
            })
            .expect("serialize delta"),
            raw_json: None,
            idempotency_key: None,
            created_at: chrono::Utc::now(),
        };
        pipeline.publish_unpersisted(&unpersisted).await;

        let captured = batches.lock().unwrap().clone();
        let unpersisted_batches: Vec<_> =
            captured.iter().filter(|(ch, _)| ch == &channel).collect();
        assert_eq!(unpersisted_batches.len(), 1);
        assert_eq!(
            unpersisted_batches[0].1.previous_sequence,
            Some(unpersisted_batches[0].1.last_sequence)
        );
        assert_eq!(unpersisted_batches[0].1.last_sequence, 1);

        // Fourth event: turn_completed
        batches.lock().unwrap().clear();
        let rec3 = append_event(
            &pool,
            conversation_id,
            turn_id,
            "turn_completed",
            &ConversationEvent::TurnCompleted { stop_reason: None },
        )
        .await;
        pipeline.publish(&rec3).await;

        let captured = batches.lock().unwrap().clone();
        let final_batches: Vec<_> = captured.iter().filter(|(ch, _)| ch == &channel).collect();
        assert_eq!(final_batches.len(), 1);
        assert_eq!(
            final_batches[0].1.previous_sequence,
            Some(1) // Last emitted was 1 (from unpersisted)
        );
        assert_eq!(final_batches[0].1.last_sequence, 3);
    }

    #[test]
    fn should_emit_global_filters_append_text_only_batches() {
        use agents::conversation::{
            ConversationRowOp, ConversationSessionNotice, ConversationTimelineRow, TimelineRow,
            TimelineTextStream,
        };

        let empty = super::SessionControlState::default();
        let with_modes = super::SessionControlState {
            session_modes: Some(agents::conversation::ConversationSessionModes {
                current: None,
                modes: Vec::new(),
            }),
            ..Default::default()
        };

        // AppendText-only should not emit global
        let append_ops = vec![ConversationRowOp::AppendText {
            row_id: "test".to_string(),
            revision: 1,
            stream: TimelineTextStream::Text,
            delta: "hello".to_string(),
        }];
        assert!(!super::should_emit_global(&append_ops, &empty, false));

        // Upsert should emit global
        let upsert_ops = vec![ConversationRowOp::Upsert {
            row: TimelineRow {
                row_id: "test".to_string(),
                revision: 2,
                row: ConversationTimelineRow::SessionNotice {
                    notice: ConversationSessionNotice {
                        title: "Notice".to_string(),
                        severity: "info".to_string(),
                        ..Default::default()
                    },
                },
            },
        }];
        assert!(super::should_emit_global(&upsert_ops, &empty, false));

        // AppendText + session_modes should emit global
        assert!(super::should_emit_global(&append_ops, &with_modes, false));

        // Empty ops + queue_changed should emit global
        assert!(super::should_emit_global(&[], &empty, true));
    }

    #[test]
    fn is_workbench_changed_detects_turn_events() {
        let make_record = |kind: &str| ConversationEventRecord {
            id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: None,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            sequence: 1,
            source: "acp".to_string(),
            event_kind: kind.to_string(),
            event_version: 1,
            normalized_json: "{}".to_string(),
            raw_json: None,
            idempotency_key: None,
            created_at: chrono::Utc::now(),
        };

        // Workbench events
        for kind in [
            "user_turn_queued",
            "user_turn_started",
            "turn_completed",
            "turn_failed",
        ] {
            assert!(
                super::is_workbench_changed(&[make_record(kind)]),
                "{kind} should be workbench-affecting"
            );
        }

        // Non-workbench events
        for kind in [
            "assistant_text_delta",
            "tool_call_upsert",
            "raw_diagnostic_recorded",
        ] {
            assert!(
                !super::is_workbench_changed(&[make_record(kind)]),
                "{kind} should not be workbench-affecting"
            );
        }
    }

    #[tokio::test]
    async fn publish_batch_folds_aligned_records_in_memory_without_db_requery_and_coalesces_ops() {
        use agents::conversation::{ConversationRowOp, TimelineTextStream};

        let pool = test_pool().await;
        let projectors = ConversationRowProjectors::default();
        let (sink, batches, _workbench) = CapturingSink::new();
        let pipeline = ConversationLivePipeline::new(pool.clone(), projectors, Arc::new(sink));

        let conversation_id = Uuid::new_v4();
        let turn_id = Uuid::new_v4();
        ConversationTurnRecord::create_pending(
            &pool,
            turn_id,
            CreateConversationTurn {
                conversation_id,
                prompt_id: None,
                text_preview: Some("hello"),
                input_blocks_json: "[]",
            },
        )
        .await
        .expect("create pending turn");
        let channel = format!("conversation-events:{conversation_id}");

        let rec1 = append_event(
            &pool,
            conversation_id,
            turn_id,
            "user_turn_created",
            &ConversationEvent::UserTurnCreated {
                blocks: vec![ConversationInputBlock::Text {
                    text: "hello".to_string(),
                }],
                workflow_refs: Vec::new(),
                visibility: agents::ConversationInputVisibility::User,
                internal_event_kind: None,
            },
        )
        .await;
        pipeline.publish_batch(std::slice::from_ref(&rec1)).await;
        batches.lock().unwrap().clear();

        // Construct seq=2 and seq=3 ONLY in memory (not inserted into SQLite).
        // Because `db_cursor == 1 == first_seq - 1`, `publish_batch` must NOT query
        // `events_since` and must coalesce both deltas into a single `AppendText` batch.
        let mem_delta_1 = ConversationEventRecord {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: Some(turn_id),
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            sequence: 2,
            source: "acp".to_string(),
            event_kind: "assistant_text_delta".to_string(),
            event_version: 1,
            normalized_json: serde_json::to_string(&ConversationEvent::AssistantTextDelta {
                text: "hello ".to_string(),
                message_id: None,
            })
            .expect("serialize delta 1"),
            raw_json: None,
            idempotency_key: None,
            created_at: chrono::Utc::now(),
        };
        let mem_delta_2 = ConversationEventRecord {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: Some(turn_id),
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            sequence: 3,
            source: "acp".to_string(),
            event_kind: "assistant_text_delta".to_string(),
            event_version: 1,
            normalized_json: serde_json::to_string(&ConversationEvent::AssistantTextDelta {
                text: "world".to_string(),
                message_id: None,
            })
            .expect("serialize delta 2"),
            raw_json: None,
            idempotency_key: None,
            created_at: chrono::Utc::now(),
        };
        pipeline.publish_batch(&[mem_delta_1, mem_delta_2]).await;

        let captured = batches.lock().unwrap().clone();
        let conv_batches: Vec<_> = captured.iter().filter(|(ch, _)| ch == &channel).collect();
        assert_eq!(conv_batches.len(), 1);
        assert_eq!(conv_batches[0].1.previous_sequence, Some(1));
        assert_eq!(conv_batches[0].1.last_sequence, 3);
        let append_text = conv_batches[0]
            .1
            .ops
            .iter()
            .find_map(|op| match op {
                ConversationRowOp::AppendText {
                    delta,
                    stream: TimelineTextStream::Text,
                    revision,
                    ..
                } => Some((delta.as_str(), *revision)),
                _ => None,
            })
            .expect("coalesced AppendText op present");
        assert_eq!(append_text, ("hello world", 3));
    }

    #[tokio::test]
    async fn publish_unpersisted_assigns_monotonic_live_sequence_without_advancing_db_cursor() {
        let pool = test_pool().await;
        let projectors = ConversationRowProjectors::default();
        let (sink, batches, _workbench) = CapturingSink::new();
        let pipeline =
            ConversationLivePipeline::new(pool.clone(), projectors.clone(), Arc::new(sink));

        let conversation_id = Uuid::new_v4();
        let turn_id = Uuid::new_v4();
        ConversationTurnRecord::create_pending(
            &pool,
            turn_id,
            CreateConversationTurn {
                conversation_id,
                prompt_id: None,
                text_preview: Some("hello"),
                input_blocks_json: "[]",
            },
        )
        .await
        .expect("create pending turn");
        let rec1 = append_event(
            &pool,
            conversation_id,
            turn_id,
            "user_turn_created",
            &ConversationEvent::UserTurnCreated {
                blocks: vec![ConversationInputBlock::Text {
                    text: "hello".to_string(),
                }],
                workflow_refs: Vec::new(),
                visibility: agents::ConversationInputVisibility::User,
                internal_event_kind: None,
            },
        )
        .await;
        pipeline.publish_batch(std::slice::from_ref(&rec1)).await;
        batches.lock().unwrap().clear();

        let make_delta = |text: &str| ConversationEventRecord {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: Some(turn_id),
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            sequence: 0,
            source: "acp".to_string(),
            event_kind: "assistant_text_delta".to_string(),
            event_version: 1,
            normalized_json: serde_json::to_string(&ConversationEvent::AssistantTextDelta {
                text: text.to_string(),
                message_id: None,
            })
            .expect("serialize delta"),
            raw_json: None,
            idempotency_key: None,
            created_at: chrono::Utc::now(),
        };

        pipeline.publish_unpersisted(&make_delta("chunk1 ")).await;
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        pipeline.publish_unpersisted(&make_delta("chunk2")).await;

        let channel = format!("conversation-events:{conversation_id}");
        let captured = batches.lock().unwrap().clone();
        let conv_batches: Vec<_> = captured.iter().filter(|(ch, _)| ch == &channel).collect();
        assert_eq!(conv_batches.len(), 2);
        assert_eq!(conv_batches[0].1.last_sequence, 1);
        assert_eq!(conv_batches[0].1.previous_sequence, Some(1));
        assert_eq!(conv_batches[1].1.last_sequence, 1);
        assert_eq!(conv_batches[1].1.previous_sequence, Some(1));
        let seq0 = conv_batches[0]
            .1
            .live_sequence
            .expect("first live_sequence");
        let seq1 = conv_batches[1]
            .1
            .live_sequence
            .expect("second live_sequence");
        assert!(seq1 > seq0, "expected {seq1} > {seq0}");

        // Verify typed live pipeline bypasses JSON deserialization completely.
        let mut typed_rec = make_delta("");
        typed_rec.normalized_json.clear();
        let typed_item = super::TypedLiveEvent::new(
            typed_rec,
            Arc::new(ConversationEvent::AssistantTextDelta {
                text: "typed-zero-json".to_string(),
                message_id: None,
            }),
        );
        pipeline.publish_unpersisted_typed(&typed_item).await;
        pipeline.flush_conversation(conversation_id);
        assert!(batches.lock().unwrap().iter().any(|(_, b)| b.ops.iter().any(|op| matches!(
            op,
            agents::conversation::ConversationRowOp::AppendText { delta, .. } if delta.contains("typed-zero-json")
        ))));
    }
}
