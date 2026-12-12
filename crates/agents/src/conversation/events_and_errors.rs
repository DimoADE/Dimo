use super::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ConversationInputBlock {
    Text {
        text: String,
    },
    Image {
        uri: String,
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Resource {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
    },
    Protocol {
        content: serde_json::Value,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationPlanEntry {
    pub id: String,
    pub content: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationToolCallPatch {
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output_append: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locations: Option<Vec<ConversationFileLocation>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
    #[serde(default)]
    pub images: Vec<ImageData>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationFileLocation {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationPermissionRequest {
    pub permission_id: String,
    pub request: AgentPermissionRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationPermissionResponse {
    pub response: AgentPermissionResponse,
    #[serde(default)]
    pub auto: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationQuestionRequest {
    pub question_id: String,
    pub prompt: String,
    #[serde(default)]
    pub options: Vec<String>,
    /// Wall-clock time when the agent asked the question. Optional so events
    /// written before this field existed remain readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_at: Option<DateTime<Utc>>,
    /// ACP form-elicitation requested schema (JSON Schema with primitive-typed
    /// properties). When present the frontend renders a structured form; the
    /// plain `options` list is a degraded fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationQuestionResponse {
    /// Human-readable one-line summary shown in the timeline.
    pub answer: String,
    /// Raw accepted form content keyed by property name; `None` for
    /// declined/cancelled answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationFeedbackRequest {
    pub feedback_id: String,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationFeedbackResponse {
    pub rating: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationTerminalPatch {
    pub terminal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_summary: Option<String>,
    #[serde(default)]
    pub output_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    /// Tokens currently in the Agent context window (ACP `UsageUpdate.used`).
    /// This is occupancy, not an input-token count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_used: Option<u64>,
    /// Context-window size reported by the agent (ACP usage `size`), when
    /// provided. None for agents that don't report a window.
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
    /// Model id the Agent named for this usage sample. Missing stays missing
    /// (ADR-0075); never inferred from the Agent kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationFileChange {
    pub path: String,
    pub change_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationFileChangeSummary {
    pub source: String,
    #[serde(default)]
    pub files: Vec<ConversationFileChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// Backend-owned turn-failure taxonomy (ADR-0074). Classification uses
/// protocol codes and structured `data` only — never free-text messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
#[ts(export)]
pub enum ConversationTurnErrorKind {
    Rejected,
    ServiceError,
    RateLimited,
    Cancelled,
    AuthRequired,
    ResourceNotFound,
    SessionResumeUnsupported,
    SessionLoadFailed,
    IdleTimeout,
    ConnectionClosed,
    PromptConflict,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct ConversationError {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<serde_json::Value>,
    #[serde(default)]
    pub kind: ConversationTurnErrorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_usage: Option<crate::AgentPlanUsage>,
}

impl ConversationError {
    pub fn new(
        message: impl Into<String>,
        code: Option<String>,
        raw: Option<serde_json::Value>,
    ) -> Self {
        let message = message.into();
        let kind = classify_turn_error(code.as_deref(), raw.as_ref());
        Self {
            message,
            code,
            raw,
            kind,
            plan_usage: None,
        }
    }

    pub fn is_quota_or_rate_limit(&self) -> bool {
        if self.kind == ConversationTurnErrorKind::RateLimited {
            return true;
        }
        if self
            .code
            .as_deref()
            .is_some_and(|code| BILLING_ERROR_CODES.contains(&code))
        {
            return true;
        }
        if let Some(raw) = self.raw.as_ref()
            && (structured_http_status(raw) == Some(402)
                || structured_error_code(raw)
                    .as_deref()
                    .is_some_and(|code| BILLING_ERROR_CODES.contains(&code)))
        {
            return true;
        }
        false
    }

    pub fn with_cached_plan_usage(mut self, agent_id: Option<&crate::AgentId>) -> Self {
        if self.is_quota_or_rate_limit()
            && let Some(agent_id) = agent_id
        {
            self.plan_usage = crate::cached_plan_usage(agent_id);
        }
        self
    }
}

pub(super) const BILLING_ERROR_CODES: &[&str] = &[
    "insufficient_balance",
    "insufficient_quota",
    "insufficient_credit",
    "insufficient_credits",
    "credit_balance_too_low",
    "billing_hard_limit_reached",
    "payment_required",
    "quota_exceeded",
];

pub(super) const UNAVAILABLE_ERROR_CODES: &[&str] = &[
    "model_not_found",
    "model_unavailable",
    "service_unavailable",
    "temporarily_unavailable",
    "no_available_channel",
];

/// Classify a turn failure from protocol/host evidence only.
///
/// `code` is the ACP/JSON-RPC or host-produced code. `raw` is `acp::Error.data`
/// or a host-built object. Message text is never consulted (ADR-0058 / ADR-0074).
pub fn classify_turn_error(
    code: Option<&str>,
    raw: Option<&serde_json::Value>,
) -> ConversationTurnErrorKind {
    if let Some(raw) = raw {
        let status = structured_http_status(raw);
        let raw_code = structured_error_code(raw);
        if status == Some(429) || structured_rate_limited(raw) {
            return ConversationTurnErrorKind::RateLimited;
        }
        if status == Some(402)
            || raw_code
                .as_deref()
                .is_some_and(|c| BILLING_ERROR_CODES.contains(&c))
        {
            return ConversationTurnErrorKind::Rejected;
        }
        if structured_auth_failed(raw) {
            return ConversationTurnErrorKind::AuthRequired;
        }
        if status.is_some_and(|s| (500..600).contains(&s))
            || raw_code
                .as_deref()
                .is_some_and(|c| UNAVAILABLE_ERROR_CODES.contains(&c))
        {
            return ConversationTurnErrorKind::ServiceError;
        }
    }
    match code {
        Some("invalid_request" | "invalid_params") => ConversationTurnErrorKind::Rejected,
        Some(c) if BILLING_ERROR_CODES.contains(&c) => ConversationTurnErrorKind::Rejected,
        Some("internal_error") => ConversationTurnErrorKind::ServiceError,
        Some(c) if UNAVAILABLE_ERROR_CODES.contains(&c) => ConversationTurnErrorKind::ServiceError,
        Some("request_cancelled" | "cancelled") => ConversationTurnErrorKind::Cancelled,
        Some("auth_required") => ConversationTurnErrorKind::AuthRequired,
        Some("resource_not_found") => ConversationTurnErrorKind::ResourceNotFound,
        Some("session_resume_unsupported") => ConversationTurnErrorKind::SessionResumeUnsupported,
        Some(
            "session_load_failed" | "session_archived" | "session_busy" | "session_unavailable",
        ) => ConversationTurnErrorKind::SessionLoadFailed,
        Some("acp_session_not_bound") => ConversationTurnErrorKind::Unknown,
        Some("idle_timeout") => ConversationTurnErrorKind::IdleTimeout,
        Some("connection_closed" | "agent_connection_lost") => {
            ConversationTurnErrorKind::ConnectionClosed
        }
        Some("prompt_conflict") => ConversationTurnErrorKind::PromptConflict,
        _ => ConversationTurnErrorKind::Unknown,
    }
}

pub(super) fn structured_http_status(raw: &serde_json::Value) -> Option<u16> {
    raw.get("http_status")
        .or_else(|| raw.get("status"))
        .and_then(serde_json::Value::as_u64)
        .and_then(|status| u16::try_from(status).ok())
}

pub(super) fn structured_error_code(raw: &serde_json::Value) -> Option<String> {
    let err = raw.get("error");
    ["errorKind", "error_kind", "error_code", "code", "type"]
        .into_iter()
        .find_map(|key| raw.get(key))
        .or_else(|| err.and_then(|e| e.get("code").or_else(|| e.get("type"))))
        .and_then(serde_json::Value::as_str)
        .map(str::to_ascii_lowercase)
}

pub(super) fn structured_rate_limited(raw: &serde_json::Value) -> bool {
    raw.get("rate_limited").and_then(serde_json::Value::as_bool) == Some(true)
        || raw
            .get("retry_after_ms")
            .and_then(serde_json::Value::as_u64)
            .is_some()
        || raw
            .get("retry_after")
            .and_then(serde_json::Value::as_u64)
            .is_some()
}

pub(super) fn structured_auth_failed(raw: &serde_json::Value) -> bool {
    structured_http_status(raw) == Some(401)
        || matches!(
            raw.get("errorKind")
                .or_else(|| raw.get("error_kind"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("authentication_failed" | "auth_required" | "unauthorized")
        )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum TurnBlockedReason {
    Permission { permission_id: String },
    Question { question_id: String },
    Authentication { message: String },
    Other { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum SessionRecoveryStrategy {
    Loaded,
    Resumed,
    CreatedNewSession,
    Rebound,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum SessionLoadFailureReason {
    ResourceNotFound,
    AuthenticationRequired {
        message: String,
    },
    Unsupported,
    SessionArchived {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_command: Option<String>,
    },
    SessionBusy,
    SessionUnavailable,
    Other {
        message: String,
    },
}

impl SessionLoadFailureReason {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ResourceNotFound => "resource_not_found",
            Self::AuthenticationRequired { .. } => "auth_required",
            Self::Unsupported => "session_resume_unsupported",
            Self::SessionArchived { .. } => "session_archived",
            Self::SessionBusy => "session_busy",
            Self::SessionUnavailable => "session_unavailable",
            Self::Other { .. } => "session_load_failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
#[ts(export)]
pub enum ConversationAgentConnectionStatus {
    Connecting,
    Ready,
    Recovering,
    Error,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationDelegation {
    pub delegation_id: String,
    pub parent_tool_call_id: String,
    pub child_conversation_id: Uuid,
    #[serde(alias = "agent_type")]
    pub agent_id: AgentId,
    pub task_preview: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ConversationDelegationResult {
    Ok {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_preview: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    Err {
        error: ConversationError,
    },
}

/// Durable reference to one Artifact revision. The file remains the content
/// source of truth; this event payload intentionally carries no file bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationArtifactReference {
    pub artifact_id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub relative_path: String,
    pub media_type: String,
    pub content_hash: String,
    pub revision: u64,
    pub plugin_id: String,
    pub plugin_version: String,
    pub provider_id: String,
    pub tool_lock_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationArtifactPreviewReference {
    pub artifact_id: Uuid,
    pub provider_id: String,
    pub lease_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
#[allow(clippy::large_enum_variant)]
pub enum ConversationEvent {
    ConversationCreated {
        title: Option<String>,
    },
    ConversationInput {
        event: ConversationInputEvent,
    },
    ConversationSteering {
        event: ConversationSteeringEvent,
    },
    DeliveryChannelLatched {
        from: DeliveryChannel,
        to: DeliveryChannel,
    },
    UserSubmittedFeedback {
        note_id: Uuid,
        operation_id: Uuid,
        text: String,
        turn_id: Option<Uuid>,
    },
    UserFeedbackDelivered {
        note_id: Uuid,
        delivered_at: DateTime<Utc>,
    },
    UserFeedbackExpired {
        note_id: Uuid,
    },
    UserFeedbackSalvaged {
        note_id: Uuid,
        input_id: Uuid,
        operation_id: Uuid,
    },
    UserFeedbackDismissed {
        note_id: Uuid,
        operation_id: Uuid,
    },
    ConversationRelationCreated {
        relation_id: Uuid,
        parent_conversation_id: Uuid,
        child_conversation_id: Uuid,
        relation_kind: ConversationRelationKind,
        visibility: ConversationRelationVisibility,
        metadata: serde_json::Value,
    },
    AgentBindingStarted {
        #[serde(alias = "agent_type")]
        agent_id: AgentId,
        working_dir: String,
    },
    AgentBindingReady {
        acp_session_id: String,
        capabilities: AcpCapabilitySnapshot,
    },
    AgentBindingRecovered {
        strategy: SessionRecoveryStrategy,
        /// Previous Agent ACP id when this recovery minted a new thread in the
        /// same Conversation (Codeg `continues_from`). UI history stays one
        /// chain; the live binding is the new id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        continues_from: Option<String>,
    },
    AgentBindingRecoveryFailed {
        reason: String,
    },
    AgentBindingLoadFailed {
        reason: SessionLoadFailureReason,
    },
    AgentConnectionStatusChanged {
        status: ConversationAgentConnectionStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default)]
        bound: bool,
    },
    RequestActivityChanged {
        activity: crate::request_status::RequestActivity,
    },
    UserTurnCreated {
        blocks: Vec<ConversationInputBlock>,
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            alias = "pluginActions"
        )]
        workflow_refs: Vec<ConversationWorkflowRef>,
        #[serde(default)]
        visibility: ConversationInputVisibility,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        internal_event_kind: Option<String>,
    },
    UserTurnQueued,
    UserTurnStarted,
    AssistantTextDelta {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    AssistantReasoningDelta {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    AssistantContentAppended {
        block: ContentBlock,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    PlanUpdated {
        entries: Vec<ConversationPlanEntry>,
    },
    ToolCallUpsert {
        tool_call: ConversationToolCallPatch,
    },
    PermissionRequested {
        request: ConversationPermissionRequest,
    },
    PermissionResponded {
        permission_id: String,
        response: ConversationPermissionResponse,
    },
    QuestionRequested {
        request: ConversationQuestionRequest,
    },
    QuestionResponded {
        question_id: String,
        response: ConversationQuestionResponse,
    },
    FeedbackRequested {
        request: ConversationFeedbackRequest,
    },
    FeedbackSubmitted {
        feedback_id: String,
        response: ConversationFeedbackResponse,
    },
    TerminalUpdated {
        terminal: ConversationTerminalPatch,
    },
    UsageUpdated {
        usage: ConversationUsage,
    },
    FileChangeSummaryUpdated {
        summary: ConversationFileChangeSummary,
    },
    ArtifactRevisionRecorded {
        artifact: ConversationArtifactReference,
    },
    ArtifactPreviewOpened {
        preview: ConversationArtifactPreviewReference,
    },
    ArtifactPreviewClosed {
        preview: ConversationArtifactPreviewReference,
    },
    ArtifactPreviewFailed {
        artifact_id: Uuid,
        provider_id: String,
        message: String,
    },
    TurnBlocked {
        reason: TurnBlockedReason,
    },
    TurnCompleted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<String>,
    },
    TurnFailed {
        error: ConversationError,
    },
    TurnCancelled {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The host process died while this turn was in-flight (crash / kill / restart),
    /// so its generation is unrecoverable. The fourth terminal turn state — distinct
    /// from `TurnFailed` (agent error) and `TurnCancelled` (user request). Only the
    /// startup recovery coordinator appends this; it is never auto-retried. See
    /// ADR-0001.
    TurnInterrupted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    SessionModeUpdated {
        current: Option<String>,
        modes: Vec<AgentSessionMode>,
    },
    SessionConfigOptionsUpdated {
        options: Vec<AgentSessionConfigOption>,
    },
    SessionConfigStale {
        stale: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    PromptCapabilitiesUpdated {
        capabilities: AgentPromptCapabilities,
    },
    AvailableCommandsUpdated {
        commands: Vec<AgentAvailableCommand>,
    },
    /// Agent-owned ACP session metadata. This must not mutate the Dimo
    /// conversation id or imply that the two identity domains are equivalent.
    AgentSessionInfoUpdated {
        patch: serde_json::Value,
    },
    DelegationStarted {
        delegation: ConversationDelegation,
    },
    DelegationCompleted {
        delegation_id: String,
        result: ConversationDelegationResult,
    },
    RawDiagnosticRecorded {
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<serde_json::Value>,
    },
    AnnouncementsUpdated {
        #[serde(default)]
        generation: u64,
        notices: Vec<ConversationSessionNotice>,
    },
    SessionGoalUpdated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actions: Option<Vec<String>>,
    },
    AsyncTasksUpdated {
        tasks: Vec<crate::AsyncTaskRecord>,
    },
    PromptSuggestionUpdated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suggestion: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationEventEnvelope {
    pub id: Uuid,
    pub conversation_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<Uuid>,
    pub sequence: i64,
    pub source: String,
    pub event: ConversationEvent,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationPermissionView {
    pub permission_id: String,
    pub title: Option<String>,
    pub status: String,
    /// Raw ACP permission detail (tool call info — e.g. file_edit diff, command,
    /// locations). Drives the in-card preview. `None` when the agent sent none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    /// The selectable permission options (Allow / Allow-always / Reject …) the
    /// user picks from to answer the request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<AgentPermissionOption>,
    /// Authoritative backend approval revision echoed back as `expected_revision`
    /// when the user submits a decision (docs/specs/agent-driver-engine.md §3.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationTerminalView {
    pub terminal_id: String,
    pub command: Option<String>,
    pub status: String,
    pub output_summary: Option<String>,
    pub output_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationErrorView {
    pub turn_id: Option<Uuid>,
    pub error: ConversationError,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationSessionNotice {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub severity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announcement_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ConversationNoticeAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_status: Option<crate::request_status::ConversationConnectionStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_status: Option<crate::request_status::ConversationRequestStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ConversationNoticeAction {
    UpdateAgent {
        agent_id: AgentId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback_url: Option<String>,
    },
    OpenUrl {
        url: String,
        label: String,
    },
    CopyCommand {
        command: String,
        label: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConversationDelegationView {
    pub delegation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_conversation_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_preview: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ConversationDelegationResult>,
}

