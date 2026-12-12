//! Unified conversation transcript model.
//!
//! This is the single data vocabulary that both the live (ACP event) stream and
//! the persisted (agent session-file parse) transcript converge on, so the
//! frontend renderer never has to branch on whether a turn is live. A turn is
//! the atomic, role-homogeneous unit; its ordered `blocks` carry the content.
//!
//! The Rust types in this module are Dimo-authored for the event-sourced
//! conversation architecture.

use api_types::AgentKind;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::{
    AgentId,
    events::{
        AgentAvailableCommand, AgentSessionConfigOption, AgentSessionConfigOverride,
        AgentSessionMode,
    },
    permissions::{AgentPermissionOption, AgentPermissionRequest, AgentPermissionResponse},
};

/// Role of a conversation turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
#[ts(export)]
pub enum TurnRole {
    User,
    Assistant,
    System,
}

/// Auditable identity of a plugin-owned workflow selected for a conversation turn.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
#[ts(export)]
pub struct ConversationWorkflowRef {
    pub plugin_id: String,
    #[serde(rename = "workflowId", alias = "actionId")]
    pub workflow_id: String,
}

/// Canonical, protocol-neutral input persisted before any Agent transport call.
/// Runtime-specific prompt blocks are derived only when the input is dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ContinuationPolicy {
    Portable,
    Fresh,
}

/// Visibility of a submitted conversation input in user-facing timelines and previews.
/// `InternalEvent` wakes the agent (and is durably recorded in `conversation_events`)
/// without rendering a visible user bubble in `conversation_timeline_rows`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ConversationInputVisibility {
    #[default]
    User,
    InternalEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
#[ts(export)]
pub struct ConversationInputPayload {
    /// Missing preserves the existing same-Agent/rebind behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub continuation_policy: Option<ContinuationPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expected_binding_revision: Option<u64>,
    pub agent_id: AgentId,
    pub workspace_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_profile_id: Option<serde_json::Value>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_override: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_overrides: Vec<AgentSessionConfigOverride>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        alias = "pluginActions"
    )]
    pub workflow_refs: Vec<ConversationWorkflowRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_refs: Vec<ConversationFileRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internal_prompt_contributions: Vec<InternalPromptBlock>,
    /// Space-originated turn: agent prompt is `text`, the session bubble is
    /// `display_text`, and this origin labels the sender for group member
    /// sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collaboration_origin: Option<CollaborationSpaceOrigin>,
    /// Selected provider instance (`provider_instances.instance_id`) for multi-instance routing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider_instance_id: Option<String>,
    /// Whether this input renders a user bubble in the timeline or is a silent internal wake.
    #[serde(default)]
    #[ts(as = "Option<ConversationInputVisibility>", optional)]
    pub visibility: ConversationInputVisibility,
    /// Structured discriminator for `visibility == InternalEvent` (e.g. `google_setup_wake`,
    /// `needs_you_resolved`, `worker_settled`, `pulse_automation`, `bootstrap`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub internal_event_kind: Option<String>,
}

/// Who posted a collaboration-space delivery that became this conversation
/// input. Persisted on the payload and mirrored onto the user-turn protocol
/// block so the session timeline can show the sender.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
#[ts(export)]
pub struct CollaborationSpaceOrigin {
    pub space_id: String,
    /// `"group"` or `"dm"`.
    pub thread_kind: String,
    /// `"user"` or `"member"`.
    pub sender_kind: String,
    pub sender_nickname: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_member_id: Option<String>,
}

/// Implicit context block contributed by a plugin (`beforeTurn` hook or prompt context
/// contributor). Injected into the Agent prompt under `<dimo-plugin-context>` while kept
/// completely invisible in the user-facing `UserTurnCreated` timeline blocks.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
#[ts(export)]
pub struct InternalPromptBlock {
    pub plugin_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
}

/// Maximum total UTF-8 byte size for all `internal_prompt_contributions` combined in a
/// single turn (16 KiB).
pub const MAX_INTERNAL_PROMPT_CONTRIBUTIONS_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
#[ts(export)]
pub struct ConversationFileRef {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
}

/// Input lifecycle facts stored in the Conversation Event Log. The queue table is
/// a rebuildable claim/read projection of these events, never a second authority.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ConversationInputEvent {
    Submitted {
        input_id: Uuid,
        operation_id: Uuid,
        revision: u64,
        sort_key: i64,
        payload_digest: String,
        payload: ConversationInputPayload,
        principal: serde_json::Value,
    },
    Updated {
        input_id: Uuid,
        revision: u64,
        payload_digest: String,
        payload: ConversationInputPayload,
    },
    Reordered {
        input_id: Uuid,
        revision: u64,
        sort_key: i64,
    },
    Claimed {
        input_id: Uuid,
        claim_token: Uuid,
        claim_deadline: DateTime<Utc>,
    },
    ClaimReleased {
        input_id: Uuid,
        claim_token: Uuid,
    },
    Dispatched {
        input_id: Uuid,
        claim_token: Uuid,
        turn_id: Uuid,
    },
    Cancelled {
        input_id: Uuid,
        revision: u64,
    },
}

/// Execution strategy used to deliver a steering request to a running session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ConversationSteeringDeliveryMode {
    Native,
    InterruptRestart,
}

/// Durable lifecycle for one attempt to inject guidance into an active Turn.
/// A requested record is never retried automatically: after an ambiguous
/// disconnect it settles as `Unknown`, preserving at-most-once semantics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ConversationSteeringEvent {
    Requested {
        steering_id: Uuid,
        operation_id: Uuid,
        expected_turn_id: Uuid,
        payload_digest: String,
        blocks: Vec<ConversationInputBlock>,
        principal: serde_json::Value,
    },
    Accepted {
        steering_id: Uuid,
        expected_turn_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        delivery_mode: Option<ConversationSteeringDeliveryMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        restarted_turn_id: Option<Uuid>,
    },
    Rejected {
        steering_id: Uuid,
        expected_turn_id: Uuid,
        code: String,
        message: String,
    },
    Unknown {
        steering_id: Uuid,
        expected_turn_id: Uuid,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ConversationRelationKind {
    Delegation,
    Fork,
    WorkflowStep,
    /// A durable conversation created from a role or directly. Navigation only:
    /// parent exit does not cancel it, and it has no delegation call id.
    Spawned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ConversationRelationVisibility {
    Visible,
    Hidden,
}

/// One category slice of a provider-reported context window breakdown
/// (for example Claude Code's `getContextUsage({ detail: 'summary' })`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ContextUsageCategory {
    pub name: String,
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
}

/// Parse provider-reported context category breakdowns from a JSON array.
pub fn parse_context_categories(value: &serde_json::Value) -> Vec<ContextUsageCategory> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(name) = item
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let Some(tokens) = item.get("tokens").and_then(|v| {
            v.as_u64().or_else(|| {
                v.as_f64()
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .map(|n| n.round() as u64)
            })
        }) else {
            continue;
        };
        let deferred = item
            .get("deferred")
            .or_else(|| item.get("isDeferred"))
            .or_else(|| item.get("is_deferred"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        out.push(ContextUsageCategory {
            name: name.to_string(),
            tokens,
            deferred,
        });
    }
    out
}

/// Merge context estimation status and provider breakdown categories across
/// incremental usage updates within a turn.
pub fn merge_context_metadata(
    existing_used: Option<u64>,
    existing_estimated: Option<bool>,
    existing_categories: &[ContextUsageCategory],
    incoming_used: Option<u64>,
    incoming_estimated: Option<bool>,
    incoming_categories: &[ContextUsageCategory],
) -> (Option<bool>, Vec<ContextUsageCategory>) {
    if !incoming_categories.is_empty() {
        return (
            incoming_estimated.or(Some(false)),
            incoming_categories.to_vec(),
        );
    }
    let occupancy_changed = incoming_used.is_some() && incoming_used != existing_used;
    if occupancy_changed {
        return (incoming_estimated, Vec::new());
    }
    let merged_estimated = match incoming_estimated {
        Some(false) => Some(false),
        Some(true) => {
            if existing_estimated == Some(false) {
                Some(false)
            } else {
                Some(true)
            }
        }
        None => existing_estimated,
    };
    (merged_estimated, existing_categories.to_vec())
}

/// Token accounting for a single turn.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TurnUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    /// Tokens currently in the Agent context window (ACP `UsageUpdate.used`).
    /// Occupancy, not an input-token count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_used: Option<u64>,
    /// Context-window size reported by the agent (ACP usage `size`), when
    /// provided. None for agents/transcripts that don't report a window.
    #[serde(default)]
    pub context_window_max: Option<u64>,
    /// `true` when `context_used` was estimated from the last response rather
    /// than reported directly by the agent runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_estimated: Option<bool>,
    /// Provider-reported context category breakdown (e.g. Claude `getContextUsage`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_categories: Vec<ContextUsageCategory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_currency: Option<String>,
}

/// A base64-encoded image payload referenced by image content blocks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImageData {
    pub data: String,
    pub mime_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub height: Option<u32>,
}

/// One tool invocation recorded inside a delegated sub-agent run. Named to avoid
/// colliding with the live ACP `AgentToolCall` in the flat generated TS scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SubAgentToolCall {
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_preview: Option<String>,
    pub is_error: bool,
}

/// Aggregated execution stats for a delegated sub-agent, attached to the parent
/// tool's `tool_result` block.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentExecutionStats {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tool_use_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines_added: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines_removed: Option<u32>,
    #[serde(default)]
    pub tool_calls: Vec<SubAgentToolCall>,
}

/// One ordered piece of a turn. Both the live stream and the parsed transcript
/// produce this vocabulary, so rendering is uniform.
///
/// Note: permission requests and ask-user questions are transient connection
/// state (rendered above the composer), not transcript blocks. Per-turn usage
/// lives on [`MessageTurn::usage`], not in a block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Thinking {
        text: String,
    },
    Image {
        data: String,
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        height: Option<u32>,
    },
    /// First-class image generation (codex-acp). `image` is `None` while the
    /// generation is still in flight.
    ImageGeneration {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revised_prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<ImageData>,
    },
    ToolUse {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
        tool_name: String,
        /// Last status reported by the Agent. Older events may omit it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        /// ACP tool-call kind (`execute`/`read`/`edit`/`search`/`fetch`/…),
        /// preserved so the frontend can route to the right card even when the
        /// agent's title is free-form prose.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_preview: Option<String>,
        /// Free-form metadata (e.g. delegation binding).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta: Option<serde_json::Value>,
        /// Images returned by the tool call, such as files inspected by an
        /// Agent image-viewing tool.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ImageData>,
        /// Wall-clock start from the first tool-call event. Missing stays missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_at: Option<DateTime<Utc>>,
        /// Wall-clock end from the terminal tool-call event.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended_at: Option<DateTime<Utc>>,
    },
    ToolResult {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_preview: Option<String>,
        is_error: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_stats: Option<AgentExecutionStats>,
    },
    /// First-class plan/todo checklist (e.g. Claude `TodoWrite`, Codex
    /// `update_plan`). Parsed from the tool input so the renderer can show a
    /// dedicated checklist instead of a generic tool card.
    Plan {
        entries: Vec<PlanEntry>,
    },
    Resource {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// Lossless stand-in for protocol-only content (audio, embedded resource,
    /// resource-link, or a future ACP block). Not executable.
    Protocol {
        content: serde_json::Value,
    },
}

/// One step in a [`ContentBlock::Plan`] checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanEntry {
    pub content: String,
    /// Normalized: `pending` | `in_progress` | `completed`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

/// The atomic rendered unit of a conversation: one role's contiguous output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MessageTurn {
    pub id: String,
    pub role: TurnRole,
    pub blocks: Vec<ContentBlock>,
    pub timestamp: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TurnUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Wall-clock end of the turn (NOT `timestamp + duration_ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    /// Agent-stamped message id from ACP chunks, used to name a historical
    /// `session/fork` cut. Absent when the adapter never labelled the bubble.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_message_id: Option<String>,
}

/// Session-level rollups derived from a transcript.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionStats {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_usage: Option<TurnUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    pub total_duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_used_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_usage_percent: Option<f64>,
}

/// File-derived summary of a parsed conversation (the agent CLI session file is
/// the source of truth for history; the DB only stores metadata, added in a
/// later phase as `DbConversationSummary`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationSummary {
    pub id: String,
    pub agent_type: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    pub message_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_tool_use_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_call_id: Option<String>,
}

/// A fully parsed conversation: summary + ordered turns + rollup stats.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationDetail {
    pub summary: ConversationSummary,
    pub turns: Vec<MessageTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_stats: Option<SessionStats>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default)]
#[ts(export)]
pub struct AgentPromptCapabilities {
    pub text: bool,
    pub image: bool,
    pub audio: bool,
    pub resource: bool,
    pub resource_link: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AcpAuthenticationObservationSnapshot {
    pub state: crate::AuthenticationObservationState,
    pub method: crate::AuthenticationMethod,
    pub source: crate::AuthenticationSource,
    pub observed_at: String,
    pub capability_generation: u64,
    pub draft_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
}

impl From<crate::AuthenticationObservation> for AcpAuthenticationObservationSnapshot {
    fn from(observation: crate::AuthenticationObservation) -> Self {
        Self {
            state: observation.state,
            method: observation.method,
            source: observation.source,
            observed_at: observation.observed_at.to_rfc3339(),
            capability_generation: observation.capability_generation,
            draft_revision: observation.draft_revision.to_string(),
            diagnostic_code: observation.diagnostic_code,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DeliveryChannel {
    #[default]
    None,
    Native,
    Pull,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(default)]
#[ts(export)]
pub struct AcpCapabilitySnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    pub prompt: AgentPromptCapabilities,
    pub load_session: bool,
    pub resume_session: bool,
    pub close_session: bool,
    pub fork_session: bool,
    pub list_sessions: bool,
    pub delete_session: bool,
    /// Negotiated support for native `_session/steering`. True only when the
    /// adapter advertised the RPC, the agent has a `promptRequired` policy,
    /// and `initialize.agent_info.version` meets the floor. Codex never
    /// qualifies: it advertises steering with an empty `promptRequired` set.
    pub steering: bool,
    /// Per-session mid-turn delivery channel. Host-synthesized, never guessed
    /// from Agent identity. `none` when this session has neither native steering
    /// nor an injected `check_user_feedback` tool.
    #[serde(default)]
    pub delivery_channel: DeliveryChannel,
    pub terminal: bool,
    pub additional_directories: bool,
    pub filesystem_requests: bool,
    /// V1 `session/new` stdio MCP servers are the protocol baseline, not an
    /// Agent-identity exception. HTTP/SSE remain independently advertised.
    pub mcp_stdio: bool,
    pub mcp_http: bool,
    pub mcp_sse: bool,
    pub auth_logout: bool,
    pub auth_status: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authentication: Option<AcpAuthenticationObservationSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_meta: Option<serde_json::Value>,
    #[serde(default)]
    pub modes: Vec<AgentSessionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_mode: Option<String>,
    #[serde(default)]
    pub config_options: Vec<AgentSessionConfigOption>,
    #[serde(default)]
    pub available_commands: Vec<AgentAvailableCommand>,
}

impl AcpCapabilitySnapshot {
    pub fn accepts_session_mcp_servers(&self) -> bool {
        self.mcp_stdio || self.mcp_http || self.mcp_sse
    }
}


mod events_and_errors;
pub use events_and_errors::*;

#[path = "../conversation_wire.rs"]
mod wire;
pub use wire::*;

#[cfg(test)]
#[path = "../conversation_tests.rs"]
mod event_sourced_tests;

#[cfg(test)]
mod error_classification_tests;
