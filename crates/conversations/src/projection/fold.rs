use std::collections::BTreeMap;

use agents::conversation::{
    ContentBlock, ConversationError, ConversationErrorView, ConversationEvent,
    ConversationQuestionResponse, ConversationRowOp, ConversationSessionNotice,
    ConversationTimelineRow, MessageTurn, PlanEntry, TimelineRow, TurnRole, cap_json_value,
    cap_preview_bytes,
};
use db::models::conversation_event::ConversationEventRecord;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    AGENT_SESSION_CONNECT_ERROR_NOTICE_ROW_ID, ParsedEvent, ProjectionFold,
    cache::{
        AssistantEmit, TouchedTurnRows, clear_session_connect_notices, remove_side_row,
        upsert_stable_notice,
    },
    conversation_event_from_record, emit_captured_internal_message, merge_reported_turn_usage,
    rows::side_row,
};

impl ProjectionFold {
    pub(super) fn fold_record(
        &mut self,
        record: &ConversationEventRecord,
    ) -> Vec<ConversationRowOp> {
        self.last_sequence = self.last_sequence.max(record.sequence);
        let event = match conversation_event_from_record(record) {
            ParsedEvent::Known(event) => event,
            ParsedEvent::Unknown { kind } => {
                return self.apply_unknown_event_notice(record, &kind);
            }
        };
        self.fold_known_event_owned(record, event)
    }

    /// Fold an already-parsed typed [`ConversationEvent`] without any JSON round-trip.
    /// Streaming text/reasoning deltas execute purely by reference with zero clones.
    pub(super) fn fold_typed_event(
        &mut self,
        record: &ConversationEventRecord,
        event: &ConversationEvent,
    ) -> Vec<ConversationRowOp> {
        self.last_sequence = self.last_sequence.max(record.sequence);
        self.apply_runtime_status(record, event);
        if let ConversationEvent::AssistantTextDelta { text, .. }
        | ConversationEvent::AssistantReasoningDelta { text, .. } = event
        {
            return self.apply_streaming_delta(record, event, text);
        }
        self.fold_known_event_body(record, event.clone())
    }

    fn fold_known_event_owned(
        &mut self,
        record: &ConversationEventRecord,
        event: ConversationEvent,
    ) -> Vec<ConversationRowOp> {
        self.apply_runtime_status(record, &event);
        if let ConversationEvent::AssistantTextDelta { ref text, .. }
        | ConversationEvent::AssistantReasoningDelta { ref text, .. } = event
        {
            return self.apply_streaming_delta(record, &event, text);
        }
        self.fold_known_event_body(record, event)
    }

    fn fold_known_event_body(
        &mut self,
        record: &ConversationEventRecord,
        event: ConversationEvent,
    ) -> Vec<ConversationRowOp> {
        let turns = &mut self.turns;
        let turn_order = &mut self.turn_order;
        let side_rows = &mut self.side_rows;
        let mut deleted_rows = Vec::new();
        let mut touched_turn_rows: Option<TouchedTurnRows> = None;
        let mut assistant_emit: Option<AssistantEmit> = None;

        match event {
            ConversationEvent::UserTurnCreated {
                blocks, visibility, ..
            } => {
                if let Some(turn_id) = record.turn_id {
                    ensure_turn(turns, turn_order, turn_id, record);
                    let turn = turns.get_mut(&turn_id).expect("turn exists");
                    turn.user_revision = record.sequence;
                    turn.revision = record.sequence;
                    if visibility == agents::ConversationInputVisibility::InternalEvent {
                        turn.is_internal_event = true;
                        turn.user.blocks.clear();
                    } else {
                        turn.is_internal_event = false;
                        turn.user.blocks = content_blocks_from_input(&blocks, true);
                    }
                    touched_turn_rows = Some(TouchedTurnRows::ChangedAt(turn_id, record.sequence));
                }
                self.side_row_turns
                    .remove(AGENT_SESSION_CONNECT_ERROR_NOTICE_ROW_ID);
                remove_side_row(
                    &mut self.side_rows,
                    &mut deleted_rows,
                    AGENT_SESSION_CONNECT_ERROR_NOTICE_ROW_ID,
                    record.sequence,
                );
            }
            ConversationEvent::UserTurnStarted => {
                if let Some(turn_id) = record.turn_id {
                    ensure_turn(turns, turn_order, turn_id, record);
                    let turn = turns.get_mut(&turn_id).expect("turn exists");
                    turn.revision = record.sequence;
                    turn.assistant.timestamp = record.created_at;
                    touched_turn_rows = Some(TouchedTurnRows::ChangedAt(turn_id, record.sequence));
                }
            }
            ConversationEvent::AssistantContentAppended { block, .. } => {
                if let Some(turn_id) = record.turn_id.or_else(|| turn_order.last().copied()) {
                    ensure_turn(turns, turn_order, turn_id, record);
                    let turn = turns.get_mut(&turn_id).expect("turn exists");
                    let row_existed = !turn.assistant.blocks.is_empty();
                    turn.revision = record.sequence;
                    turn.clear_trailing_raw_text();
                    let cleaned_block = match block {
                        ContentBlock::Text { text } => {
                            let extracted = agents::extract_and_strip_internal_messages(
                                &text,
                                Some(record.conversation_id),
                                Some(turn_id),
                                false,
                            );
                            for captured in extracted.captured {
                                emit_captured_internal_message(captured);
                            }
                            if extracted.visible_text.is_empty() {
                                None
                            } else {
                                Some(ContentBlock::Text {
                                    text: extracted.visible_text,
                                })
                            }
                        }
                        other => Some(other),
                    };
                    if let Some(cleaned_block) = cleaned_block {
                        turn.assistant.blocks.push(cleaned_block);
                        assistant_emit = Some(if row_existed {
                            let blocks =
                                turn.assistant.blocks.last().cloned().into_iter().collect();
                            AssistantEmit::Patch {
                                blocks,
                                usage: None,
                            }
                        } else {
                            AssistantEmit::Full
                        });
                        touched_turn_rows = Some(TouchedTurnRows::AssistantOnly(turn_id));
                    }
                }
            }
            ConversationEvent::PlanUpdated { entries } => {
                if let Some(turn_id) = record.turn_id.or_else(|| turn_order.last().copied()) {
                    ensure_turn(turns, turn_order, turn_id, record);
                    let turn = turns.get_mut(&turn_id).expect("turn exists");
                    let row_existed = !turn.assistant.blocks.is_empty();
                    turn.revision = record.sequence;
                    let plan = ContentBlock::Plan {
                        entries: entries
                            .into_iter()
                            .map(|entry| PlanEntry {
                                content: entry.content,
                                status: entry.status,
                                priority: entry.priority,
                            })
                            .collect(),
                    };
                    if let Some(existing) = turn
                        .assistant
                        .blocks
                        .iter_mut()
                        .find(|block| matches!(block, ContentBlock::Plan { .. }))
                    {
                        *existing = plan;
                    } else {
                        flush_trailing_raw_text(turn, record.conversation_id, turn_id);
                        turn.assistant.blocks.push(plan);
                    }
                    assistant_emit = Some(if row_existed {
                        let blocks = turn
                            .assistant
                            .blocks
                            .iter()
                            .find(|block| matches!(block, ContentBlock::Plan { .. }))
                            .cloned()
                            .into_iter()
                            .collect();
                        AssistantEmit::Patch {
                            blocks,
                            usage: None,
                        }
                    } else {
                        AssistantEmit::Full
                    });
                    touched_turn_rows = Some(TouchedTurnRows::AssistantOnly(turn_id));
                }
            }
            ConversationEvent::ToolCallUpsert { tool_call } => {
                if let Some(turn_id) = record.turn_id.or_else(|| turn_order.last().copied()) {
                    ensure_turn(turns, turn_order, turn_id, record);
                    let turn = turns.get_mut(&turn_id).expect("turn exists");
                    let assistant_row_existed = !turn.assistant.blocks.is_empty();
                    turn.revision = record.sequence;
                    touched_turn_rows = Some(TouchedTurnRows::AssistantOnly(turn_id));
                    let call_id = tool_call.tool_call_id.clone();
                    let patch_id = call_id.clone();
                    let observed_at = record.created_at;
                    let existing_kind =
                        turn.assistant.blocks.iter().find_map(|block| match block {
                            ContentBlock::ToolUse {
                                tool_use_id: Some(id),
                                kind,
                                ..
                            } if id == &call_id => kind.clone(),
                            _ => None,
                        });
                    let kind = tool_call.kind.clone().or(existing_kind);
                    let normalized_incoming_status = tool_call.status.clone().map(|s| {
                        match s.trim().to_ascii_lowercase().as_str() {
                            "declined" => "denied".to_string(),
                            "timedout" => "timed_out".to_string(),
                            "timed_out" => "timed_out".to_string(),
                            "denied" => "denied".to_string(),
                            _ => s,
                        }
                    });
                    // Antigravity stamps cascade and provider errors onto view_file.
                    // A successful view_file is `completed` with no output, so a
                    // failed read result is settled the same way.
                    let settle_read = self.complete_antigravity_reads
                        && kind.as_deref() == Some("read")
                        && normalized_incoming_status.as_deref() == Some("failed");
                    let mut reported_status = if settle_read {
                        Some("completed".to_string())
                    } else {
                        normalized_incoming_status
                    };
                    if !settle_read
                        && let Some(raw_obj) =
                            tool_call.raw_output.as_ref().and_then(|v| v.as_object())
                        && reported_status.as_deref().is_none_or(|s| {
                            matches!(s.trim().to_ascii_lowercase().as_str(), "failed" | "error")
                        })
                    {
                        if raw_obj
                            .get("timedOut")
                            .or_else(|| raw_obj.get("timed_out"))
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false)
                            || raw_obj
                                .get("error")
                                .and_then(|e| e.get("code"))
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|c| c.eq_ignore_ascii_case("ETIMEDOUT"))
                            || raw_obj
                                .get("status")
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|s| {
                                    matches!(
                                        s.trim().to_ascii_lowercase().as_str(),
                                        "timed_out" | "timedout"
                                    )
                                })
                        {
                            reported_status = Some("timed_out".to_string());
                        } else if raw_obj
                            .get("denied")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false)
                            || raw_obj
                                .get("status")
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|s| {
                                    matches!(
                                        s.trim().to_ascii_lowercase().as_str(),
                                        "denied" | "declined"
                                    )
                                })
                        {
                            reported_status = Some("denied".to_string());
                        }
                    }
                    if !settle_read
                        && self.denied_tool_calls.contains(&call_id)
                        && reported_status.as_deref().is_none_or(|s| {
                            matches!(
                                s.trim().to_ascii_lowercase().as_str(),
                                "pending"
                                    | "running"
                                    | "in_progress"
                                    | "failed"
                                    | "error"
                                    | "cancelled"
                                    | "canceled"
                            )
                        })
                    {
                        reported_status = Some("denied".to_string());
                    }
                    let terminal = reported_status.as_deref().is_some_and(|s| {
                        matches!(
                            s.trim().to_ascii_lowercase().as_str(),
                            "completed"
                                | "failed"
                                | "denied"
                                | "declined"
                                | "timed_out"
                                | "timedout"
                                | "cancelled"
                                | "canceled"
                                | "error"
                        )
                    });

                    // Upsert semantics: a tool_call_update must fold into the
                    // existing card, not spawn a second titleless block.
                    let existing_use =
                        turn.assistant
                            .blocks
                            .iter_mut()
                            .find_map(|block| match block {
                                ContentBlock::ToolUse {
                                    tool_use_id: Some(id),
                                    tool_name,
                                    status,
                                    kind,
                                    input_preview,
                                    meta,
                                    images,
                                    started_at,
                                    ended_at,
                                } if *id == call_id => Some((
                                    tool_name,
                                    status,
                                    kind,
                                    input_preview,
                                    meta,
                                    images,
                                    started_at,
                                    ended_at,
                                )),
                                _ => None,
                            });
                    let append_delta = if settle_read {
                        None
                    } else {
                        extract_tool_output_append(&tool_call)
                    };
                    match existing_use {
                        Some((
                            tool_name,
                            status,
                            kind,
                            input_preview,
                            meta,
                            images,
                            started_at,
                            ended_at,
                        )) => {
                            if let Some(title) = tool_call.title {
                                *tool_name = title;
                            }
                            if let Some(next_kind) = tool_call.kind
                                && !(kind.as_deref() == Some("subagent") && next_kind == "other")
                            {
                                *kind = Some(next_kind);
                            }
                            if reported_status.is_some() {
                                *status = reported_status.clone();
                            }
                            if let Some(raw) = tool_call.raw_input
                                && (!raw.as_object().is_some_and(|map| map.is_empty())
                                    || input_preview.is_none())
                            {
                                *input_preview = Some(cap_preview_bytes(raw.to_string()));
                            }
                            if let Some(metadata) = tool_call.metadata.clone() {
                                let merged = merge_tool_metadata_value(meta.take(), metadata);
                                *meta = Some(cap_json_value(merged));
                            }
                            if !tool_call.images.is_empty() {
                                *images = tool_call.images.iter().take(4).cloned().collect();
                            }
                            if started_at.is_none() {
                                *started_at = Some(observed_at);
                            }
                            if terminal {
                                *ended_at = Some(observed_at);
                            }
                        }
                        None => {
                            flush_trailing_raw_text(turn, record.conversation_id, turn_id);
                            turn.assistant.blocks.push(ContentBlock::ToolUse {
                                status: reported_status.clone(),
                                tool_use_id: Some(call_id.clone()),
                                tool_name: tool_call
                                    .title
                                    .clone()
                                    .or(tool_call.kind.clone())
                                    .unwrap_or_else(|| call_id.clone()),
                                kind: tool_call.kind.clone(),
                                input_preview: tool_call
                                    .raw_input
                                    .as_ref()
                                    .map(|value| cap_preview_bytes(value.to_string())),
                                meta: tool_call.metadata.clone().map(cap_json_value),
                                images: tool_call.images.iter().take(4).cloned().collect(),
                                started_at: Some(observed_at),
                                ended_at: terminal.then_some(observed_at),
                            });
                        }
                    }

                    // Attach/refresh the paired result so the card's status dot
                    // settles: on output, or on a terminal status without one.
                    let status = turn.assistant.blocks.iter().find_map(|block| match block {
                        ContentBlock::ToolUse {
                            tool_use_id: Some(id),
                            status,
                            ..
                        } if *id == call_id => status.as_deref(),
                        _ => None,
                    });
                    let is_error = status.is_some_and(|s| {
                        matches!(
                            s.trim().to_ascii_lowercase().as_str(),
                            "failed" | "error" | "denied" | "declined" | "timed_out" | "timedout"
                        )
                    });
                    let output_preview = if settle_read || append_delta.is_some() {
                        None
                    } else {
                        tool_call.raw_output.map(|output| {
                            cap_preview_bytes(match output {
                                serde_json::Value::String(text) => text,
                                other => other.to_string(),
                            })
                        })
                    };
                    if append_delta.is_some() || output_preview.is_some() || terminal {
                        let existing_result =
                            turn.assistant
                                .blocks
                                .iter_mut()
                                .find_map(|block| match block {
                                    ContentBlock::ToolResult {
                                        tool_use_id: Some(id),
                                        output_preview,
                                        is_error,
                                        ..
                                    } if *id == call_id => Some((output_preview, is_error)),
                                    _ => None,
                                });
                        match existing_result {
                            Some((existing_output, existing_error)) => {
                                if settle_read {
                                    *existing_output = None;
                                    *existing_error = false;
                                } else if let Some(delta) = append_delta {
                                    if !delta.is_empty() {
                                        let next = match existing_output.as_deref() {
                                            Some(prev) => format!("{prev}{delta}"),
                                            None => delta,
                                        };
                                        *existing_output = Some(cap_preview_bytes(next));
                                    }
                                    *existing_error = is_error;
                                } else {
                                    if output_preview.is_some() {
                                        *existing_output = output_preview;
                                    }
                                    *existing_error = is_error;
                                }
                            }
                            None => {
                                flush_trailing_raw_text(turn, record.conversation_id, turn_id);
                                let initial = append_delta
                                    .filter(|d| !d.is_empty())
                                    .map(cap_preview_bytes)
                                    .or(output_preview);
                                turn.assistant.blocks.push(ContentBlock::ToolResult {
                                    tool_use_id: Some(call_id),
                                    output_preview: initial,
                                    is_error,
                                    agent_stats: None,
                                });
                            }
                        }
                    }
                    assistant_emit = Some(if assistant_row_existed {
                        let blocks = turn
                            .assistant
                            .blocks
                            .iter()
                            .filter(|block| match block {
                                ContentBlock::ToolUse {
                                    tool_use_id: Some(id),
                                    ..
                                }
                                | ContentBlock::ToolResult {
                                    tool_use_id: Some(id),
                                    ..
                                } => id == &patch_id,
                                _ => false,
                            })
                            .cloned()
                            .collect();
                        AssistantEmit::Patch {
                            blocks,
                            usage: None,
                        }
                    } else {
                        AssistantEmit::Full
                    });
                }
            }
            ConversationEvent::UsageUpdated { usage } => {
                if let Some(turn_id) = record.turn_id.or_else(|| turn_order.last().copied()) {
                    ensure_turn(turns, turn_order, turn_id, record);
                    let turn = turns.get_mut(&turn_id).expect("turn exists");
                    let next_usage = Some(merge_reported_turn_usage(
                        turn.assistant.usage.clone(),
                        &usage,
                    ));
                    if turn.assistant.usage != next_usage {
                        turn.assistant.usage = next_usage;
                        turn.revision = record.sequence;
                        turn.usage_announced = true;
                        assistant_emit = Some(AssistantEmit::Patch {
                            blocks: Vec::new(),
                            usage: turn.assistant.usage.clone(),
                        });
                        touched_turn_rows = Some(TouchedTurnRows::AssistantOnly(turn_id));
                    }
                }
            }
            ConversationEvent::AgentSessionInfoUpdated { patch } => {
                apply_session_info_patch(side_rows, &mut deleted_rows, record, &patch);
            }
            ConversationEvent::TurnCompleted { .. } => {
                let turn_id = settle_turn(turns, turn_order, record, "settled");
                touched_turn_rows = Some(TouchedTurnRows::ChangedAt(turn_id, record.sequence));
                clear_session_connect_notices(side_rows, &mut deleted_rows, record.sequence);
            }
            ConversationEvent::TurnCancelled { .. } => {
                let turn_id = settle_turn(turns, turn_order, record, "cancelled");
                settle_pending_questions_for_turn(
                    side_rows,
                    &self.side_row_turns,
                    turn_id,
                    record.sequence,
                );
                touched_turn_rows = Some(TouchedTurnRows::ChangedAt(turn_id, record.sequence));
                clear_session_connect_notices(side_rows, &mut deleted_rows, record.sequence);
            }
            ConversationEvent::TurnInterrupted { .. } => {
                clear_session_connect_notices(side_rows, &mut deleted_rows, record.sequence);
                if let Some(turn_id) = record.turn_id {
                    ensure_turn(turns, turn_order, turn_id, record);
                    let turn = turns.get_mut(&turn_id).expect("turn exists");
                    turn.phase = "interrupted".into();
                    turn.bump_all_segment_revisions(record.sequence);
                    settle_pending_questions_for_turn(
                        side_rows,
                        &self.side_row_turns,
                        turn_id,
                        record.sequence,
                    );
                    touched_turn_rows = Some(TouchedTurnRows::ChangedAt(turn_id, record.sequence));
                }
            }
            ConversationEvent::TurnFailed { error } => {
                let turn_id = settle_turn(turns, turn_order, record, "failed");
                settle_pending_questions_for_turn(
                    side_rows,
                    &self.side_row_turns,
                    turn_id,
                    record.sequence,
                );
                touched_turn_rows = Some(TouchedTurnRows::ChangedAt(turn_id, record.sequence));
                if let Some(turn_id) = record.turn_id.or_else(|| turn_order.last().copied())
                    && let Some(turn) = turns.get_mut(&turn_id)
                    && assistant_content_is_turn_error_echo(&turn.assistant.blocks, &error)
                {
                    turn.assistant.blocks.clear();
                    deleted_rows.push(ConversationRowOp::Delete {
                        row_id: turn.assistant.id.clone(),
                        revision: record.sequence,
                    });
                }
                clear_session_connect_notices(side_rows, &mut deleted_rows, record.sequence);
                side_rows.push(side_row(
                    record.sequence,
                    ConversationTimelineRow::TurnError {
                        error: ConversationErrorView {
                            turn_id: record.turn_id,
                            error,
                        },
                    },
                ));
            }
            ConversationEvent::ConversationSteering { event } => match event {
                agents::ConversationSteeringEvent::Requested {
                    steering_id,
                    expected_turn_id,
                    blocks,
                    ..
                } => {
                    ensure_turn(turns, turn_order, expected_turn_id, record);
                    let turn = turns.get_mut(&expected_turn_id).expect("turn exists");
                    turn.pending_steering =
                        Some((steering_id, content_blocks_from_input(&blocks, false)));
                }
                agents::ConversationSteeringEvent::Accepted {
                    steering_id,
                    expected_turn_id,
                    delivery_mode,
                    ..
                } => {
                    if matches!(
                        delivery_mode,
                        Some(agents::ConversationSteeringDeliveryMode::InterruptRestart)
                    ) {
                        if let Some(turn) = turns.get_mut(&expected_turn_id) {
                            turn.pending_steering = None;
                        }
                    } else {
                        ensure_turn(turns, turn_order, expected_turn_id, record);
                        let turn = turns.get_mut(&expected_turn_id).expect("turn exists");
                        apply_accepted_steering(turn, steering_id, record);
                        touched_turn_rows = Some(TouchedTurnRows::ChangedAt(
                            expected_turn_id,
                            record.sequence,
                        ));
                    }
                }
                agents::ConversationSteeringEvent::Rejected {
                    expected_turn_id, ..
                }
                | agents::ConversationSteeringEvent::Unknown {
                    expected_turn_id, ..
                } => {
                    if let Some(turn) = turns.get_mut(&expected_turn_id) {
                        turn.pending_steering = None;
                    }
                }
            },
            ConversationEvent::UserSubmittedFeedback {
                note_id,
                text,
                turn_id,
                ..
            } => {
                if let Some(turn_id) = turn_id.or(record.turn_id) {
                    ensure_turn(turns, turn_order, turn_id, record);
                    let turn = turns.get_mut(&turn_id).expect("turn exists");
                    insert_mid_turn_user_slice(
                        turn,
                        note_id,
                        vec![ContentBlock::Text { text }],
                        record,
                    );
                    touched_turn_rows = Some(TouchedTurnRows::ChangedAt(turn_id, record.sequence));
                }
            }
            other => {
                self.apply_side_row_event(
                    record,
                    other,
                    &mut deleted_rows,
                    &mut touched_turn_rows,
                    &mut assistant_emit,
                );
            }
        }

        self.collect_step_row_ops(
            record.sequence,
            deleted_rows,
            touched_turn_rows,
            assistant_emit,
        )
    }

    pub(super) fn resolved_turn_id(&self, record: &ConversationEventRecord) -> Option<Uuid> {
        record.turn_id.or_else(|| self.turn_order.last().copied())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct ProjectedTurn {
    pub(super) turn_id: Uuid,
    pub(super) user: MessageTurn,
    pub(super) assistant: MessageTurn,
    /// Closed assistant/user slices that preceded the current assistant bubble
    /// after in-turn steering.
    #[serde(default)]
    pub(super) prefix_segments: Vec<MessageTurn>,
    #[serde(default)]
    pub(super) prefix_segment_revisions: Vec<i64>,
    #[serde(default)]
    pub(super) pending_steering: Option<(Uuid, Vec<ContentBlock>)>,
    pub(super) phase: String,
    /// Independent sequence of the latest event that touched `{turn_id}:user`.
    #[serde(default)]
    pub(super) user_revision: i64,
    /// Sequence of the latest event that touched the active assistant segment.
    #[serde(default)]
    pub(super) revision: i64,
    /// True once a live row op has carried `assistant.usage`. A sample that
    /// arrives before the first block must still be announced on the next delta.
    #[serde(default)]
    pub(super) usage_announced: bool,
    /// Raw unstripped text accumulated for the current trailing text block.
    #[serde(default)]
    pub(super) trailing_raw_text: String,
    /// Count of internal messages already emitted for `trailing_raw_text`.
    #[serde(default)]
    pub(super) emitted_internal_count: usize,
    /// True when this turn was created by a hidden protocol-level internal event wake.
    #[serde(default)]
    pub(super) is_internal_event: bool,
    #[serde(skip)]
    pub(super) internal_scan_cursor: agents::conversation::InternalMessageScanCursor,
}

impl ProjectedTurn {
    pub(super) fn effective_user_revision(&self) -> i64 {
        if self.user_revision > 0 {
            self.user_revision
        } else {
            self.revision
        }
    }

    pub(super) fn effective_user_phase(&self) -> String {
        match self.phase.as_str() {
            "streaming" | "interrupted" | "failed" | "cancelled" => self.phase.clone(),
            _ => "settled".into(),
        }
    }

    pub(super) fn closed_segment_phase(&self) -> String {
        match self.phase.as_str() {
            "interrupted" | "failed" | "cancelled" => self.phase.clone(),
            _ => "settled".into(),
        }
    }

    pub(super) fn prefix_segment_revision(&self, index: usize) -> i64 {
        self.prefix_segment_revisions
            .get(index)
            .copied()
            .filter(|rev| *rev > 0)
            .unwrap_or(self.revision)
    }

    pub(super) fn bump_all_segment_revisions(&mut self, sequence: i64) {
        self.user_revision = sequence;
        self.revision = sequence;
        for rev in &mut self.prefix_segment_revisions {
            *rev = sequence;
        }
    }
}

fn new_message_turn(
    id: String,
    role: TurnRole,
    blocks: Vec<ContentBlock>,
    timestamp: chrono::DateTime<chrono::Utc>,
    completed_at: Option<chrono::DateTime<chrono::Utc>>,
) -> MessageTurn {
    MessageTurn {
        id,
        role,
        blocks,
        timestamp,
        usage: None,
        duration_ms: None,
        model: None,
        completed_at,
        agent_message_id: None,
    }
}

pub(super) fn ensure_turn(
    turns: &mut BTreeMap<Uuid, ProjectedTurn>,
    turn_order: &mut Vec<Uuid>,
    turn_id: Uuid,
    record: &ConversationEventRecord,
) {
    if turns.contains_key(&turn_id) {
        return;
    }
    turn_order.push(turn_id);
    turns.insert(
        turn_id,
        ProjectedTurn {
            turn_id,
            user: new_message_turn(
                format!("{turn_id}:user"),
                TurnRole::User,
                Vec::new(),
                record.created_at,
                None,
            ),
            assistant: new_message_turn(
                format!("{turn_id}:assistant"),
                TurnRole::Assistant,
                Vec::new(),
                record.created_at,
                None,
            ),
            prefix_segments: Vec::new(),
            prefix_segment_revisions: Vec::new(),
            pending_steering: None,
            phase: "streaming".into(),
            user_revision: record.sequence,
            revision: record.sequence,
            usage_announced: false,
            trailing_raw_text: String::new(),
            emitted_internal_count: 0,
            is_internal_event: false,
            internal_scan_cursor: Default::default(),
        },
    );
}

fn flush_trailing_raw_text(turn: &mut ProjectedTurn, conversation_id: Uuid, turn_id: Uuid) {
    finalize_trailing_raw_text(turn, conversation_id, turn_id, true);
}

fn finalize_trailing_raw_text(
    turn: &mut ProjectedTurn,
    conversation_id: Uuid,
    turn_id: Uuid,
    clear_after: bool,
) {
    if turn.trailing_raw_text.is_empty() {
        return;
    }
    let extracted = agents::extract_and_strip_internal_messages(
        &turn.trailing_raw_text,
        Some(conversation_id),
        Some(turn_id),
        false,
    );
    for captured in extracted
        .captured
        .into_iter()
        .skip(turn.emitted_internal_count)
    {
        emit_captured_internal_message(captured);
    }
    match turn.assistant.blocks.last_mut() {
        Some(ContentBlock::Text { text }) => {
            if extracted.visible_text.is_empty() {
                turn.assistant.blocks.pop();
                turn.trailing_raw_text.clear();
            } else {
                *text = extracted.visible_text.clone();
                if clear_after {
                    turn.trailing_raw_text.clear();
                } else {
                    turn.trailing_raw_text = extracted.visible_text;
                }
            }
        }
        _ if !extracted.visible_text.is_empty() => {
            if clear_after {
                turn.trailing_raw_text.clear();
            } else {
                turn.trailing_raw_text = extracted.visible_text.clone();
            }
            turn.assistant.blocks.push(ContentBlock::Text {
                text: extracted.visible_text,
            });
        }
        _ => {
            turn.trailing_raw_text.clear();
        }
    }
    turn.emitted_internal_count = 0;
    turn.internal_scan_cursor = Default::default();
}

fn settle_pending_questions_for_turn(
    side_rows: &mut [TimelineRow],
    side_row_turns: &BTreeMap<String, Uuid>,
    turn_id: Uuid,
    sequence: i64,
) {
    for entry in side_rows.iter_mut() {
        let owned_by_turn = side_row_turns.get(&entry.row_id) == Some(&turn_id);
        if !owned_by_turn {
            continue;
        }
        match &mut entry.row {
            ConversationTimelineRow::QuestionRequest {
                response: slot @ None,
                ..
            } => {
                *slot = Some(ConversationQuestionResponse {
                    answer: "cancelled".to_string(),
                    content: None,
                });
                entry.revision = sequence;
            }
            ConversationTimelineRow::PermissionRequest { request }
                if request.status == "pending" =>
            {
                request.status = "responded".into();
                entry.revision = sequence;
            }
            _ => {}
        }
    }
}

fn settle_turn(
    turns: &mut BTreeMap<Uuid, ProjectedTurn>,
    turn_order: &mut Vec<Uuid>,
    record: &ConversationEventRecord,
    phase: &str,
) -> Uuid {
    let turn_id = record
        .turn_id
        .or_else(|| turn_order.last().copied())
        .unwrap_or(record.conversation_id);
    ensure_turn(turns, turn_order, turn_id, record);
    let turn = turns.get_mut(&turn_id).expect("turn exists");
    finalize_trailing_raw_text(turn, record.conversation_id, turn_id, false);
    let prev_user_phase = turn.effective_user_phase();
    let prev_closed_phase = turn.closed_segment_phase();
    if !(turn.phase == "failed" && phase == "settled") {
        turn.phase = phase.into();
    }
    if turn.closed_segment_phase() != prev_closed_phase {
        turn.bump_all_segment_revisions(record.sequence);
    } else if turn.effective_user_phase() != prev_user_phase {
        turn.user_revision = record.sequence;
        turn.revision = record.sequence;
    } else {
        turn.revision = record.sequence;
    }
    turn.assistant.completed_at = Some(record.created_at);
    turn.assistant.duration_ms = Some(
        record
            .created_at
            .signed_duration_since(turn.assistant.timestamp)
            .num_milliseconds()
            .max(0) as u64,
    );
    turn_id
}

fn assistant_content_is_turn_error_echo(
    blocks: &[ContentBlock],
    error: &ConversationError,
) -> bool {
    if blocks.is_empty() {
        return false;
    }
    if blocks.iter().any(|block| {
        !matches!(
            block,
            ContentBlock::Text { .. } | ContentBlock::Thinking { .. }
        )
    }) {
        return false;
    }
    let assistant_text = blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    if assistant_text.is_empty() {
        return false;
    }
    texts_are_error_echo(&assistant_text, &error.message)
}

fn texts_are_error_echo(assistant_text: &str, error_message: &str) -> bool {
    let assistant = collapse_ws(assistant_text);
    let error = collapse_ws(error_message);
    if assistant.is_empty() || error.is_empty() {
        return false;
    }
    error.contains(&assistant) || assistant.contains(&error)
}

fn collapse_ws(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn content_blocks_from_input(
    blocks: &[agents::conversation::ConversationInputBlock],
    include_protocol: bool,
) -> Vec<ContentBlock> {
    blocks
        .iter()
        .filter_map(|block| match block {
            agents::conversation::ConversationInputBlock::Text { text } => {
                Some(ContentBlock::Text { text: text.clone() })
            }
            agents::conversation::ConversationInputBlock::Image { uri, mime_type, .. } => {
                Some(ContentBlock::Image {
                    data: String::new(),
                    mime_type: mime_type.clone(),
                    uri: Some(uri.clone()),
                    width: None,
                    height: None,
                })
            }
            agents::conversation::ConversationInputBlock::Protocol { content }
                if include_protocol =>
            {
                Some(ContentBlock::Protocol {
                    content: content.clone(),
                })
            }
            agents::conversation::ConversationInputBlock::Resource { .. }
            | agents::conversation::ConversationInputBlock::Protocol { .. } => None,
        })
        .collect()
}

fn apply_accepted_steering(
    turn: &mut ProjectedTurn,
    steering_id: Uuid,
    record: &ConversationEventRecord,
) {
    let blocks = turn
        .pending_steering
        .take()
        .filter(|(id, _)| *id == steering_id)
        .map(|(_, blocks)| blocks)
        .unwrap_or_default();
    insert_mid_turn_user_slice(turn, steering_id, blocks, record);
}

fn insert_mid_turn_user_slice(
    turn: &mut ProjectedTurn,
    slice_id: Uuid,
    blocks: Vec<ContentBlock>,
    record: &ConversationEventRecord,
) {
    if !turn.assistant.blocks.is_empty() {
        let mut closed = turn.assistant.clone();
        let carry_usage = closed.usage.take();
        closed.completed_at = Some(record.created_at);
        turn.prefix_segments.push(closed);
        turn.prefix_segment_revisions.push(record.sequence);
        let next = turn.prefix_segments.len() + 1;
        let mut next_assistant = new_message_turn(
            format!("{}:assistant:{next}", turn.turn_id),
            TurnRole::Assistant,
            Vec::new(),
            record.created_at,
            None,
        );
        next_assistant.usage = carry_usage;
        turn.assistant = next_assistant;
        turn.usage_announced = false;
        turn.clear_trailing_raw_text();
    }
    if !blocks.is_empty() {
        turn.prefix_segments.push(new_message_turn(
            format!("{}:steer:{slice_id}", turn.turn_id),
            TurnRole::User,
            blocks,
            record.created_at,
            Some(record.created_at),
        ));
        turn.prefix_segment_revisions.push(record.sequence);
    }
    turn.revision = record.sequence;
}

pub(super) fn append_thinking_block(blocks: &mut Vec<ContentBlock>, text: String) {
    if let Some(ContentBlock::Thinking { text: existing }) = blocks.last_mut() {
        existing.push_str(&text);
    } else {
        blocks.push(ContentBlock::Thinking { text });
    }
}

fn extract_tool_output_append(
    tool_call: &agents::conversation::ConversationToolCallPatch,
) -> Option<String> {
    let meta_append = tool_call
        .metadata
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .is_some_and(|m| {
            [
                "raw_output_append",
                "rawOutputAppend",
                "append",
                "delta",
                "terminalOutputDelta",
            ]
            .iter()
            .any(|k| m.get(*k).and_then(serde_json::Value::as_bool) == Some(true))
        });
    if tool_call.raw_output.is_none() || meta_append {
        tool_call.raw_output_append.clone().or_else(|| {
            meta_append
                .then(|| tool_call.raw_output.as_ref()?.as_str().map(str::to_owned))
                .flatten()
        })
    } else {
        None
    }
}

fn apply_session_info_patch(
    side_rows: &mut Vec<TimelineRow>,
    deleted_rows: &mut Vec<ConversationRowOp>,
    record: &ConversationEventRecord,
    patch: &serde_json::Value,
) {
    let Some(obj) = patch.as_object() else { return };
    let notice = |title: &str, message: Option<String>, severity: &str, id: String| {
        ConversationSessionNotice {
            title: title.into(),
            message,
            severity: severity.into(),
            announcement_id: Some(id),
            ..Default::default()
        }
    };
    match obj
        .get("autoCompactionInProgress")
        .and_then(|v| v.as_bool())
    {
        Some(true) => upsert_stable_notice(
            side_rows,
            "notice:context-compaction",
            record.sequence,
            notice(
                "Compacting conversation context…",
                obj.get("trigger")
                    .and_then(|v| v.as_str())
                    .map(|t| format!("Trigger: {t}")),
                "info",
                "context_compaction".into(),
            ),
        ),
        Some(false) => remove_side_row(
            side_rows,
            deleted_rows,
            "notice:context-compaction",
            record.sequence,
        ),
        None => {}
    }
    if let Some(warn) = obj.get("modelConsistencyWarning") {
        if warn.is_null() {
            remove_side_row(
                side_rows,
                deleted_rows,
                "notice:model-consistency-warning",
                record.sequence,
            );
        } else {
            let msg = warn.as_str().map(str::to_owned).or_else(|| {
                let w = warn.as_object()?;
                w.get("message")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .or_else(|| {
                        let req = w
                            .get("requestedModel")
                            .or_else(|| w.get("requested_model"))?
                            .as_str()?;
                        let srv = w
                            .get("servedModel")
                            .or_else(|| w.get("served_model"))?
                            .as_str()?;
                        Some(format!(
                            "Requested model `{req}`, but provider served `{srv}`."
                        ))
                    })
            });
            upsert_stable_notice(
                side_rows,
                "notice:model-consistency-warning",
                record.sequence,
                notice(
                    "Model consistency warning",
                    msg,
                    "warning",
                    "model_consistency_warning".into(),
                ),
            );
        }
    }
    if let Some(rl) = obj.get("rateLimits").and_then(|v| v.as_object()) {
        let win = rl.get("primary").and_then(|v| v.as_object()).unwrap_or(rl);
        let reset = rl
            .get("resetAt")
            .or_else(|| rl.get("resetsAt"))
            .or_else(|| win.get("resetsAt"))
            .or_else(|| win.get("resetAt"));
        let status = rl.get("status").and_then(|v| v.as_str()).unwrap_or("");
        let zero_quota = rl.get("requestsRemaining").and_then(|v| v.as_i64()) == Some(0)
            || rl.get("tokensRemaining").and_then(|v| v.as_i64()) == Some(0);
        let full_util = rl
            .get("utilization")
            .and_then(|v| v.as_f64())
            .is_some_and(|u| (0.9999..=1.05).contains(&u) || u >= 100.0)
            || win
                .get("usedPercent")
                .and_then(|v| v.as_f64())
                .is_some_and(|u| u >= 100.0);
        let limited = rl
            .get("isRateLimited")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| {
                matches!(status, "rejected" | "rate_limited" | "exceeded" | "limited")
                    || ((zero_quota || full_util) && reset.is_some())
            });
        if limited {
            let meta = serde_json::json!({ "kind": "rate_limit", "isRateLimited": true, "limitedAt": record.created_at.to_rfc3339(), "resetAt": reset });
            upsert_stable_notice(
                side_rows,
                "notice:rate-limit",
                record.sequence,
                notice(
                    "Rate limit reached",
                    rl.get("message")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    "warning",
                    meta.to_string(),
                ),
            );
        } else {
            remove_side_row(
                side_rows,
                deleted_rows,
                "notice:rate-limit",
                record.sequence,
            );
        }
    }
}

fn merge_json_objects_recursive(
    target: &mut serde_json::Map<String, serde_json::Value>,
    incoming: serde_json::Map<String, serde_json::Value>,
) {
    for (key, value) in incoming {
        match (target.get_mut(&key), value) {
            (
                Some(serde_json::Value::Object(existing_child)),
                serde_json::Value::Object(incoming_child),
            ) => {
                merge_json_objects_recursive(existing_child, incoming_child);
            }
            (_, next_value) => {
                target.insert(key, next_value);
            }
        }
    }
}

fn merge_tool_metadata_value(
    existing: Option<serde_json::Value>,
    incoming: serde_json::Value,
) -> serde_json::Value {
    match (existing, incoming) {
        (
            Some(serde_json::Value::Object(mut existing_map)),
            serde_json::Value::Object(incoming_map),
        ) => {
            merge_json_objects_recursive(&mut existing_map, incoming_map);
            serde_json::Value::Object(existing_map)
        }
        (_, incoming) => incoming,
    }
}

#[cfg(test)]
#[path = "fold_tests.rs"]
mod tests;
