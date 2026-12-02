//! In-process multi-agent delegation broker.
//!
//! The parent agent's LLM calls the built-in MCP tool `delegate_to_agent`
//! (exposed by the out-of-process `dimo-mcp` companion). The companion frames
//! the call over a UDS / named pipe to this crate's listener, which hands it to
//! the [`DelegationBroker`]. The broker spawns a fresh child ACP session via the
//! [`spawner::ConnectionSpawner`] trait, tracks it asynchronously, and resolves
//! the parent's tool call when the child's turn completes.
//!
//! Everything the broker touches outside its own state is a trait
//! ([`spawner`], depth/status lookups, meta writer, event emitter) so the core
//! logic unit-tests against mocks without a live agent runtime or database.

pub mod assistant_reply;
pub mod broker;
pub mod depth;
pub mod event_emitter;
pub mod host_features;
pub mod listener;
pub mod lookups;
pub mod meta_writer;
pub mod mode_limit;
pub mod orchestration;
pub mod secret_vault;
pub mod service;
pub mod spawner;
pub mod steering;
pub mod stop_reason;
pub mod token_registry;
pub mod types;

#[cfg(test)]
mod testing;

pub use assistant_reply::AssistantReplyAccumulator;
pub use broker::{DelegationBroker, StatusWait};
pub use event_emitter::{DelegationCompletedEvent, DelegationEventEmitter, DelegationStartedEvent};
pub use host_features::{CollaborationLimits, HostCompanionFeatures};
pub use listener::{DelegationListener, default_socket_path};
pub use lookups::{ChildStatusLookup, ChildStatusRecord, DepthLookup, ParentSessionLookup};
pub use meta_writer::DelegationMetaWriter;
pub use mode_limit::{
    InteractionModeRank, MODE_LIMIT_HEADER, OrchestrationModeLimit, RuntimeModeRank,
};
pub use orchestration::{
    ActivePreparations, ConversationLaunchService, DelegationReactors, McpInvocationContext,
    OrchestrationConfig, OrchestrationError, OrchestrationService, PendingPermissionEntry,
    PendingPermissionStore, RemoteMcpForwarder, SharedRemoteForwarder, conversation_link,
    idempotency_scope_key, install_orchestration_before_turn_hook, is_orchestration_tool,
    orchestration_tool_schemas, run_startup_reconciler, run_startup_reconciler_with_remote,
    spawn_orchestration_reactors,
};
pub use secret_vault::{
    DEFAULT_PENDING_REQUEST_TTL_SECS, DEFAULT_SECRET_FILE_TTL_SECS, DEFAULT_SECRET_REF_TTL_SECS,
    DeliveredSecretField, PendingSecretRequest, PurgeSummary, RevokeSummary,
    SecretResolutionSummary, SecretSubmissionOutcome, SecretVault, SecretVaultConfig,
    SecretVaultError,
};
pub use service::DelegationService;
pub use spawner::{ConnectionSpawner, SpawnerError};
pub use steering::{
    CompanionFeaturePort, FeedbackError, FeedbackNote, FeedbackStatus, InMemoryCompanionFeatures,
    MAX_FEEDBACK_CHARS, NoopCompanionFeatures, PendingQuestion, PendingQuestionWait,
    SharedCompanionFeatures,
};
pub use stop_reason::{
    ResolverEntry, StopClass, classify_stop_reason, outcome_from_turn, process_resolver_event,
};
pub use token_registry::{TokenEntry, TokenFeature, TokenPermissions, TokenRegistry};
pub use types::{
    AgentDelegationDefaults, DelegationConfig, DelegationError, DelegationLink, DelegationMatchKey,
    DelegationOutcome, DelegationPolicySnapshot, DelegationRequest, DelegationScope,
    DelegationSuccess, DelegationTaskReport, DelegationWorkspaceAccess, TaskStatus, TokenUsage,
};
