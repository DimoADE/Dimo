use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_update(
    update: SessionUpdate,
    at_ms: u64,
    between_turns: bool,
    prompt_start: Option<usize>,
    pending: &mut Option<PendingTurn>,
    turns: &mut Vec<MessageTurn>,
    seq: &mut usize,
    prompt_just_recorded: &mut bool,
    turn_start_hint: &mut Option<u64>,
    user_prose_open: &mut bool,
    agent_kind: Option<AgentKind>,
    hosted_emitted: &mut HashMap<String, bool>,
) {
    // Opening a turn consumes the prompt's timestamp, so the turn's span covers
    // time-to-first-token; without a recorded prompt (replay) it starts here.
    macro_rules! open_turn {
        () => {
            pending.get_or_insert_with(|| PendingTurn::new(turn_start_hint.take().unwrap_or(at_ms)))
        };
    }
    match update {
        SessionUpdate::UserMessageChunk(chunk) => {
            // Live path: codeg already recorded the outgoing prompt, so the
            // agent's echo is a duplicate. Replay path: there is no recorded
            // prompt, so this IS the user turn and it also ends the previous
            // assistant turn.
            if *prompt_just_recorded {
                return;
            }
            let Some(input) = prompt_block_from_content(chunk.content) else {
                return;
            };
            // Resource/image chunks append in order to the same user turn;
            // incoming text chunks retain the existing text-coalescing behavior,
            // but only onto prose — an attachment marker is one block per prompt
            // block in the live projection, and appending to it would glue the
            // next sentence onto the end of a markdown link.
            let is_text = matches!(input, PromptInputBlock::Text { .. });
            let block = user_turn_block(&input);
            let coalesce = is_text && *user_prose_open;
            flush(pending, turns, seq, true);
            *turn_start_hint = Some(at_ms);
            match turns.last_mut() {
                // Consecutive replay chunks belong to one user message.
                Some(last) if matches!(last.role, TurnRole::User) => {
                    if let (
                        true,
                        Some(ContentBlock::Text { text: existing }),
                        ContentBlock::Text { text },
                    ) = (coalesce, last.blocks.last_mut(), &block)
                    {
                        existing.push_str(text);
                    } else {
                        last.blocks.push(block);
                    }
                }
                _ => {
                    turns.push(MessageTurn {
                        id: format!("acp-{seq}"),
                        role: TurnRole::User,
                        blocks: vec![block],
                        timestamp: epoch_ms_to_utc(at_ms),
                        usage: None,
                        duration_ms: None,
                        model: None,
                        completed_at: None,
                        agent_message_id: None,
                    });
                    *seq += 1;
                }
            }
            *user_prose_open = is_text;
        }
        SessionUpdate::AgentMessageChunk(chunk) => {
            *prompt_just_recorded = false;
            if crate::session_notice::is_adapter_cancelled_chunk(agent_kind, &chunk)
                || crate::session_notice::adapter_turn_error_from_chunk(agent_kind, &chunk)
                    .is_some()
            {
                return;
            }
            if let Some(parent_id) =
                crate::air_contract::chunk_parent_tool_use_id(agent_kind, chunk.meta.as_ref())
            {
                let text = content_block_text(&chunk.content);
                append_subagent_chunk_to_card(
                    &parent_id,
                    "text",
                    &text,
                    between_turns,
                    prompt_start,
                    pending,
                    turns,
                );
                return;
            }
            if crate::air_contract::codebuddy_chunk_marks_subagent(agent_kind, chunk.meta.as_ref())
            {
                return;
            }
            let p = open_turn!();
            p.last_at_ms = at_ms;
            let chunk_message_id = chunk
                .message_id
                .as_ref()
                .map(|id| id.to_string())
                .filter(|id| !id.trim().is_empty());
            if p.agent_message_id.is_none() {
                p.agent_message_id = chunk_message_id.clone();
            }
            let message_id_changed = matches!(
                (&p.last_text_message_id, &chunk_message_id),
                (Some(prev), Some(curr)) if prev != curr
            );
            if chunk_message_id.is_some() {
                p.last_text_message_id = chunk_message_id;
            }
            match &chunk.content {
                agent_client_protocol::schema::v1::ContentBlock::Image(image) => {
                    p.has_content = true;
                    p.blocks.push(ContentBlock::Image {
                        data: image.data.clone(),
                        mime_type: image.mime_type.clone(),
                        uri: image.uri.clone(),
                        width: None,
                        height: None,
                    });
                }
                other => {
                    let text = content_block_text(other);
                    if message_id_changed
                        && !text.is_empty()
                        && let Some(ContentBlock::Text { text: existing }) = p.blocks.last_mut()
                        && !existing.is_empty()
                        && !existing.ends_with('\n')
                    {
                        existing.push('\n');
                    }
                    p.push_text(&text, false);
                }
            }
        }
        SessionUpdate::AgentThoughtChunk(chunk) => {
            *prompt_just_recorded = false;
            if let Some(parent_id) =
                crate::air_contract::chunk_parent_tool_use_id(agent_kind, chunk.meta.as_ref())
            {
                let text = content_block_text(&chunk.content);
                append_subagent_chunk_to_card(
                    &parent_id,
                    "thinking",
                    &text,
                    between_turns,
                    prompt_start,
                    pending,
                    turns,
                );
                return;
            }
            if crate::air_contract::codebuddy_chunk_marks_subagent(agent_kind, chunk.meta.as_ref())
            {
                return;
            }
            let p = open_turn!();
            p.last_at_ms = at_ms;
            let text = content_block_text(&chunk.content);
            p.push_text(&text, true);
        }
        SessionUpdate::ToolCall(tc) => {
            *prompt_just_recorded = false;
            let p = open_turn!();
            p.last_at_ms = at_ms;
            let id = tc.tool_call_id.to_string();
            let status = tool_status_str(tc.status);
            let kind = tool_kind_str(tc.kind);
            upsert_tool_call(
                p.tool_cards(),
                &id,
                Some(tc.title.clone()),
                tc.raw_input.as_ref(),
                &tc.content,
                tc.raw_output.as_ref(),
                status.as_deref(),
                kind.as_deref(),
                tc.meta.clone().map(serde_json::Value::Object),
                at_ms,
                agent_kind,
                hosted_emitted,
            );
        }
        SessionUpdate::ToolCallUpdate(tcu) => {
            let id = tcu.tool_call_id.to_string();
            let status = tcu.fields.status.and_then(tool_status_str);
            let kind = tcu.fields.kind.and_then(tool_kind_str);
            // An update for a call the open part of the turn did not start can
            // still belong to a card already drawn:
            //
            // * Between turns, a call an EARLIER turn started, finishing after
            //   that turn ended (a command that went to the background, say).
            //   Its card is in the turn that opened it, and the live view draws
            //   nothing for the update itself, so it completes that card rather
            //   than opening a turn with a second card for the same call.
            // * Inside a turn, a call this prompt's turn started before a
            //   message split it — a steer, or a user chunk echoed mid-turn: a
            //   command the steer sent to the background reporting back, or a
            //   streamed call the steer cut off failing at the turn's end. The
            //   live view keeps one card per call across such a split and
            //   updates it in place, so the update goes back to that card.
            //
            // Inside a turn the search never reaches past the prompt that
            // opened it: the live view draws an update from an earlier turn's
            // call as a card of the running turn, so there it stays one.
            let held_by_open_turn = pending
                .as_ref()
                .is_some_and(|p| p.tool_use_index.contains_key(&id));
            let reach = if between_turns { Some(0) } else { prompt_start };
            if let Some(reach) = reach.filter(|_| !held_by_open_turn) {
                let closed = turns
                    .iter_mut()
                    .skip(reach)
                    .rev()
                    .find_map(|turn| closed_tool_card(turn, &id).map(|slots| (turn, slots)));
                if let Some((turn, (mut uses, mut results))) = closed {
                    upsert_tool_call(
                        ToolCards {
                            blocks: &mut turn.blocks,
                            tool_use_index: &mut uses,
                            tool_result_index: &mut results,
                        },
                        &id,
                        tcu.fields.title.clone(),
                        tcu.fields.raw_input.as_ref(),
                        tcu.fields.content.as_deref().unwrap_or(&[]),
                        tcu.fields.raw_output.as_ref(),
                        status.as_deref(),
                        kind.as_deref(),
                        tcu.meta.clone().map(serde_json::Value::Object),
                        at_ms,
                        agent_kind,
                        hosted_emitted,
                    );
                    return;
                }
            }
            *prompt_just_recorded = false;
            let p = open_turn!();
            p.last_at_ms = at_ms;
            upsert_tool_call(
                p.tool_cards(),
                &id,
                tcu.fields.title.clone(),
                tcu.fields.raw_input.as_ref(),
                tcu.fields.content.as_deref().unwrap_or(&[]),
                tcu.fields.raw_output.as_ref(),
                status.as_deref(),
                kind.as_deref(),
                tcu.meta.clone().map(serde_json::Value::Object),
                at_ms,
                agent_kind,
                hosted_emitted,
            );
        }
        SessionUpdate::Plan(plan) => {
            *prompt_just_recorded = false;
            let p = open_turn!();
            p.last_at_ms = at_ms;
            upsert_plan(p, &plan, at_ms);
        }
        // Nothing else describes a TURN. `usage_update` does reach the
        // projection, but through [`latest_context_window`] — it reports the
        // session's context occupancy, not this turn's tokens. The rest
        // (slash-command catalogs, mode switches, config echoes) is refused at
        // record time by [`is_recorded_update`] and survives only in
        // transcripts written before that filter existed.
        _ => {}
    }
}

/// Text of an ACP content block. Non-text blocks that still carry a textual
/// projection (resource links, embedded text resources) degrade to it.
pub(super) fn content_block_text(
    block: &agent_client_protocol::schema::v1::ContentBlock,
) -> String {
    match block {
        agent_client_protocol::schema::v1::ContentBlock::Text(t) => t.text.clone(),
        agent_client_protocol::schema::v1::ContentBlock::ResourceLink(link) => link.uri.clone(),
        agent_client_protocol::schema::v1::ContentBlock::Resource(res) => match &res.resource {
            agent_client_protocol::schema::v1::EmbeddedResourceResource::TextResourceContents(
                t,
            ) => t.text.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Attach a streamed subagent text or thinking chunk onto the parent
/// `ContentBlock::ToolUse`'s `_meta.subagent` record without polluting the
/// parent turn's prose or `agent_message_id`.
pub(super) fn append_subagent_chunk_to_card(
    parent_id: &str,
    field: &str,
    text: &str,
    between_turns: bool,
    prompt_start: Option<usize>,
    pending: &mut Option<PendingTurn>,
    turns: &mut [MessageTurn],
) {
    if text.is_empty() {
        return;
    }
    if let Some(p) = pending.as_mut()
        && let Some(&idx) = p.tool_use_index.get(parent_id)
        && let Some(ContentBlock::ToolUse { meta, .. }) = p.blocks.get_mut(idx)
    {
        let mut map = meta
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        crate::air_contract::append_subagent_chunk_to_meta(&mut map, field, text);
        *meta = Some(serde_json::Value::Object(map));
        return;
    }
    let reach = if between_turns {
        0
    } else {
        prompt_start.unwrap_or(0)
    };
    for turn in turns.iter_mut().skip(reach).rev() {
        for block in turn.blocks.iter_mut() {
            if let ContentBlock::ToolUse {
                tool_use_id: Some(use_id),
                meta,
                ..
            } = block
                && use_id == parent_id
            {
                let mut map = meta
                    .as_ref()
                    .and_then(serde_json::Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                crate::air_contract::append_subagent_chunk_to_meta(&mut map, field, text);
                *meta = Some(serde_json::Value::Object(map));
                return;
            }
        }
    }
}

/// Where `id`'s card sits in a turn that is already closed, as the index maps
/// [`upsert_tool_call`] patches through — `None` when the turn has no card for
/// it. A closed turn keeps no index of its own, and only an update for a call
/// the open part did not start ever asks, so the turn's blocks are searched
/// instead.
pub(super) fn closed_tool_card(
    turn: &MessageTurn,
    id: &str,
) -> Option<(HashMap<String, usize>, HashMap<String, usize>)> {
    let mut uses = HashMap::new();
    let mut results = HashMap::new();
    for (index, block) in turn.blocks.iter().enumerate() {
        match block {
            ContentBlock::ToolUse {
                tool_use_id: Some(use_id),
                ..
            } if use_id == id => {
                uses.insert(id.to_string(), index);
            }
            ContentBlock::ToolResult {
                tool_use_id: Some(result_id),
                ..
            } if result_id == id => {
                results.insert(id.to_string(), index);
            }
            _ => {}
        }
    }
    (!uses.is_empty()).then_some((uses, results))
}

pub(super) fn tool_call_is_terminal(status: Option<&str>) -> bool {
    status.is_some_and(|s| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "completed"
                | "failed"
                | "cancelled"
                | "canceled"
                | "denied"
                | "declined"
                | "timed_out"
                | "timedout"
                | "error"
        )
    })
}

pub(super) fn observe_tool_clock(
    started_at: &mut Option<DateTime<Utc>>,
    ended_at: &mut Option<DateTime<Utc>>,
    status: Option<&str>,
    at_ms: u64,
) {
    if started_at.is_none() {
        *started_at = Some(epoch_ms_to_utc(at_ms));
    }
    if tool_call_is_terminal(status) {
        *ended_at = Some(epoch_ms_to_utc(at_ms));
    }
}

/// Insert or patch one tool call's `ToolUse` / `ToolResult` pair.
///
/// Uses the same input/output/image projection as the live path so a tool call
/// looks identical whether it is streaming or reloaded from disk. Images live
/// on Dimo `ToolUse` (the rendered card), not on `ToolResult`.
#[allow(clippy::too_many_arguments)]
pub(super) fn upsert_tool_call(
    cards: ToolCards<'_>,
    id: &str,
    title: Option<String>,
    raw_input: Option<&serde_json::Value>,
    content: &[ToolCallContent],
    raw_output: Option<&serde_json::Value>,
    status: Option<&str>,
    kind: Option<&str>,
    meta: Option<serde_json::Value>,
    at_ms: u64,
    agent_kind: Option<AgentKind>,
    hosted_emitted: &mut HashMap<String, bool>,
) {
    let ToolCards {
        blocks,
        tool_use_index,
        tool_result_index,
    } = cards;
    let incoming_map = meta
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .cloned();
    let previous_map = tool_use_index
        .get(id)
        .copied()
        .and_then(|idx| match blocks.get(idx) {
            Some(ContentBlock::ToolUse { meta: existing, .. }) => existing
                .as_ref()
                .and_then(serde_json::Value::as_object)
                .cloned(),
            _ => None,
        });
    let folded_map = match agent_kind {
        Some(kind) => crate::air_contract::ToolCallMetaLedger::fold_stored(
            kind,
            previous_map,
            incoming_map.clone(),
        ),
        None => incoming_map.clone().or(previous_map),
    };
    let hosted_chunk = agent_kind.and_then(|kind| {
        crate::hosted_terminal::hosted_terminal_frame_chunk(kind, incoming_map.as_ref())
    });
    let hosted_shell = agent_kind.is_some_and(|kind| {
        crate::hosted_terminal::hosted_terminal_meta_marks_shell(kind, incoming_map.as_ref())
            || hosted_emitted.contains_key(id)
            || hosted_chunk.is_some()
    });
    if hosted_shell {
        hosted_emitted.entry(id.to_string()).or_insert(false);
    }
    let append_hosted = hosted_chunk.is_some() && hosted_emitted.get(id).copied().unwrap_or(false);
    if hosted_chunk.is_some() {
        hosted_emitted.insert(id.to_string(), true);
    }
    let mut meta = folded_map.map(serde_json::Value::Object);
    let (title, raw_input_owned) = match crate::grok_mcp::unwrap_grok_use_tool(raw_input) {
        Some((inner_name, inner_input)) => (Some(inner_name), Some(inner_input)),
        None => (
            title.map(|name| crate::grok_mcp::mcp_bare_tool_name(&name).to_string()),
            raw_input.cloned(),
        ),
    };
    let mut resolved_kind: Option<String> = kind.map(str::to_string);
    let existing_title_for_cls = title.as_deref().or_else(|| {
        tool_use_index
            .get(id)
            .copied()
            .and_then(|idx| match blocks.get(idx) {
                Some(ContentBlock::ToolUse { tool_name, .. }) => Some(tool_name.as_str()),
                _ => None,
            })
    });
    let cls_input = raw_input_owned
        .as_ref()
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    if let Some(sub_cls) = crate::engine::classify_subagent_tool_call(
        existing_title_for_cls.unwrap_or(""),
        &cls_input,
        meta.as_ref().and_then(serde_json::Value::as_object),
    ) {
        resolved_kind = Some(sub_cls.semantic_kind);
        if let Some(sub_meta_obj) = sub_cls
            .meta
            .as_ref()
            .and_then(|m| m.get("subagent"))
            .and_then(serde_json::Value::as_object)
        {
            let mut root_obj = match meta {
                Some(serde_json::Value::Object(obj)) => obj,
                _ => serde_json::Map::new(),
            };
            let mut merged_sub = root_obj
                .get("subagent")
                .and_then(serde_json::Value::as_object)
                .cloned()
                .unwrap_or_default();
            for (k, v) in sub_meta_obj {
                merged_sub.entry(k.clone()).or_insert_with(|| v.clone());
            }
            root_obj.insert(
                "subagent".to_string(),
                serde_json::Value::Object(merged_sub),
            );
            meta = Some(serde_json::Value::Object(root_obj));
        }
    }
    let own_input = json_value_to_text(&raw_input_owned).filter(|t| !t.trim().is_empty());
    let synthesized_edit = if own_input.is_none() {
        synthesize_edit_input_from_diffs(content)
    } else {
        None
    };
    let input_preview = synthesized_edit.clone().or(own_input);
    let output = if hosted_shell {
        hosted_chunk
    } else {
        serialize_tool_call_content(content, synthesized_edit.is_none())
            .or_else(|| raw_output.and_then(crate::grok_mcp::grok_mcp_output_text))
            .or_else(|| json_value_to_text(&raw_output.cloned()))
    };
    let images: Vec<ImageData> = extract_tool_call_images(content).unwrap_or_default();
    let structured_status_override = raw_output.and_then(|v| v.as_object()).and_then(|obj| {
        if obj
            .get("timedOut")
            .or_else(|| obj.get("timed_out"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
            || obj
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(serde_json::Value::as_str)
                .is_some_and(|c| c.eq_ignore_ascii_case("ETIMEDOUT"))
            || obj
                .get("status")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| {
                    matches!(
                        s.trim().to_ascii_lowercase().as_str(),
                        "timed_out" | "timedout"
                    )
                })
        {
            Some("timed_out")
        } else if obj
            .get("denied")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
            || obj
                .get("status")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| {
                    matches!(
                        s.trim().to_ascii_lowercase().as_str(),
                        "denied" | "declined"
                    )
                })
        {
            Some("denied")
        } else {
            None
        }
    });
    let normalized_status = status.map(|s| match s.trim().to_ascii_lowercase().as_str() {
        "declined" => "denied",
        "timedout" => "timed_out",
        "failed" | "error" => structured_status_override.unwrap_or(s),
        _ => s,
    });
    let status = normalized_status;
    let is_error = status.is_some_and(|s| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "failed" | "error" | "denied" | "timed_out"
        )
    });

    match tool_use_index.get(id).copied() {
        Some(idx) => {
            if let Some(ContentBlock::ToolUse {
                tool_name,
                status: existing_status,
                kind: existing_kind,
                input_preview: existing_input,
                meta: existing_meta,
                images: existing_images,
                started_at,
                ended_at,
                ..
            }) = blocks.get_mut(idx)
            {
                if let Some(t) = title.filter(|t| !t.is_empty()) {
                    *tool_name = t;
                }
                if let Some(s) = status.filter(|s| !s.is_empty()) {
                    *existing_status = Some(s.to_string());
                }
                if let Some(k) = resolved_kind.as_deref().filter(|k| !k.is_empty())
                    && !(existing_kind.as_deref() == Some("subagent") && k == "other")
                {
                    *existing_kind = Some(k.to_string());
                }
                if input_preview
                    .as_deref()
                    .is_some_and(|next| next.trim() != "{}" || existing_input.is_none())
                {
                    *existing_input = input_preview;
                }
                if meta.is_some() {
                    *existing_meta = meta;
                }
                if !images.is_empty() {
                    *existing_images = images.clone();
                }
                observe_tool_clock(started_at, ended_at, status, at_ms);
            }
        }
        None => {
            let observed = epoch_ms_to_utc(at_ms);
            tool_use_index.insert(id.to_string(), blocks.len());
            blocks.push(ContentBlock::ToolUse {
                tool_use_id: Some(id.to_string()),
                tool_name: title.unwrap_or_else(|| "tool".to_string()),
                status: status.map(str::to_string),
                kind: resolved_kind,
                input_preview,
                meta,
                images: images.clone(),
                started_at: Some(observed),
                ended_at: tool_call_is_terminal(status).then_some(observed),
            });
        }
    }

    if output.is_none() && images.is_empty() && !is_error {
        return;
    }
    match tool_result_index.get(id).copied() {
        Some(idx) => {
            if let Some(ContentBlock::ToolResult {
                output_preview,
                is_error: existing_error,
                ..
            }) = blocks.get_mut(idx)
            {
                if let Some(chunk) = output {
                    if append_hosted {
                        match output_preview {
                            Some(existing) => existing.push_str(&chunk),
                            None => *output_preview = Some(chunk),
                        }
                    } else {
                        *output_preview = Some(chunk);
                    }
                }
                *existing_error = is_error;
            }
        }
        None => {
            tool_result_index.insert(id.to_string(), blocks.len());
            blocks.push(ContentBlock::ToolResult {
                tool_use_id: Some(id.to_string()),
                output_preview: output,
                is_error,
                agent_stats: None,
            });
        }
    }
}

/// ACP plans are cumulative snapshots: each `plan` update replaces the previous
/// one. Model that as a single synthetic `TodoWrite` tool call whose input the
/// frontend already renders as a plan card.
pub(super) fn upsert_plan(
    pending: &mut PendingTurn,
    plan: &agent_client_protocol::schema::v1::Plan,
    at_ms: u64,
) {
    let todos: Vec<serde_json::Value> = plan
        .entries
        .iter()
        .map(|e| {
            serde_json::json!({
                "content": e.content,
                "status": format!("{:?}", e.status).to_lowercase(),
                "priority": format!("{:?}", e.priority).to_lowercase(),
            })
        })
        .collect();
    let input = serde_json::to_string(&serde_json::json!({ "todos": todos })).unwrap_or_default();
    const PLAN_ID: &str = "acp-plan";
    match pending.tool_use_index.get(PLAN_ID).copied() {
        Some(idx) => {
            if let Some(ContentBlock::ToolUse { input_preview, .. }) = pending.blocks.get_mut(idx) {
                *input_preview = Some(input);
            }
        }
        None => {
            pending
                .tool_use_index
                .insert(PLAN_ID.to_string(), pending.blocks.len());
            pending.blocks.push(ContentBlock::ToolUse {
                tool_use_id: Some(PLAN_ID.to_string()),
                tool_name: "TodoWrite".to_string(),
                status: None,
                kind: None,
                input_preview: Some(input),
                meta: None,
                images: Vec::new(),
                started_at: Some(epoch_ms_to_utc(at_ms)),
                ended_at: None,
            });
        }
    }
}

/// Aggregate per-turn usage into the session footer. `None` when no turn
/// carried usage (ACP usage reporting is optional).
pub(super) fn session_stats(turns: &[MessageTurn]) -> Option<SessionStats> {
    let total_duration_ms: u64 = turns.iter().filter_map(|t| t.duration_ms).sum();
    let mut total = TurnUsage::default();
    let mut any = false;
    for usage in turns.iter().filter_map(|t| t.usage.as_ref()) {
        any = true;
        total.input_tokens += usage.input_tokens;
        total.output_tokens += usage.output_tokens;
        total.cache_creation_input_tokens += usage.cache_creation_input_tokens;
        total.cache_read_input_tokens += usage.cache_read_input_tokens;
    }
    if !any && total_duration_ms == 0 {
        return None;
    }
    let total_tokens = any.then(|| {
        total.input_tokens
            + total.output_tokens
            + total.cache_creation_input_tokens
            + total.cache_read_input_tokens
    });
    Some(SessionStats {
        total_usage: any.then_some(total),
        total_tokens,
        total_duration_ms,
        context_window_used_tokens: None,
        context_window_max_tokens: None,
        context_window_usage_percent: None,
    })
}
