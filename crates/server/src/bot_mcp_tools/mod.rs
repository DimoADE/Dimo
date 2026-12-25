//! Bot v2 MCP tool family (18 tools) with strict role/scope and cross-bot isolation
//! (ADR-0094, ADR-0095, ADR-0096, `docs/specs/dimo-bot-v2.md`).

use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    str::FromStr,
    sync::{Arc, RwLock},
};

use api_types::{
    bot_v2::{
        BotConnectorOffer, BotConnectorOfferRecord, BotHostEvent, BotInteractionOrigin,
        BotItemPriority, BotItemSourceKind, BotItemStatus, BotWorkerCompletionWake,
        BotWorktreeStrategy, ConnectorAccountStatus, ConnectorBindingKind, ConnectorOwnerKind,
        CreateBotItemRequest, DispatchWorkerRequest, UpdateBotItemRequest,
    },
    pulse::{
        BotConversationScope, BotMailboxPolicy, EventSourceKind, GateFilterAst, MandateOrigin,
        PresetOrchestratorKind, PulseEvalMode, PulseRuleSpec, PulseRuleView, PulseTargetSpec,
        PulseTaskKind, PulseTaskLifecycleState, PulseTaskMeta, PulseTemporalSpec,
    },
};
use bots::{
    BotConnectorService, BotError, BotHomeService, BotItemService, BotMemoryService,
    BotWorkerOrchestrator,
    home::{MEMORY_ARCHIVE_FILE, MEMORY_FILE, MEMORY_JOURNAL_DIR, MEMORY_TOPICS_DIR, SOUL_FILE},
    items::BotItemListQuery,
    memory::{
        BUILTIN_LOOK_AROUND_ID, BUILTIN_MEMORY_TIDY_UP_ID, BotMemoryStore, MEMORY_HARD_LINE_CAP,
        MEMORY_SOFT_LINE_CAP, MemorySearchHit, ReaddGuard, UpdateBotAutomationPatch,
        fence_memory_for_prompt, validate_safe_slug,
    },
};
use chrono::Utc;
use db::models::pulse::ensure_pulse_schema;
use delegation::{TokenPermissions, mode_limit::OrchestrationModeLimit};
use serde_json::{Value, json};
use tokio::sync::RwLock as AsyncRwLock;
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;

/// `HostEventBus` channel name for Bot v2 push events (`BotHostEvent`).
pub use crate::host::events::BOT_V2_HOST_EVENT;
/// Canonical Bot v2 MCP tool names, read-only tool list, and strict JSON schemas
/// shared between Host (`server`) and `dimo-mcp`.
pub use delegation_proto::{
    BOT_V2_READ_ONLY_TOOLS, BOT_V2_TOOL_NAMES, bot_v2_tool_schemas, is_bot_v2_tool,
};

/// Scope strings enforced by least-privilege `bot_coordinator_scopes()` and `bot_worker_scopes()`.
pub const SCOPE_BOT_ITEM_READ: &str = "bot.item.read";
pub const SCOPE_BOT_ITEM_WRITE: &str = "bot.item.write";
pub const SCOPE_BOT_WORKER_DISPATCH: &str = "bot.worker.dispatch";
pub const SCOPE_BOT_WORKER_READ: &str = "bot.worker.read";
pub const SCOPE_BOT_WORKER_SELF_INSPECT: &str = "bot.worker.self_inspect";
pub const SCOPE_BOT_WORKER_CONTROL: &str = "bot.worker.control";
pub const SCOPE_BOT_TOPOLOGY_READ: &str = "bot.topology.read";
pub const SCOPE_BOT_CONNECTOR_OFFER: &str = "bot.connector.offer";
pub const SCOPE_BOT_MEMORY_READ: &str = "bot.memory.read";
pub const SCOPE_BOT_MEMORY_WRITE: &str = "bot.memory.write";
pub const SCOPE_BOT_AUTOMATION_READ: &str = "bot.automation.read";
pub const SCOPE_BOT_AUTOMATION_WRITE: &str = "bot.automation.write";

/// Returns the required scope string for a Bot v2 MCP tool.
pub fn required_scope_for_bot_tool(tool_name: &str) -> Option<&'static str> {
    match tool_name {
        "bot_item_create" | "bot_item_update" => Some(SCOPE_BOT_ITEM_WRITE),
        "bot_item_list" => Some(SCOPE_BOT_ITEM_READ),
        "worker_dispatch" | "worker_batch_dispatch" => Some(SCOPE_BOT_WORKER_DISPATCH),
        "worker_inspect" => Some(SCOPE_BOT_WORKER_READ),
        "worker_steer" | "worker_cancel" | "worker_respond" => Some(SCOPE_BOT_WORKER_CONTROL),
        "workspace_topology" => Some(SCOPE_BOT_TOPOLOGY_READ),
        "connector_offer" | "google_setup_control" => Some(SCOPE_BOT_CONNECTOR_OFFER),
        "memory_read" | "memory_search" => Some(SCOPE_BOT_MEMORY_READ),
        "memory_write" => Some(SCOPE_BOT_MEMORY_WRITE),
        "bot_automation_list" => Some(SCOPE_BOT_AUTOMATION_READ),
        "bot_automation_upsert" | "bot_automation_delete" => Some(SCOPE_BOT_AUTOMATION_WRITE),
        _ => None,
    }
}

/// Session role bound to an authenticated Bot MCP caller token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotMcpCallerRole {
    /// Bot Coordinator running in `Bot Home` (`<data_dir>/bots/<bot_id>/`).
    Coordinator,
    /// Dispatched Bot Worker running a scoped task in a project worktree or remote host.
    Worker,
}

/// Authenticated Bot identity claims derived strictly from the Host session token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotMcpCallerClaims {
    pub bot_id: String,
    pub role: BotMcpCallerRole,
    pub worker_run_id: Option<String>,
    /// Explicit escape hatch for nested worker fan-out; defaults to `false`.
    pub allow_worker_fanout: bool,
    pub worker_connector_grants: Vec<String>,
    pub mode_limit: OrchestrationModeLimit,
    /// Authoritative room/surface origin (`BotDm` or `GroupChat`) of the active session.
    pub origin: Option<BotInteractionOrigin>,
}

impl BotMcpCallerClaims {
    pub fn coordinator(bot_id: impl Into<String>) -> Self {
        Self {
            bot_id: bot_id.into(),
            role: BotMcpCallerRole::Coordinator,
            worker_run_id: None,
            allow_worker_fanout: true,
            worker_connector_grants: Vec::new(),
            mode_limit: OrchestrationModeLimit::default(),
            origin: None,
        }
    }

    pub fn worker(
        bot_id: impl Into<String>,
        worker_run_id: impl Into<String>,
        worker_connector_grants: Vec<String>,
    ) -> Self {
        Self {
            bot_id: bot_id.into(),
            role: BotMcpCallerRole::Worker,
            worker_run_id: Some(worker_run_id.into()),
            allow_worker_fanout: false,
            worker_connector_grants,
            mode_limit: OrchestrationModeLimit::approval_required(),
            origin: None,
        }
    }

    pub fn with_worker_fanout(mut self, allow: bool) -> Self {
        self.allow_worker_fanout = allow;
        self
    }

    pub fn with_mode_limit(mut self, mode_limit: OrchestrationModeLimit) -> Self {
        self.mode_limit = mode_limit;
        self
    }

    pub fn with_origin(mut self, origin: BotInteractionOrigin) -> Self {
        self.origin = Some(origin);
        self
    }

    pub fn is_worker(&self) -> bool {
        self.role == BotMcpCallerRole::Worker
    }
}

/// Thread-safe registry mapping per-session Bearer tokens and conversation IDs
/// to authenticated [`BotMcpCallerClaims`].
#[derive(Debug, Default)]
pub struct BotSessionTokenRegistry {
    by_token: RwLock<HashMap<String, BotMcpCallerClaims>>,
    by_conversation: RwLock<HashMap<Uuid, BotMcpCallerClaims>>,
    by_conversation_tokens: RwLock<HashMap<Uuid, Vec<String>>>,
}

impl BotSessionTokenRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_token(&self, token: impl Into<String>, claims: BotMcpCallerClaims) {
        let token = token.into();
        let conv_id = claims
            .origin
            .as_ref()
            .and_then(|o| o.conversation_id.as_deref())
            .and_then(|raw| Uuid::parse_str(raw.trim()).ok());
        if let Ok(mut guard) = self.by_token.write() {
            guard.insert(token.clone(), claims);
        }
        if let Some(conv_id) = conv_id
            && let Ok(mut index) = self.by_conversation_tokens.write()
        {
            index.entry(conv_id).or_default().push(token);
        }
    }

    pub fn register_conversation(&self, conversation_id: Uuid, claims: BotMcpCallerClaims) {
        if let Ok(mut guard) = self.by_conversation.write() {
            guard.insert(conversation_id, claims);
        }
    }

    pub fn lookup_token(&self, token: &str) -> Option<BotMcpCallerClaims> {
        self.by_token.read().ok()?.get(token).cloned()
    }

    pub fn lookup_conversation(&self, conversation_id: Uuid) -> Option<BotMcpCallerClaims> {
        self.by_conversation
            .read()
            .ok()?
            .get(&conversation_id)
            .cloned()
    }

    pub fn revoke_token(&self, token: &str) {
        if let Ok(mut guard) = self.by_token.write() {
            guard.remove(token);
        }
    }

    pub fn revoke_conversation(&self, conversation_id: Uuid) {
        if let Ok(mut guard) = self.by_conversation.write() {
            guard.remove(&conversation_id);
        }
        if let Ok(mut index) = self.by_conversation_tokens.write()
            && let Some(tokens) = index.remove(&conversation_id)
            && let Ok(mut by_token) = self.by_token.write()
        {
            for token in tokens {
                by_token.remove(&token);
            }
        }
    }
}

/// Optional sink invoked whenever `connector_offer` emits a [`BotConnectorOffer`].
pub type ConnectorOfferSink = Arc<dyn Fn(BotConnectorOffer) + Send + Sync>;

/// Optional async persister invoked whenever `connector_offer` emits a [`BotConnectorOfferRecord`].
pub type ConnectorOfferPersister = Arc<
    dyn Fn(
            BotConnectorOfferRecord,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), BotError>> + Send>>
        + Send
        + Sync,
>;

/// Optional async controller invoked by `google_setup_control` to drive the Host-persisted
/// Google setup run state machine.
pub type GoogleSetupController = Arc<
    dyn Fn(
            String,
            Option<BotInteractionOrigin>,
            Value,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, BotError>> + Send>>
        + Send
        + Sync,
>;

/// Optional async handler bridging `dimo space list|read|post` (`BrokerMessage::Collaborate`)
/// directly to Bot v2 Bots (1v1 DM) and GroupSpaces (including cross-group messaging).
///
/// Returns `Ok(Some(payload))` when handled against Bot v2, or `Ok(None)` to fall through
/// to legacy workspace collaboration handling.
pub type SpaceCollaborationHandler = Arc<
    dyn Fn(
            Option<BotMcpCallerClaims>,
            String,
            Value,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Option<Value>, BotError>> + Send>,
        > + Send
        + Sync,
>;

/// Service bundle delegating all 18 Bot v2 MCP tools to `crates/bots` domain traits
/// and `PulseEngine`.
#[derive(Clone)]
pub struct BotMcpToolsContext {
    pub homes: Arc<dyn BotHomeService>,
    pub items: Arc<dyn BotItemService>,
    pub workers: Arc<dyn BotWorkerOrchestrator>,
    pub memory: Arc<dyn BotMemoryService>,
    pub connectors: Arc<dyn BotConnectorService>,
    pub pulse_engine: Option<Arc<pulse::PulseEngine>>,
    pub events: Option<Arc<crate::HostEventBus>>,
    pub offer_sink: Option<ConnectorOfferSink>,
    pub offer_persister: Option<ConnectorOfferPersister>,
    pub google_setup_controller: Option<GoogleSetupController>,
    pub space_collaboration_handler: Option<SpaceCollaborationHandler>,
    pub relay_tokens: Option<Arc<crate::bot_mcp_relay::BotRelayTokenRegistry>>,
}

impl BotMcpToolsContext {
    pub fn new(
        homes: Arc<dyn BotHomeService>,
        items: Arc<dyn BotItemService>,
        workers: Arc<dyn BotWorkerOrchestrator>,
        memory: Arc<dyn BotMemoryService>,
        connectors: Arc<dyn BotConnectorService>,
    ) -> Self {
        Self {
            homes,
            items,
            workers,
            memory,
            connectors,
            pulse_engine: None,
            events: None,
            offer_sink: None,
            offer_persister: None,
            google_setup_controller: None,
            space_collaboration_handler: None,
            relay_tokens: None,
        }
    }

    pub fn with_pulse_engine(mut self, pulse_engine: Arc<pulse::PulseEngine>) -> Self {
        self.pulse_engine = Some(pulse_engine);
        self
    }

    pub fn with_events(mut self, events: Arc<crate::HostEventBus>) -> Self {
        self.events = Some(events);
        self
    }

    pub fn with_offer_sink(mut self, sink: ConnectorOfferSink) -> Self {
        self.offer_sink = Some(sink);
        self
    }

    pub fn with_offer_persister(mut self, persister: ConnectorOfferPersister) -> Self {
        self.offer_persister = Some(persister);
        self
    }

    pub fn with_google_setup_controller(mut self, controller: GoogleSetupController) -> Self {
        self.google_setup_controller = Some(controller);
        self
    }

    pub fn with_space_collaboration_handler(
        mut self,
        handler: SpaceCollaborationHandler,
    ) -> Self {
        self.space_collaboration_handler = Some(handler);
        self
    }

    pub fn with_relay_tokens(
        mut self,
        relay_tokens: Arc<crate::bot_mcp_relay::BotRelayTokenRegistry>,
    ) -> Self {
        self.relay_tokens = Some(relay_tokens);
        self
    }
}

/// Late-bound holder for [`BotMcpToolsContext`], mirroring `ProductMcpCommandHost`
/// so `W4-A` composition can attach Bot v2 services after gateway startup.
#[derive(Clone, Default)]
pub struct BotMcpToolsHost {
    inner: Arc<AsyncRwLock<Option<Arc<BotMcpToolsContext>>>>,
}

impl BotMcpToolsHost {
    pub fn new(context: Option<Arc<BotMcpToolsContext>>) -> Self {
        Self {
            inner: Arc::new(AsyncRwLock::new(context)),
        }
    }

    pub async fn attach(&self, context: Arc<BotMcpToolsContext>) {
        *self.inner.write().await = Some(context);
    }

    pub async fn clear(&self) {
        *self.inner.write().await = None;
    }

    pub async fn context(&self) -> Option<Arc<BotMcpToolsContext>> {
        self.inner.read().await.clone()
    }
}

/// Structured error returned by Bot v2 MCP tool handlers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BotMcpToolError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("guard `{guard}` rejected operation: {reason}")]
    GuardRejected { guard: String, reason: String },
    #[error("internal error: {0}")]
    Internal(String),
}

impl BotMcpToolError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Forbidden(_) => "forbidden",
            Self::InvalidInput(_) => "invalid_input",
            Self::NotFound(_) => "not_found",
            Self::Conflict(_) => "conflict",
            Self::GuardRejected { .. } => "guard_rejected",
            Self::Internal(_) => "internal_error",
        }
    }

    pub fn to_json_error(&self) -> Value {
        match self {
            Self::GuardRejected { guard, reason } => json!({
                "error_code": self.code(),
                "guard": guard,
                "message": reason,
            }),
            other => json!({
                "error_code": other.code(),
                "message": other.to_string(),
            }),
        }
    }
}

impl From<BotError> for BotMcpToolError {
    fn from(error: BotError) -> Self {
        match error {
            BotError::NotFound(msg) => Self::NotFound(msg),
            BotError::InvalidInput(msg) | BotError::PathTraversal(msg) => Self::InvalidInput(msg),
            BotError::OptimisticLockConflict {
                item_id,
                expected_version,
            } => Self::Conflict(format!(
                "optimistic lock conflict on bot_item `{item_id}` (expected version {expected_version})"
            )),
            BotError::GuardRejected { guard, reason } => Self::GuardRejected { guard, reason },
            BotError::UnauthorizedConnector { bot_id, tool_name } => Self::Forbidden(format!(
                "connector `{tool_name}` is not authorized for bot `{bot_id}`"
            )),
            BotError::SecretDetected { path, finding } => Self::GuardRejected {
                guard: "secret_scanner".to_string(),
                reason: format!("secret detected in `{path}`: {finding}"),
            },
            other => Self::Internal(other.to_string()),
        }
    }
}

/// Checks whether a caller with `claims`, `permissions`, and `granted_scopes` is
/// authorized to see or invoke `tool_name`.
pub fn authorize_bot_v2_tool(
    tool_name: &str,
    claims: &BotMcpCallerClaims,
    permissions: &TokenPermissions,
    granted_scopes: &BTreeSet<String>,
) -> Result<(), BotMcpToolError> {
    if claims.bot_id.trim().is_empty() {
        return Err(BotMcpToolError::Forbidden(
            "authenticated session is missing bot_id claim".to_string(),
        ));
    }

    if claims.is_worker() {
        match tool_name {
            "bot_item_create" | "bot_item_update" => {
                return Err(BotMcpToolError::Forbidden(format!(
                    "bot worker sessions cannot invoke coordinator-only tool `{tool_name}`"
                )));
            }
            "connector_offer" | "google_setup_control" => {
                return Err(BotMcpToolError::Forbidden(format!(
                    "bot worker sessions cannot invoke `{tool_name}`"
                )));
            }
            "worker_steer" | "worker_cancel" | "worker_respond" => {
                return Err(BotMcpToolError::Forbidden(format!(
                    "bot worker sessions cannot invoke worker control tool `{tool_name}`"
                )));
            }
            "memory_write" => {
                return Err(BotMcpToolError::Forbidden(
                    "bot worker sessions cannot mutate bot memory directly".to_string(),
                ));
            }
            "bot_automation_list" | "bot_automation_upsert" | "bot_automation_delete" => {
                return Err(BotMcpToolError::Forbidden(format!(
                    "bot worker sessions cannot invoke coordinator-only automation tool `{tool_name}`"
                )));
            }
            "worker_dispatch" | "worker_batch_dispatch" => {
                if !claims.allow_worker_fanout {
                    return Err(BotMcpToolError::Forbidden(format!(
                        "bot worker sessions cannot invoke `{tool_name}` without explicit fan-out permission"
                    )));
                }
            }
            "worker_inspect" => {
                if !granted_scopes.contains(SCOPE_BOT_WORKER_SELF_INSPECT)
                    && !granted_scopes.contains(SCOPE_BOT_WORKER_READ)
                {
                    return Err(BotMcpToolError::Forbidden(
                        "missing scope for `worker_inspect`".to_string(),
                    ));
                }
                return Ok(());
            }
            _ => {}
        }
    } else if matches!(tool_name, "worker_dispatch" | "worker_batch_dispatch")
        && !permissions.delegation
    {
        return Err(BotMcpToolError::Forbidden(format!(
            "token permissions do not allow delegation for `{tool_name}`"
        )));
    }

    let Some(scope) = required_scope_for_bot_tool(tool_name) else {
        return Err(BotMcpToolError::InvalidInput(format!(
            "unknown Bot v2 tool `{tool_name}`"
        )));
    };
    if !granted_scopes.contains(scope) {
        return Err(BotMcpToolError::Forbidden(format!(
            "missing required scope `{scope}` for tool `{tool_name}`"
        )));
    }
    Ok(())
}

/// Returns only the Bot v2 tool schemas permitted for the given caller claims,
/// `TokenPermissions`, and granted scopes.
pub fn bot_v2_tool_schemas_for_caller(
    claims: &BotMcpCallerClaims,
    permissions: &TokenPermissions,
    granted_scopes: &BTreeSet<String>,
) -> Vec<Value> {
    bot_v2_tool_schemas()
        .into_iter()
        .filter(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| {
                    authorize_bot_v2_tool(name, claims, permissions, granted_scopes).is_ok()
                })
        })
        .collect()
}

/// Executes one of the 18 Bot v2 MCP tools after enforcing role, scope, and
/// cross-bot ownership invariants.
pub async fn call_bot_v2_tool(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    permissions: &TokenPermissions,
    granted_scopes: &BTreeSet<String>,
    tool_name: &str,
    arguments: Value,
) -> Result<Value, BotMcpToolError> {
    authorize_bot_v2_tool(tool_name, claims, permissions, granted_scopes)?;
    ensure_claimed_bot_id(&arguments, &claims.bot_id)?;

    match tool_name {
        "bot_item_create" => handle_bot_item_create(ctx, claims, &arguments).await,
        "bot_item_update" => handle_bot_item_update(ctx, claims, &arguments).await,
        "bot_item_list" => handle_bot_item_list(ctx, claims, &arguments).await,
        "worker_dispatch" => handle_worker_dispatch(ctx, claims, &arguments).await,
        "worker_batch_dispatch" => handle_worker_batch_dispatch(ctx, claims, &arguments).await,
        "worker_inspect" => handle_worker_inspect(ctx, claims, &arguments).await,
        "worker_steer" => handle_worker_steer(ctx, claims, &arguments).await,
        "worker_cancel" => handle_worker_cancel(ctx, claims, &arguments).await,
        "worker_respond" => handle_worker_respond(ctx, claims, &arguments).await,
        "workspace_topology" => handle_workspace_topology(ctx, &arguments).await,
        "connector_offer" => handle_connector_offer(ctx, claims, &arguments).await,
        "google_setup_control" => handle_google_setup_control(ctx, claims, &arguments).await,
        "memory_read" => handle_memory_read(ctx, claims, &arguments).await,
        "memory_write" => handle_memory_write(ctx, claims, &arguments).await,
        "memory_search" => handle_memory_search(ctx, claims, &arguments).await,
        "bot_automation_list" => handle_bot_automation_list(ctx, claims).await,
        "bot_automation_upsert" => handle_bot_automation_upsert(ctx, claims, &arguments).await,
        "bot_automation_delete" => handle_bot_automation_delete(ctx, claims, &arguments).await,
        other => Err(BotMcpToolError::InvalidInput(format!(
            "unknown Bot v2 tool `{other}`"
        ))),
    }
}

fn ensure_claimed_bot_id(arguments: &Value, expected_bot_id: &str) -> Result<(), BotMcpToolError> {
    if let Some(provided) = arguments
        .get("bot_id")
        .or_else(|| arguments.get("botId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && provided != expected_bot_id
    {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: argument bot_id `{provided}` does not match authenticated bot `{expected_bot_id}`"
        )));
    }
    Ok(())
}

fn required_non_empty_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, BotMcpToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BotMcpToolError::InvalidInput(format!("`{key}` is required")))
}

fn optional_non_empty_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_optional_nullable_string(args: &Value, key: &str) -> Option<Option<String>> {
    let val = args.get(key)?;
    if val.is_null() {
        Some(None)
    } else {
        val.as_str().map(|s| Some(s.trim().to_string()))
    }
}

fn parse_optional_nullable_value(args: &Value, key: &str) -> Option<Option<Value>> {
    let val = args.get(key)?;
    if val.is_null() {
        Some(None)
    } else {
        Some(Some(val.clone()))
    }
}

mod automations;
mod items_workers;
mod memory;

#[cfg(test)]
pub(crate) mod tests;

#[allow(unused_imports)]
use automations::*;
#[allow(unused_imports)]
use items_workers::*;
#[allow(unused_imports)]
use memory::*;
