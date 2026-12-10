//! VibeX AI-Native Event-Driven Automation Engine ("Pulse") domain crate.

pub mod builtin_bot;
pub mod engine;
pub mod filter;
pub mod guard;
pub mod sources;
pub mod temporal;
pub mod validation;
pub mod webhook;

pub use builtin_bot::{
    BUILTIN_LOOK_AROUND_ID, BUILTIN_MEMORY_TIDY_UP_ID, BUILTIN_USAGE_LIMIT_RESUME_ID,
    BuiltinAutomationFileDescriptor, BuiltinBotAutomationKind, BuiltinBotError,
    BuiltinBotRuleBinding, CatchupCandidate, CatchupDisposition, CatchupExecution,
    CoalescedCatchupPlan, CoalescedCatchupPlanner, DAILY_CRON_CATCHUP_GRACE_WINDOW_SECS,
    DEFAULT_AUTOMATION_TIMEZONE, DEFAULT_CATCHUP_GRACE_WINDOW_SECS, DEFAULT_LOOK_AROUND_CRON,
    DEFAULT_LOOK_AROUND_DEDUP_WINDOW_SECS, DEFAULT_MEMORY_TIDY_CRON,
    LOOK_AROUND_AUTO_PAUSE_THRESHOLD, LOOK_AROUND_AUTOMATION_REL_PATH, LOOK_AROUND_RULE_PREFIX,
    LOOK_AROUND_STATE_REL_PATH, LookAroundAutomationConfig, LookAroundExecutionContext,
    LookAroundFailureOutcome, LookAroundRuntimeState, MEMORY_TIDY_UP_AUTOMATION_REL_PATH,
    MEMORY_TIDY_UP_RULE_PREFIX, MemoryTidyUpAutomationConfig, SeenSuggestionRecord,
    SuggestionCandidate, SuggestionFingerprint, USAGE_LIMIT_RESUME_EVENT_TYPE,
    USAGE_LIMIT_RESUME_RULE_PREFIX, UsageLimitResumePlan, catchup_candidate_from_rule,
    classify_builtin_bot_rule, classify_builtin_bot_rule_id,
};
pub use engine::{
    PulseDispatchAction, PulseDispatchPlan, PulseEngine, PulseError, PulseIngestOutcome,
    PulseTemporalTickReport, notify_pulse_temporal, pulse_temporal_wake,
};
pub use filter::{
    FilterEvalOutcome, dry_run_rule, evaluate_condition, evaluate_filter_ast,
    render_callback_payload_text, render_rule_template, render_template, resolve_json_pointer,
};
pub use guard::{
    ChainRateBreaker, DEFAULT_CHAIN_WINDOW_SECS, DEFAULT_MAX_HOP_COUNT,
    DEFAULT_MAX_TRIGGERS_PER_WINDOW, EnvelopeGuardVerdict, GuardError, RateBreakerDecision,
    check_envelope_guard, derive_child_trace, enforce_mandate_origin,
};
pub use sources::{
    CustomSdkEventInput, CustomSdkEventNormalizer, FeishuSourceNormalizer, GitHubSourceNormalizer,
    JiraIssueDigest, JiraPollWatermark, JiraSourceNormalizer, SourceNormalizeError,
};
pub use temporal::{
    ArmedSlaDeadline, InactivitySlaTracker, TemporalError, TemporalEvaluator, TemporalTickOutcome,
    validate_cron_expression,
};
pub use validation::{
    MAX_FILTER_CONDITIONS, REGEX_SIZE_LIMIT_BYTES, compile_bounded_regex, validate_json_pointer,
    validate_rule_spec,
};
pub use webhook::{
    MAX_WEBHOOK_PAYLOAD_BYTES, StandardWebhookHeaders, VerifiedWebhookPayload,
    WEBHOOK_REPLAY_WINDOW_SECS, WEBHOOK_SECRET_PREFIX, WebhookVerifyError, sign_standard_webhook,
    verify_standard_webhook,
};
