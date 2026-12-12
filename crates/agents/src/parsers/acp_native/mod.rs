//! History parser for agents whose transcript is Dimo ACP JSONL.
//!
//! Ported from Codeg `parsers/acp_native.rs` at `2e657fac`. The projection
//! (`project_turns`) is the only reader of [`crate::acp_transcript`].

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use agent_client_protocol::schema::v1::{SessionUpdate, ToolCallContent};
use api_types::AgentKind;
use chrono::{DateTime, TimeZone, Utc};
use serde::Deserialize as _;

use crate::{
    acp_tool_projection::{
        extract_tool_call_images, json_value_to_text, serialize_tool_call_content,
        synthesize_edit_input_from_diffs,
    },
    acp_transcript::{self, EntryKind, Transcript, TranscriptEntry, dimo_acp_transcripts_root},
    conversation::{
        ContentBlock, ConversationDetail, ConversationSummary, ImageData, MessageTurn,
        SessionStats, TurnRole, TurnUsage,
    },
    parsers::ParseError,
};

pub struct AcpNativeParser {
    agent_type: AgentKind,
    /// Directory component under the transcripts root. Custom agents pass their
    /// registry id; built-ins that fall back to JSONL pass `AgentKind::as_str`.
    registry_id: String,
    root: PathBuf,
}

impl AcpNativeParser {
    pub fn new(agent_type: AgentKind, registry_id: impl Into<String>) -> Self {
        Self::new_in(agent_type, registry_id, dimo_acp_transcripts_root())
    }

    pub fn new_in(agent_type: AgentKind, registry_id: impl Into<String>, root: PathBuf) -> Self {
        Self {
            agent_type,
            registry_id: registry_id.into(),
            root,
        }
    }

    fn agent_dir(&self) -> &str {
        &self.registry_id
    }

    /// Load one session, following `continues_from`, into a detail whose turns
    /// are the full parse (windowing happens later).
    pub fn load(&self, session_id: &str) -> Result<ConversationDetail, ParseError> {
        let transcript = acp_transcript::read_chain_in(&self.root, self.agent_dir(), session_id);
        if transcript.entries.is_empty() && transcript.header.is_none() {
            return Err(ParseError::Malformed(format!(
                "no ACP transcript for {session_id}"
            )));
        }
        let turns = project_turns_for(&transcript.entries, Some(self.agent_type));
        let mut summary = self.summarize(session_id, &transcript);
        summary.message_count = turns.len() as u32;
        let mut stats = session_stats(&turns).unwrap_or_default();
        let (used, size) = latest_context_window(&transcript.entries);
        stats.context_window_used_tokens = used;
        stats.context_window_max_tokens = size;
        if let (Some(used), Some(size)) = (used, size.filter(|size| *size > 0)) {
            stats.context_window_usage_percent = Some((used as f64 / size as f64) * 100.0);
        }
        Ok(ConversationDetail {
            summary,
            turns,
            session_stats: Some(stats),
        })
    }

    fn summarize(&self, session_id: &str, transcript: &Transcript) -> ConversationSummary {
        let started_at = transcript
            .header
            .as_ref()
            .map(|h| epoch_ms_to_utc(h.started_at_ms))
            .or_else(|| transcript.entries.first().map(|e| epoch_ms_to_utc(e.t)))
            .unwrap_or_else(Utc::now);
        let ended_at = transcript.entries.last().map(|e| epoch_ms_to_utc(e.t));
        let folder_path = transcript
            .header
            .as_ref()
            .map(|h| h.cwd.clone())
            .filter(|c| !c.is_empty());
        let folder_name = folder_path.as_deref().and_then(|p| {
            Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        });
        let user_turns = transcript
            .entries
            .iter()
            .filter(|e| e.k == EntryKind::Prompt)
            .count();
        ConversationSummary {
            id: session_id.to_string(),
            agent_type: self.agent_type,
            folder_path,
            folder_name,
            // The first prompt's text is the only title an ACP transcript can
            // honestly yield — ACP has no title channel, and codeg's DB-side
            // auto-title backfill takes it from here.
            title: first_prompt_title(&transcript.entries),
            started_at,
            ended_at,
            message_count: user_turns as u32,
            model: None,
            git_branch: None,
            parent_id: None,
            parent_tool_use_id: None,
            delegation_call_id: None,
        }
    }
}

enum PromptInputBlock {
    Text {
        text: String,
    },
    Image {
        data: String,
        mime_type: String,
        uri: Option<String>,
    },
    ResourceLink {
        name: String,
        uri: String,
    },
    Resource {
        uri: String,
        mime_type: Option<String>,
        text: Option<String>,
        blob: Option<String>,
    },
}

fn user_turn_block(block: &PromptInputBlock) -> ContentBlock {
    match block {
        PromptInputBlock::Text { text } => ContentBlock::Text { text: text.clone() },
        PromptInputBlock::Image {
            data,
            mime_type,
            uri,
        } => ContentBlock::Image {
            data: data.clone(),
            mime_type: mime_type.clone(),
            uri: uri.clone(),
            width: None,
            height: None,
        },
        PromptInputBlock::ResourceLink { name, uri } => ContentBlock::Text {
            text: format!("[{name}](<{uri}>)"),
        },
        PromptInputBlock::Resource {
            uri,
            mime_type,
            text,
            blob,
        } => {
            if mime_type
                .as_deref()
                .is_some_and(|mime| mime.starts_with("image/"))
                && let Some(data) = blob.clone().filter(|data| !data.is_empty())
            {
                return ContentBlock::Image {
                    data,
                    mime_type: mime_type.clone().unwrap_or_else(|| "image/png".to_string()),
                    uri: Some(uri.clone()),
                    width: None,
                    height: None,
                };
            }
            let mut rendered = uri.clone();
            if let Some(text) = text.as_ref().filter(|text| !text.is_empty()) {
                rendered.push('\n');
                rendered.push_str(text);
            }
            ContentBlock::Text { text: rendered }
        }
    }
}

fn user_turn_block_from_wire(item: &serde_json::Value) -> Option<ContentBlock> {
    let content = agent_client_protocol::schema::v1::ContentBlock::deserialize(item).ok()?;
    prompt_block_from_content(content).map(|block| user_turn_block(&block))
}

fn truncate_str(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn epoch_ms_to_utc(ms: u64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(ms as i64)
        .single()
        .unwrap_or_else(Utc::now)
}

fn first_prompt_title(entries: &[TranscriptEntry]) -> Option<String> {
    let first = entries.iter().find(|e| e.k == EntryKind::Prompt)?;
    let text = prompt_text(&first.p);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_str(trimmed, 80))
}

/// Concatenate the text of a recorded `session/prompt` content-block array.
///
/// Prose ONLY. An attachment-only prompt yields nothing here on purpose: this
/// string is the *authoritative* parsed title, and
/// `commands::conversations` writes it over any unlocked title the row
/// already has — including one the agent itself published over
/// `session_info_update`. Naming such a conversation after its attachment is
/// worth doing, but as a seed for a row that has no title at all; that lives
/// in `acp::manager`'s first-prompt seed (`attachment_names_from_prompt`).
fn prompt_text(payload: &serde_json::Value) -> String {
    payload
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

/// Blocks for a user turn recorded from a `session/prompt` payload.
fn prompt_blocks(payload: &serde_json::Value) -> Vec<ContentBlock> {
    let Some(items) = payload.as_array() else {
        return Vec::new();
    };
    items.iter().filter_map(user_turn_block_from_wire).collect()
}

/// The replayed counterpart of [`crate::acp::types::prompt_block_from_wire`]:
/// a `session/load`
/// chunk arrives already deserialized, so it is converted straight across
/// rather than being serialized back to JSON only to be re-read. Consumes the
/// block, so an embedded image's base64 moves instead of being copied twice.
fn prompt_block_from_content(
    content: agent_client_protocol::schema::v1::ContentBlock,
) -> Option<PromptInputBlock> {
    use agent_client_protocol::schema::v1::{
        ContentBlock as Wire, EmbeddedResourceResource as Res,
    };
    let non_empty = |s: String| (!s.is_empty()).then_some(s);
    match content {
        Wire::Text(t) => Some(PromptInputBlock::Text {
            text: non_empty(t.text)?,
        }),
        Wire::Image(i) => {
            let uri = i.uri.and_then(non_empty);
            if i.data.is_empty() && uri.is_none() {
                return None;
            }
            Some(PromptInputBlock::Image {
                data: i.data,
                mime_type: i.mime_type,
                uri,
            })
        }
        Wire::ResourceLink(l) => {
            let uri = non_empty(l.uri)?;
            Some(PromptInputBlock::ResourceLink {
                name: non_empty(l.name).unwrap_or_else(|| uri.clone()),
                uri,
            })
        }
        Wire::Resource(r) => {
            let (uri, mime_type, text, blob) = match r.resource {
                Res::TextResourceContents(t) => (t.uri, t.mime_type, non_empty(t.text), None),
                Res::BlobResourceContents(b) => (b.uri, b.mime_type, None, non_empty(b.blob)),
                // A shape this build does not know: it has no uri to show and
                // no bytes this can render.
                _ => return None,
            };
            let is_image = mime_type
                .as_deref()
                .is_some_and(|m| m.starts_with("image/"));
            if uri.is_empty() && !(is_image && blob.is_some()) {
                return None;
            }
            Some(PromptInputBlock::Resource {
                uri,
                mime_type,
                text,
                blob,
            })
        }
        // Audio, and any kind a newer schema adds: nothing to render.
        _ => None,
    }
}

/// Where tool calls are projected: a turn's blocks, plus the index of each
/// call's `ToolUse` and `ToolResult` among them.
struct ToolCards<'a> {
    blocks: &'a mut Vec<ContentBlock>,
    tool_use_index: &'a mut HashMap<String, usize>,
    tool_result_index: &'a mut HashMap<String, usize>,
}

/// Accumulated state of one assistant turn under construction.
#[derive(Default)]
struct PendingTurn {
    blocks: Vec<ContentBlock>,
    started_at_ms: u64,
    last_at_ms: u64,
    /// Index into `blocks` of each open tool call's `ToolUse`, so a later
    /// `tool_call_update` patches the same block instead of appending a
    /// duplicate.
    tool_use_index: HashMap<String, usize>,
    /// Index of each tool call's `ToolResult`, appended on first output.
    tool_result_index: HashMap<String, usize>,
    usage: Option<TurnUsage>,
    duration_ms: Option<u64>,
    model: Option<String>,
    agent_message_id: Option<String>,
    last_text_message_id: Option<String>,
    has_content: bool,
}

impl PendingTurn {
    fn new(at_ms: u64) -> Self {
        Self {
            started_at_ms: at_ms,
            last_at_ms: at_ms,
            ..Default::default()
        }
    }

    /// This turn's tool-call cards, for [`upsert_tool_call`] to project into —
    /// which gives the turn content.
    fn tool_cards(&mut self) -> ToolCards<'_> {
        self.has_content = true;
        ToolCards {
            blocks: &mut self.blocks,
            tool_use_index: &mut self.tool_use_index,
            tool_result_index: &mut self.tool_result_index,
        }
    }

    /// Append text, coalescing with a trailing block of the same kind so a
    /// streamed reply becomes one paragraph rather than one block per chunk.
    fn push_text(&mut self, text: &str, thinking: bool) {
        if text.is_empty() {
            return;
        }
        self.has_content = true;
        match self.blocks.last_mut() {
            Some(ContentBlock::Text { text: existing }) if !thinking => {
                existing.push_str(text);
                return;
            }
            Some(ContentBlock::Thinking { text: existing }) if thinking => {
                existing.push_str(text);
                return;
            }
            _ => {}
        }
        self.blocks.push(if thinking {
            ContentBlock::Thinking {
                text: text.to_string(),
            }
        } else {
            ContentBlock::Text {
                text: text.to_string(),
            }
        });
    }
}

/// Whether a `session/update` carries anything this module reads back — the
/// **write-side** gate, called by `acp::connection` before a line is recorded.
///
/// ACP broadcasts far more than conversation content: `available_commands_update`
/// alone republishes the agent's whole slash-command catalog (tens of KB) every
/// time it changes. Recording what nothing ever reads inflates every later parse
/// of the file for no gain.
///
/// This is a whitelist, not a blacklist, so an unrecognized future variant
/// degrades to "not recorded" rather than to "silently bloats every transcript".
/// It MUST stay in step with the two consumers below —
/// [`apply_update`]'s match arms and [`latest_context_window`] — and
/// `recorded_updates_are_exactly_the_ones_the_projection_reads` fails the build
/// if it drifts from either.
pub fn is_recorded_update(update: &SessionUpdate) -> bool {
    matches!(
        update,
        SessionUpdate::UserMessageChunk(_)
            | SessionUpdate::AgentMessageChunk(_)
            | SessionUpdate::AgentThoughtChunk(_)
            | SessionUpdate::ToolCall(_)
            | SessionUpdate::ToolCallUpdate(_)
            | SessionUpdate::Plan(_)
            | SessionUpdate::UsageUpdate(_)
    )
}

/// The context-window reading a transcript ends on: `(used, size)` from its
/// last recorded `usage_update` or `turn_end` usage payload.
///
/// Matched on the raw payload rather than by deserializing: the answer is
/// almost always in the last few entries, and a string compare per entry costs
/// nothing next to building a `SessionUpdate`.
fn latest_context_window(entries: &[TranscriptEntry]) -> (Option<u64>, Option<u64>) {
    for entry in entries.iter().rev() {
        match entry.k {
            EntryKind::Update
                if entry.p.get("sessionUpdate").and_then(|v| v.as_str())
                    == Some("usage_update") =>
            {
                let field = |name: &str| entry.p.get(name).and_then(|v| v.as_u64());
                // A window of zero is not a reading, it is an agent that reported nothing;
                // surfacing "0 tokens of 0" as a live gauge would be worse than silence.
                if let Some(size) = field("size").filter(|s| *s > 0) {
                    return (field("used"), Some(size));
                }
            }
            EntryKind::TurnEnd => {
                if let Some(usage) = entry.p.get("usage") {
                    let size = usage
                        .get("contextWindowMax")
                        .or_else(|| usage.get("context_window_max"))
                        .and_then(|v| v.as_u64())
                        .filter(|s| *s > 0);
                    let used = usage
                        .get("contextUsed")
                        .or_else(|| usage.get("context_used"))
                        .and_then(|v| v.as_u64())
                        .filter(|u| *u > 0);
                    if size.is_some() || used.is_some() {
                        return (used, size);
                    }
                }
            }
            _ => {}
        }
    }
    (None, None)
}

/// Project recorded transcript entries into turns.
pub fn project_turns(entries: &[TranscriptEntry]) -> Vec<MessageTurn> {
    project_turns_for(entries, None)
}

/// Project recorded transcript entries into turns, folding AIR `_meta` and
/// hosted-terminal deltas when `agent_kind` is known.
pub fn project_turns_for(
    entries: &[TranscriptEntry],
    agent_kind: Option<AgentKind>,
) -> Vec<MessageTurn> {
    let mut turns: Vec<MessageTurn> = Vec::new();
    let mut pending: Option<PendingTurn> = None;
    let mut hosted_emitted: HashMap<String, bool> = HashMap::new();
    // True between a recorded outgoing prompt and the first agent output: the
    // agent's `user_message_chunk` echo of that same prompt must not become a
    // second user turn.
    let mut prompt_just_recorded = false;
    // Timestamp of the prompt that opened the current turn. An assistant turn's
    // span starts when codeg SENT the prompt, not when the first token arrived —
    // time-to-first-token is part of how long the agent took, and this matches
    // what `turn_timings` records for built-ins.
    let mut turn_start_hint: Option<u64> = None;
    // True when the last block of the open user turn is PROSE — text a
    // `user_message_chunk` streamed — so the next text chunk may be appended to
    // it. False after an attachment marker or an image, which are one block per
    // prompt block in the live projection and must stay that way here: gluing
    // the next chunk's prose onto `[uri](uri)` would render one run-on
    // paragraph where the live path renders two.
    let mut user_prose_open = false;
    // True from a recorded turn end to the next recorded prompt: the gap
    // between two prompted turns, where everything recorded is work the agent
    // did on its own. Never set in a replay, which has no turn ends.
    let mut between_turns = false;
    // Index in `turns` of the user turn of the prompt being answered: set by a
    // recorded prompt, kept across the messages delivered into its turn (a
    // steer), cleared at its turn end. Bounds how far back the turn end and a
    // tool call's update may reach (see `apply_update`). Never set in a replay.
    let mut prompt_start: Option<usize> = None;
    // True from a steer to the end of the turn it was delivered into: the part
    // under construction started at the steer, not at the turn's prompt.
    let mut steered = false;
    let mut seq = 0usize;

    for entry in entries {
        match entry.k {
            EntryKind::Prompt => {
                between_turns = false;
                flush(&mut pending, &mut turns, &mut seq, true);
                let blocks = prompt_blocks(&entry.p);
                // If an earlier non-steer prompt produced no assistant output before
                // a retry resent the exact same prompt (e.g. SilentTurnRecovery
                // after an early process exit or transient failure), coalesce it into
                // the existing trailing user turn instead of rendering two duplicate
                // consecutive user bubbles.
                if !entry.steer
                    && let Some(last) = turns.last_mut()
                    && matches!(last.role, TurnRole::User)
                    && !last.id.contains(":steer:")
                    && last.blocks == blocks
                {
                    last.timestamp = epoch_ms_to_utc(entry.t);
                    steered = false;
                    prompt_start = Some(turns.len() - 1);
                    prompt_just_recorded = true;
                    turn_start_hint = Some(entry.t);
                    user_prose_open = false;
                    continue;
                }
                // A steer is a user message of its own, so it splits the turn
                // like a prompt — the shape Claude Code's history draws, and
                // the live view's — but the turn goes on: same prompt, same
                // turn end.
                let turn_id = if entry.steer {
                    steered = true;
                    format!("acp-{seq}:steer:{seq}")
                } else {
                    steered = false;
                    prompt_start = Some(turns.len());
                    format!("acp-{seq}")
                };
                turns.push(MessageTurn {
                    id: turn_id,
                    role: TurnRole::User,
                    blocks,
                    timestamp: epoch_ms_to_utc(entry.t),
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: None,
                    agent_message_id: None,
                });
                seq += 1;
                prompt_just_recorded = true;
                turn_start_hint = Some(entry.t);
                // A recorded prompt is a COMPLETE message, never a half-streamed
                // one, so nothing may be appended to its trailing block.
                user_prose_open = false;
            }
            EntryKind::TurnEnd => {
                if let Some(p) = pending.as_mut() {
                    // After a steer, the part being closed started at the
                    // steer, while `durationMs` spans the whole turn from its
                    // prompt; the part's own span (`flush`) is the honest one.
                    apply_turn_end(p, &entry.p, !steered);
                    p.last_at_ms = entry.t;
                } else if steered {
                    // Nothing came after the last steer, so the usage and model
                    // the turn end reports go on the part before it — never on
                    // a reply to an earlier prompt.
                    if let Some(last) = turns
                        .iter_mut()
                        .skip(prompt_start.unwrap_or(usize::MAX))
                        .rev()
                        .find(|turn| matches!(turn.role, TurnRole::Assistant))
                    {
                        let (model, usage) = turn_end_model_and_usage(&entry.p);
                        if model.is_some() {
                            last.model = model;
                        }
                        if usage.is_some() {
                            last.usage = usage;
                        }
                    }
                }
                flush(&mut pending, &mut turns, &mut seq, true);
                prompt_just_recorded = false;
                turn_start_hint = None;
                user_prose_open = false;
                between_turns = true;
                steered = false;
                prompt_start = None;
            }
            EntryKind::Update => {
                // Deserialized from a BORROWED `&Value`, not a cloned one: this
                // runs once per recorded chunk, and a long conversation records
                // tens of thousands, so cloning each payload only to drop it a
                // line later was a measurable share of the whole read.
                let Ok(update) = SessionUpdate::deserialize(&entry.p) else {
                    // A transcript written by a newer schema than this build
                    // understands. The raw line stays on disk (it is the ACP
                    // wire format, not an internal type), so a later build can
                    // still read it; skipping is the honest degradation.
                    tracing::debug!("[acp-native] skipping unparsable session update");
                    continue;
                };
                apply_update(
                    update,
                    entry.t,
                    between_turns,
                    prompt_start,
                    &mut pending,
                    &mut turns,
                    &mut seq,
                    &mut prompt_just_recorded,
                    &mut turn_start_hint,
                    &mut user_prose_open,
                    agent_kind,
                    &mut hosted_emitted,
                );
            }
        }
    }
    flush(&mut pending, &mut turns, &mut seq, false);
    attach_latest_context_occupancy(&mut turns, entries);
    turns
}

fn attach_latest_context_occupancy(turns: &mut [MessageTurn], entries: &[TranscriptEntry]) {
    let (used, size) = latest_context_window(entries);
    if used.is_none() && size.is_none() {
        return;
    }
    let Some(last) = turns
        .iter_mut()
        .rev()
        .find(|turn| matches!(turn.role, TurnRole::Assistant))
    else {
        return;
    };
    match last.usage.as_mut() {
        Some(usage) => {
            if usage.context_used.is_none() {
                usage.context_used = used;
            }
            if usage.context_window_max.is_none() {
                usage.context_window_max = size;
            }
        }
        None => {
            last.usage = Some(TurnUsage {
                context_used: used,
                context_window_max: size,
                ..TurnUsage::default()
            });
        }
    }
}

fn flush(
    pending: &mut Option<PendingTurn>,
    turns: &mut Vec<MessageTurn>,
    seq: &mut usize,
    closed: bool,
) {
    let Some(mut p) = pending.take() else { return };
    if !p.has_content {
        return;
    }
    p.blocks.retain_mut(|block| match block {
        ContentBlock::Text { text } => {
            let extracted =
                crate::conversation::extract_and_strip_internal_messages(text, None, None, false);
            *text = extracted.visible_text;
            !text.is_empty()
        }
        _ => true,
    });
    if p.blocks.is_empty() {
        return;
    }
    turns.push(MessageTurn {
        id: format!("acp-{seq}"),
        role: TurnRole::Assistant,
        blocks: p.blocks,
        timestamp: epoch_ms_to_utc(p.started_at_ms),
        usage: p.usage,
        duration_ms: p
            .duration_ms
            .or_else(|| p.last_at_ms.checked_sub(p.started_at_ms)),
        model: p.model,
        completed_at: closed.then(|| epoch_ms_to_utc(p.last_at_ms)),
        agent_message_id: p.agent_message_id,
    });
    *seq += 1;
}

/// Close the open part of a turn with what its turn end reports. `whole_turn`
/// is false when the part started at a steer rather than at the turn's prompt:
/// the recorded duration then spans more than this part and is left out.
fn apply_turn_end(pending: &mut PendingTurn, payload: &serde_json::Value, whole_turn: bool) {
    if whole_turn && let Some(ms) = payload.get("durationMs").and_then(|v| v.as_u64()) {
        pending.duration_ms = Some(ms);
    }
    let (model, usage) = turn_end_model_and_usage(payload);
    if model.is_some() {
        pending.model = model;
    }
    if usage.is_some() {
        pending.usage = usage;
    }
}

/// The model and the usage a turn end reports, when it reports them.
fn turn_end_model_and_usage(payload: &serde_json::Value) -> (Option<String>, Option<TurnUsage>) {
    let model = payload
        .get("model")
        .and_then(|v| v.as_str())
        .filter(|model| !model.is_empty())
        .map(str::to_string);
    let usage = payload.get("usage").and_then(parse_usage);
    (model, usage)
}

/// Read an ACP usage object. Field names follow the `unstable_session_usage`
/// shape, with snake_case accepted as well since agents differ.
fn parse_usage(value: &serde_json::Value) -> Option<TurnUsage> {
    let get = |camel: &str, snake: &str| -> u64 {
        value
            .get(camel)
            .or_else(|| value.get(snake))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    };
    let get_opt = |camel: &str, snake: &str| -> Option<u64> {
        value
            .get(camel)
            .or_else(|| value.get(snake))
            .and_then(|v| v.as_u64())
            .filter(|v| *v > 0)
    };
    let input = get("inputTokens", "input_tokens");
    let output = get("outputTokens", "output_tokens");
    let cache_create = get("cacheCreationInputTokens", "cache_creation_input_tokens");
    let cache_read = get("cacheReadInputTokens", "cache_read_input_tokens");
    let context_used = get_opt("contextUsed", "context_used");
    let context_window_max = get_opt("contextWindowMax", "context_window_max");
    if input == 0
        && output == 0
        && cache_create == 0
        && cache_read == 0
        && context_used.is_none()
        && context_window_max.is_none()
    {
        return None;
    }
    Some(TurnUsage {
        input_tokens: input,
        output_tokens: output,
        cache_creation_input_tokens: cache_create,
        cache_read_input_tokens: cache_read,
        context_used,
        context_window_max,
        ..TurnUsage::default()
    })
}

fn tool_status_str(status: agent_client_protocol::schema::v1::ToolCallStatus) -> Option<String> {
    serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
}

fn tool_kind_str(kind: agent_client_protocol::schema::v1::ToolKind) -> Option<String> {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
}


mod updates;
use updates::*;

#[cfg(test)]
mod tests;
