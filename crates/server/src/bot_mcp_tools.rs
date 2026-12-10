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

async fn handle_bot_item_create(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let title = required_non_empty_str(args, "title")?.to_string();
    let summary = args
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let priority = match optional_non_empty_str(args, "priority") {
        Some(raw) => BotItemPriority::from_str(raw).map_err(BotMcpToolError::InvalidInput)?,
        None => BotItemPriority::Normal,
    };
    let status = match optional_non_empty_str(args, "status") {
        Some(raw) => {
            let parsed = BotItemStatus::from_str(raw).map_err(BotMcpToolError::InvalidInput)?;
            if matches!(parsed, BotItemStatus::Done | BotItemStatus::Dismissed) {
                return Err(BotMcpToolError::InvalidInput(
                    "new BotItem cannot be created directly in terminal status".to_string(),
                ));
            }
            parsed
        }
        None => BotItemStatus::Open,
    };
    let source_kind = match optional_non_empty_str(args, "source_kind") {
        Some(raw) => BotItemSourceKind::from_str(raw).map_err(BotMcpToolError::InvalidInput)?,
        None => BotItemSourceKind::User,
    };

    let inherited_group_id = optional_non_empty_str(args, "group_id")
        .map(str::to_string)
        .or_else(|| {
            claims
                .origin
                .as_ref()
                .and_then(|o| o.effective_group_id())
                .map(str::to_string)
        });

    let item = ctx
        .items
        .create_item(CreateBotItemRequest {
            bot_id: claims.bot_id.clone(),
            group_id: inherited_group_id,
            parent_item_id: optional_non_empty_str(args, "parent_item_id").map(str::to_string),
            title,
            summary,
            status,
            priority,
            source_kind,
            source_ref: optional_non_empty_str(args, "source_ref").map(str::to_string),
            needs_you_reason: optional_non_empty_str(args, "needs_you_reason").map(str::to_string),
            needs_you_payload: args.get("needs_you_payload").cloned(),
            waiting_until: optional_non_empty_str(args, "waiting_until").map(str::to_string),
            waiting_event_topic: optional_non_empty_str(args, "waiting_event_topic")
                .map(str::to_string),
        })
        .await?;

    Ok(json!({ "item": item }))
}

async fn handle_bot_item_update(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let item_id = required_non_empty_str(args, "item_id")?.to_string();
    let expected_version = args
        .get("expected_version")
        .and_then(Value::as_i64)
        .filter(|v| *v >= 1)
        .ok_or_else(|| {
            BotMcpToolError::InvalidInput("`expected_version` must be an integer >= 1".to_string())
        })?;

    // Strict cross-bot ownership verification before mutation.
    let existing = ctx.items.get_item(&item_id).await?;
    if existing.bot_id != claims.bot_id {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: bot_item `{item_id}` does not belong to bot `{}`",
            claims.bot_id
        )));
    }

    let status = match optional_non_empty_str(args, "status") {
        Some(raw) => Some(BotItemStatus::from_str(raw).map_err(BotMcpToolError::InvalidInput)?),
        None => None,
    };
    let priority = match optional_non_empty_str(args, "priority") {
        Some(raw) => Some(BotItemPriority::from_str(raw).map_err(BotMcpToolError::InvalidInput)?),
        None => None,
    };

    let item = ctx
        .items
        .update_item(UpdateBotItemRequest {
            item_id,
            expected_version,
            title: optional_non_empty_str(args, "title").map(str::to_string),
            summary: args
                .get("summary")
                .and_then(Value::as_str)
                .map(str::to_string),
            status,
            priority,
            needs_you_reason: parse_optional_nullable_string(args, "needs_you_reason"),
            needs_you_payload: parse_optional_nullable_value(args, "needs_you_payload"),
            waiting_until: parse_optional_nullable_string(args, "waiting_until"),
            waiting_event_topic: parse_optional_nullable_string(args, "waiting_event_topic"),
        })
        .await?;

    Ok(json!({ "item": item }))
}

async fn handle_bot_item_list(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let status = match optional_non_empty_str(args, "status") {
        Some(raw) => Some(BotItemStatus::from_str(raw).map_err(BotMcpToolError::InvalidInput)?),
        None => None,
    };
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, 200));

    let items = ctx
        .items
        .list_items(BotItemListQuery {
            bot_id: claims.bot_id.clone(),
            status,
            limit,
        })
        .await?;

    Ok(json!({
        "items": items,
        "count": items.len(),
    }))
}

async fn parse_and_validate_dispatch_request(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<DispatchWorkerRequest, BotMcpToolError> {
    ensure_claimed_bot_id(args, &claims.bot_id)?;
    let item_id = required_non_empty_str(args, "item_id")?.to_string();
    let prompt = required_non_empty_str(args, "prompt")?.to_string();

    // Enforce cross-bot ownership on target BotItem.
    let item = ctx.items.get_item(&item_id).await?;
    if item.bot_id != claims.bot_id {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: bot_item `{item_id}` does not belong to bot `{}`",
            claims.bot_id
        )));
    }

    let target_environment_id = optional_non_empty_str(args, "host")
        .or_else(|| optional_non_empty_str(args, "target_environment_id"))
        .filter(|host| !host.eq_ignore_ascii_case("local"))
        .map(str::to_string);

    let target_project_id = optional_non_empty_str(args, "project")
        .or_else(|| optional_non_empty_str(args, "target_project_id"))
        .map(str::to_string);

    let worktree_strategy = match optional_non_empty_str(args, "worktree")
        .or_else(|| optional_non_empty_str(args, "worktree_strategy"))
    {
        Some(raw) => BotWorktreeStrategy::from_str(raw).map_err(BotMcpToolError::InvalidInput)?,
        None => BotWorktreeStrategy::NewWorktree,
    };

    let completion_wake = match optional_non_empty_str(args, "completion_wake") {
        Some("always") | None => BotWorkerCompletionWake::Always,
        Some("settled_only") => BotWorkerCompletionWake::SettledOnly,
        Some(other) => {
            return Err(BotMcpToolError::InvalidInput(format!(
                "invalid completion_wake `{other}` (expected `always` or `settled_only`)"
            )));
        }
    };

    let connector_grants: Vec<String> = match args.get("connector_grants") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut grants = Vec::with_capacity(arr.len());
            for entry in arr {
                let raw = entry.as_str().map(str::trim).ok_or_else(|| {
                    BotMcpToolError::InvalidInput(
                        "`connector_grants` entries must be non-empty strings".to_string(),
                    )
                })?;
                if raw.is_empty() {
                    return Err(BotMcpToolError::InvalidInput(
                        "`connector_grants` entries must be non-empty strings".to_string(),
                    ));
                }
                if !grants.iter().any(|existing| existing == raw) {
                    grants.push(raw.to_string());
                }
            }
            grants
        }
        Some(_) => {
            return Err(BotMcpToolError::InvalidInput(
                "`connector_grants` must be an array of binding_id strings".to_string(),
            ));
        }
    };

    // Verify requested connector grants are visible to this Bot (built-in `"browser"` or
    // Bot-owned / active Group-owned MCP bindings, with Bot-overrides-Group precedence),
    // enabled, and marked inheritable.
    let mut connector_grants = connector_grants;
    if !connector_grants.is_empty() {
        let bot_bindings = ctx
            .connectors
            .list_bindings(ConnectorOwnerKind::Bot, &claims.bot_id)
            .await?;
        let authorized_mcp_bindings = ctx
            .connectors
            .list_authorized_mcp_bindings(&claims.bot_id, false, &[])
            .await?;
        for grant in &mut connector_grants {
            if grant.eq_ignore_ascii_case("browser") {
                *grant = "browser".to_string();
                continue;
            }
            let matching = bot_bindings
                .iter()
                .find(|binding| binding.binding_id == *grant)
                .filter(|binding| binding.enabled)
                .or_else(|| {
                    authorized_mcp_bindings
                        .iter()
                        .find(|binding| binding.binding_id == *grant && binding.enabled)
                });
            match matching {
                Some(binding) if binding.inheritable_by_workers => {}
                Some(_) => {
                    return Err(BotMcpToolError::Forbidden(format!(
                        "connector binding `{grant}` is not marked `inheritable_by_workers = true`"
                    )));
                }
                None => {
                    return Err(BotMcpToolError::Forbidden(format!(
                        "connector binding `{grant}` is not bound or enabled for bot `{}`",
                        claims.bot_id
                    )));
                }
            }
        }
    }

    Ok(DispatchWorkerRequest {
        bot_id: claims.bot_id.clone(),
        item_id,
        prompt,
        role_label: optional_non_empty_str(args, "role_label").map(str::to_string),
        target_environment_id,
        target_project_id,
        worktree_strategy,
        worktree_path: optional_non_empty_str(args, "worktree_path").map(str::to_string),
        git_branch: optional_non_empty_str(args, "git_branch").map(str::to_string),
        agent_id: optional_non_empty_str(args, "agent_id").map(str::to_string),
        model_id: optional_non_empty_str(args, "model")
            .or_else(|| optional_non_empty_str(args, "model_id"))
            .map(str::to_string),
        completion_wake,
        connector_grants,
    })
}

async fn handle_worker_dispatch(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let request = parse_and_validate_dispatch_request(ctx, claims, args).await?;
    let worker = ctx.workers.dispatch_worker(request).await?;
    Ok(json!({ "worker": worker }))
}

async fn handle_worker_batch_dispatch(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let entries = args
        .get("workers")
        .or_else(|| args.get("requests"))
        .and_then(Value::as_array)
        .ok_or_else(|| {
            BotMcpToolError::InvalidInput("`workers` must be a non-empty array".to_string())
        })?;
    if entries.is_empty() {
        return Err(BotMcpToolError::InvalidInput(
            "`workers` must contain at least one dispatch specification".to_string(),
        ));
    }
    if entries.len() > 16 {
        return Err(BotMcpToolError::InvalidInput(
            "`workers` batch size cannot exceed 16".to_string(),
        ));
    }

    let mut requests = Vec::with_capacity(entries.len());
    for entry in entries {
        requests.push(parse_and_validate_dispatch_request(ctx, claims, entry).await?);
    }
    let workers = ctx.workers.dispatch_worker_batch(requests).await?;
    Ok(json!({
        "workers": workers,
        "count": workers.len(),
    }))
}

async fn handle_worker_inspect(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let worker_run_id = required_non_empty_str(args, "worker_run_id")?;
    if claims.is_worker() && claims.worker_run_id.as_deref() != Some(worker_run_id) {
        return Err(BotMcpToolError::Forbidden(format!(
            "bot worker session can only inspect its own worker_run_id, not `{worker_run_id}`"
        )));
    }

    let snapshot = ctx.workers.inspect_worker(worker_run_id).await?;
    if snapshot.worker.bot_id != claims.bot_id {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: worker `{worker_run_id}` does not belong to bot `{}`",
            claims.bot_id
        )));
    }
    let pending_permission = snapshot
        .pending_question
        .as_ref()
        .and_then(|v| v.get("pendingPermission"))
        .filter(|v| !v.is_null())
        .cloned();
    let pending_question = snapshot.pending_question.as_ref().and_then(|v| {
        if v.get("pendingQuestion").is_some() || v.get("pendingPermission").is_some() {
            v.get("pendingQuestion")
                .filter(|q| !q.is_null())
                .cloned()
        } else {
            Some(v.clone())
        }
    });
    Ok(json!({
        "worker": snapshot.worker,
        "recentTurnSummaries": snapshot.recent_turn_summaries,
        "pendingPermission": pending_permission,
        "pendingQuestion": pending_question,
    }))
}

async fn assert_worker_owned_by_bot(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    worker_run_id: &str,
) -> Result<(), BotMcpToolError> {
    let snapshot = ctx.workers.inspect_worker(worker_run_id).await?;
    if snapshot.worker.bot_id != claims.bot_id {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: worker `{worker_run_id}` does not belong to bot `{}`",
            claims.bot_id
        )));
    }
    Ok(())
}

async fn handle_worker_steer(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let worker_run_id = required_non_empty_str(args, "worker_run_id")?;
    let instruction = required_non_empty_str(args, "instruction")?;
    assert_worker_owned_by_bot(ctx, claims, worker_run_id).await?;

    let worker = ctx.workers.steer_worker(worker_run_id, instruction).await?;
    Ok(json!({ "worker": worker }))
}

async fn handle_worker_cancel(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let worker_run_id = required_non_empty_str(args, "worker_run_id")?;
    let reason = optional_non_empty_str(args, "reason");
    assert_worker_owned_by_bot(ctx, claims, worker_run_id).await?;

    let worker = ctx.workers.cancel_worker(worker_run_id, reason).await?;
    if let Some(relay_tokens) = &ctx.relay_tokens {
        relay_tokens.revoke_by_worker_run_id(&worker.id);
    }
    Ok(json!({ "worker": worker }))
}

async fn handle_worker_respond(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let worker_run_id = required_non_empty_str(args, "worker_run_id")?;
    let raw_response = args
        .get("response")
        .cloned()
        .filter(|val| !val.is_null())
        .ok_or_else(|| BotMcpToolError::InvalidInput("`response` is required".to_string()))?;
    assert_worker_owned_by_bot(ctx, claims, worker_run_id).await?;

    // Attach effective OrchestrationModeLimit so the worker execution adapter
    // can enforce monotonic ceiling escalation to `BotItem(needs_you)`.
    // Never allow a caller-supplied `_modeLimit` to widen past `claims.mode_limit`.
    let effective_limit = raw_response
        .get("_modeLimit")
        .and_then(Value::as_str)
        .and_then(OrchestrationModeLimit::from_header_value)
        .map(|requested| claims.mode_limit.intersect(requested))
        .unwrap_or(claims.mode_limit);
    let response_payload = match raw_response {
        Value::Object(mut obj) => {
            obj.insert(
                "_modeLimit".to_string(),
                json!(effective_limit.to_header_value()),
            );
            Value::Object(obj)
        }
        other => json!({
            "answer": other,
            "_modeLimit": effective_limit.to_header_value(),
        }),
    };

    let worker = ctx
        .workers
        .respond_worker(worker_run_id, response_payload)
        .await?;
    Ok(json!({ "worker": worker }))
}

async fn handle_workspace_topology(
    ctx: &BotMcpToolsContext,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let include_offline_hosts = args
        .get("include_offline_hosts")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let include_unavailable_agents = args
        .get("include_unavailable_agents")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let mut topology = ctx.workers.workspace_topology().await?;
    if !include_offline_hosts {
        topology.hosts.retain(|h| h.online);
    }
    if !include_unavailable_agents {
        topology.agents.retain(|a| a.available);
    }

    Ok(json!({ "topology": topology }))
}

async fn handle_connector_offer(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let provider = required_non_empty_str(args, "provider")?.to_lowercase();
    let reason = required_non_empty_str(args, "reason")?.to_string();
    let connector_kind = match optional_non_empty_str(args, "connector_kind") {
        Some(raw) => ConnectorBindingKind::from_str(raw).map_err(BotMcpToolError::InvalidInput)?,
        None => ConnectorBindingKind::McpServer,
    };

    let suggested_binding_id = match optional_non_empty_str(args, "suggested_binding_id") {
        Some(raw) => validate_safe_slug(raw)?.to_string(),
        None => normalize_provider_slug(&provider)?,
    };

    let suggested_allowed_tools: Vec<String> = args
        .get("suggested_allowed_tools")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let inheritable_by_workers = args
        .get("inheritable_by_workers")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let existing_bindings = ctx
        .connectors
        .list_bindings(ConnectorOwnerKind::Bot, &claims.bot_id)
        .await?;
    let already_bound = existing_bindings
        .iter()
        .any(|b| b.binding_id == suggested_binding_id && b.enabled);

    let accounts = ctx.connectors.list_accounts(Some(&provider)).await?;
    let suggested_account_id = optional_non_empty_str(args, "suggested_account_id")
        .map(str::to_string)
        .or_else(|| {
            accounts
                .iter()
                .find(|acct| acct.status == ConnectorAccountStatus::Active)
                .map(|acct| acct.id.clone())
        });

    let mut suggested_config = args
        .get("suggested_config")
        .or_else(|| args.get("suggestedConfig"))
        .filter(|v| !v.is_null())
        .cloned()
        .or_else(|| {
            optional_non_empty_str(args, "endpoint_url")
                .or_else(|| optional_non_empty_str(args, "endpointUrl"))
                .map(|url| json!({ "endpointUrl": url }))
        });
    let has_custom_transport = suggested_config.as_ref().is_some_and(|cfg| {
        ["endpoint", "endpointUrl", "endpoint_url", "url", "command"].iter().any(|key| {
            cfg.get(*key)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        })
    });
    let guided_builtin = if connector_kind == ConnectorBindingKind::McpServer
        && !has_custom_transport
    {
        crate::connector_providers::BuiltinConnectorProvider::parse(&provider)
    } else {
        None
    };
    if let Some(builtin) = guided_builtin {
        let mut map = match suggested_config.take() {
            Some(Value::Object(existing)) => existing,
            _ => serde_json::Map::new(),
        };
        map.insert("guidedWizard".to_string(), Value::Bool(true));
        map.insert("stageZero".to_string(), Value::Bool(true));
        map.insert(
            "provider".to_string(),
            Value::String(builtin.as_str().to_string()),
        );
        suggested_config = Some(Value::Object(map));
    }
    let display_name = optional_non_empty_str(args, "name")
        .map(str::to_string)
        .or_else(|| guided_builtin.map(|b| b.display_name().to_string()))
        .unwrap_or_else(|| suggested_binding_id.clone());

    let origin = claims
        .origin
        .clone()
        .or_else(|| Some(BotInteractionOrigin::bot_dm(claims.bot_id.clone(), None)));
    let origin_group_id = origin
        .as_ref()
        .and_then(|o| o.effective_group_id())
        .map(str::to_string);

    let offer = BotConnectorOffer {
        offer_id: Uuid::new_v4().to_string(),
        bot_id: claims.bot_id.clone(),
        provider: guided_builtin
            .map(|b| b.as_str().to_string())
            .unwrap_or_else(|| provider.clone()),
        connector_kind,
        suggested_binding_id: suggested_binding_id.clone(),
        reason: reason.clone(),
        suggested_account_id: suggested_account_id.clone(),
        suggested_allowed_tools: suggested_allowed_tools.clone(),
        inheritable_by_workers,
        origin: origin.clone(),
    };

    let offer_record = BotConnectorOfferRecord {
        offer_id: offer.offer_id.clone(),
        bot_id: offer.bot_id.clone(),
        connector_kind: offer.connector_kind,
        name: display_name,
        summary: reason,
        suggested_config,
        created_at: Utc::now().to_rfc3339(),
        provider: Some(offer.provider.clone()),
        suggested_binding_id: Some(suggested_binding_id),
        suggested_account_id,
        suggested_allowed_tools,
        inheritable_by_workers,
        origin,
    };

    if let Some(persister) = &ctx.offer_persister {
        persister(offer_record.clone()).await?;
    }

    if let Some(events) = &ctx.events {
        events.emit(
            BOT_V2_HOST_EVENT,
            BotHostEvent::BotConnectorOfferEmitted {
                offer: offer.clone(),
                group_id: origin_group_id.clone(),
            },
        );
        if let Some(group_id) = origin_group_id {
            events.emit(BOT_V2_HOST_EVENT, BotHostEvent::GroupSpaceChanged { group_id });
        }
    }
    if let Some(sink) = &ctx.offer_sink {
        sink(offer.clone());
    }

    let message = if let Some(builtin) = guided_builtin {
        if already_bound {
            format!(
                "{} is already connected, and a 'Connect {}' service card is now displayed inline in chat so the owner can add access or switch accounts. Keep your reply brief; do NOT tell the owner to open Connectors settings or paste credentials in chat.",
                builtin.display_name(),
                builtin.display_name()
            )
        } else if builtin == crate::connector_providers::BuiltinConnectorProvider::Google {
            "A 'Connect Google' service offer card is now displayed inline in chat. Keep your reply concise: tell the owner the connection card is ready and wait for them to click 'Connect Google' (once they pick a setup mode and services, Dimo will notify you to drive the run via `google_setup_control`). Do NOT tell them to open Connectors settings or paste credentials in chat.".to_string()
        } else {
            format!(
                "A 'Connect {}' service offer card is now displayed inline in chat. Keep your reply concise (1-2 sentences): tell the owner the connection card is ready and they can click Connect directly inside the card. Do NOT ask them to create OAuth apps manually, enter Client ID/Secret, open Connectors settings, or paste credentials in chat.",
                builtin.display_name()
            )
        }
    } else {
        format!(
            "An inline connector offer card for `{}` is now displayed in this chat.",
            offer.provider
        )
    };

    Ok(json!({
        "emitted": true,
        "guidedWizard": guided_builtin.is_some(),
        "alreadyBound": already_bound,
        "message": message,
        "offer": offer,
        "offerRecord": offer_record,
        "availableAccounts": accounts,
    }))
}

async fn handle_google_setup_control(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let action = required_non_empty_str(args, "action")?;
    let Some(controller) = ctx.google_setup_controller.as_ref() else {
        return Err(BotMcpToolError::Internal(format!(
            "google_setup_control (`{action}`) is unavailable because BotRuntime setup controller is not attached"
        )));
    };
    controller(claims.bot_id.clone(), claims.origin.clone(), args.clone())
        .await
        .map_err(BotMcpToolError::from)
}

fn normalize_provider_slug(provider: &str) -> Result<String, BotMcpToolError> {
    let slug: String = provider
        .trim()
        .to_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        return Err(BotMcpToolError::InvalidInput(
            "cannot derive valid binding slug from provider".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

async fn handle_memory_read(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let target = optional_non_empty_str(args, "target").unwrap_or("memory");
    let fenced = args.get("fenced").and_then(Value::as_bool).unwrap_or(true);

    match target {
        "memory" => {
            let snapshot = ctx.memory.get_memory_snapshot(&claims.bot_id).await?;
            let content = if fenced {
                fence_memory_for_prompt(&snapshot.memory_markdown)
            } else {
                snapshot.memory_markdown
            };
            Ok(json!({
                "target": "memory",
                "relativePath": MEMORY_FILE,
                "fenced": fenced,
                "sha256": snapshot.memory_sha256,
                "lineCount": snapshot.memory_line_count,
                "content": content,
            }))
        }
        "soul" => {
            let snapshot = ctx.memory.get_memory_snapshot(&claims.bot_id).await?;
            Ok(json!({
                "target": "soul",
                "relativePath": SOUL_FILE,
                "fenced": false,
                "content": snapshot.soul_markdown,
            }))
        }
        "snapshot" => {
            let mut snapshot = ctx.memory.get_memory_snapshot(&claims.bot_id).await?;
            if fenced {
                snapshot.memory_markdown = fence_memory_for_prompt(&snapshot.memory_markdown);
            }
            Ok(json!({
                "target": "snapshot",
                "fenced": fenced,
                "snapshot": snapshot,
            }))
        }
        "topic" => {
            let slug = validate_safe_slug(required_non_empty_str(args, "topic")?)?;
            let relative_path = format!("{MEMORY_TOPICS_DIR}/{slug}.md");
            let file = ctx
                .homes
                .read_home_file(&claims.bot_id, &relative_path)
                .await?;
            let content = if fenced {
                fence_memory_for_prompt(&file.content)
            } else {
                file.content
            };
            Ok(json!({
                "target": "topic",
                "topic": slug,
                "relativePath": file.relative_path,
                "sha256": file.sha256,
                "fenced": fenced,
                "content": content,
            }))
        }
        "archive" => {
            let raw = match ctx
                .homes
                .read_home_file(&claims.bot_id, MEMORY_ARCHIVE_FILE)
                .await
            {
                Ok(file) => file.content,
                Err(BotError::NotFound(_)) => String::new(),
                Err(other) => return Err(other.into()),
            };
            let content = if fenced {
                fence_memory_for_prompt(&raw)
            } else {
                raw
            };
            Ok(json!({
                "target": "archive",
                "relativePath": MEMORY_ARCHIVE_FILE,
                "fenced": fenced,
                "content": content,
            }))
        }
        "journal" => {
            let max_lines = args
                .get("max_journal_lines")
                .and_then(Value::as_u64)
                .map(|n| (n as usize).clamp(1, 200))
                .unwrap_or(30);
            let bot = ctx.homes.get_bot(&claims.bot_id).await?;
            let home_path = Path::new(&bot.home_path);
            let raw_lines = if home_path.exists() {
                BotMemoryStore::new(home_path).read_recent_journal_entries(max_lines)?
            } else {
                Vec::new()
            };
            let joined = raw_lines.join("\n");
            let content = if fenced {
                fence_memory_for_prompt(&joined)
            } else {
                joined
            };
            Ok(json!({
                "target": "journal",
                "fenced": fenced,
                "lineCount": raw_lines.len(),
                "content": content,
            }))
        }
        other => Err(BotMcpToolError::InvalidInput(format!(
            "invalid memory_read target `{other}`"
        ))),
    }
}

const MAX_BOT_MEMORY_WRITE_LOCKS: usize = 1024;

type BotMemoryWriteLockMap = HashMap<String, (Arc<tokio::sync::Mutex<()>>, std::time::Instant)>;

fn bot_memory_write_lock(bot_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<std::sync::Mutex<BotMemoryWriteLockMap>> =
        std::sync::OnceLock::new();
    let map = LOCKS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = std::time::Instant::now();
    if let Some((lock, last_used)) = guard.get_mut(bot_id) {
        *last_used = now;
        return Arc::clone(lock);
    }
    if guard.len() >= MAX_BOT_MEMORY_WRITE_LOCKS {
        // Evict the oldest idle (uncontended) entries first so active locks stay intact.
        while guard.len() >= MAX_BOT_MEMORY_WRITE_LOCKS {
            let Some(oldest_idle) = guard
                .iter()
                .filter(|(_, (lock, _))| Arc::strong_count(lock) == 1)
                .min_by_key(|(_, (_, last_used))| *last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            guard.remove(&oldest_idle);
        }
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    guard.insert(bot_id.to_string(), (Arc::clone(&lock), now));
    lock
}

async fn handle_memory_write(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let target = optional_non_empty_str(args, "target").unwrap_or("memory");
    let op = optional_non_empty_str(args, "op").unwrap_or("add");

    if let Some(content) = optional_non_empty_str(args, "content") {
        let findings = SecretScanner::scan_text(content);
        if let Some(first) = findings.first() {
            return Err(BotMcpToolError::GuardRejected {
                guard: "secret_scanner".to_string(),
                reason: format!(
                    "refusing to write secret material into Bot memory (rule `{}`)",
                    first.rule_id
                ),
            });
        }
    }

    // Serialize all memory read-modify-write operations per bot to prevent lost updates.
    let write_lock = bot_memory_write_lock(&claims.bot_id);
    let _write_guard = write_lock.lock().await;

    let now = Utc::now();

    match target {
        "memory" => {
            let snapshot = ctx.memory.get_memory_snapshot(&claims.bot_id).await?;
            let mut lines: Vec<String> = snapshot
                .memory_markdown
                .lines()
                .map(ToString::to_string)
                .collect();

            match op {
                "add" | "append" => {
                    let content = required_non_empty_str(args, "content")?;
                    ensure_not_readd_guarded(ctx, &claims.bot_id, content, now).await?;
                    let dated = args.get("dated").and_then(Value::as_bool).unwrap_or(true);
                    let formatted = format_memory_bullet(content, dated, now);
                    let section = optional_non_empty_str(args, "section");
                    insert_memory_line(&mut lines, section, formatted);
                }
                "replace" => {
                    let match_text = required_non_empty_str(args, "match_text")?;
                    let content = required_non_empty_str(args, "content")?;
                    ensure_not_readd_guarded(ctx, &claims.bot_id, content, now).await?;
                    let dated = args.get("dated").and_then(Value::as_bool).unwrap_or(true);
                    let formatted = format_memory_bullet(content, dated, now);
                    let needle = match_text.to_lowercase();
                    let Some(idx) = lines
                        .iter()
                        .position(|line| line.to_lowercase().contains(&needle))
                    else {
                        return Err(BotMcpToolError::NotFound(format!(
                            "no line matching `{match_text}` found in MEMORY.md"
                        )));
                    };
                    lines[idx] = formatted;
                }
                "remove" => {
                    let match_text = optional_non_empty_str(args, "match_text")
                        .or_else(|| optional_non_empty_str(args, "content"))
                        .ok_or_else(|| {
                            BotMcpToolError::InvalidInput(
                                "`match_text` or `content` is required for op='remove'".to_string(),
                            )
                        })?;
                    let needle = match_text.to_lowercase();
                    let Some(idx) = lines
                        .iter()
                        .position(|line| line.to_lowercase().contains(&needle))
                    else {
                        return Err(BotMcpToolError::NotFound(format!(
                            "no line matching `{match_text}` found in MEMORY.md"
                        )));
                    };
                    let removed_line = lines.remove(idx);
                    let reason = optional_non_empty_str(args, "reason")
                        .unwrap_or("removed via memory_write");
                    record_removal_in_bot_home(ctx, &claims.bot_id, &removed_line, reason, now)
                        .await;
                }
                other => {
                    return Err(BotMcpToolError::InvalidInput(format!(
                        "invalid memory_write op `{other}`"
                    )));
                }
            }

            if lines.len() > MEMORY_HARD_LINE_CAP {
                return Err(BotMcpToolError::GuardRejected {
                    guard: "memory_hard_line_cap".to_string(),
                    reason: format!(
                        "MEMORY.md would reach {} lines, exceeding hard cap of {MEMORY_HARD_LINE_CAP}; move details into a topic file (`target='topic'`)",
                        lines.len()
                    ),
                });
            }

            let next_content = if lines.is_empty() {
                String::new()
            } else {
                format!("{}\n", lines.join("\n"))
            };
            let written = ctx
                .homes
                .write_home_file(&claims.bot_id, MEMORY_FILE, &next_content)
                .await?;
            let line_count = lines.len();
            Ok(json!({
                "written": true,
                "target": "memory",
                "op": op,
                "relativePath": written.relative_path,
                "sha256": written.sha256,
                "lineCount": line_count,
                "softCapWarning": line_count > MEMORY_SOFT_LINE_CAP,
            }))
        }
        "topic" => {
            let slug = validate_safe_slug(required_non_empty_str(args, "topic")?)?;
            let relative_path = format!("{MEMORY_TOPICS_DIR}/{slug}.md");
            match op {
                "remove" => {
                    let reason = optional_non_empty_str(args, "reason")
                        .unwrap_or("removed via memory_write");
                    if let Some(match_text) = optional_non_empty_str(args, "match_text") {
                        let existing = ctx
                            .homes
                            .read_home_file(&claims.bot_id, &relative_path)
                            .await?;
                        let mut lines: Vec<String> =
                            existing.content.lines().map(ToString::to_string).collect();
                        let needle = match_text.to_lowercase();
                        let Some(idx) = lines
                            .iter()
                            .position(|line| line.to_lowercase().contains(&needle))
                        else {
                            return Err(BotMcpToolError::NotFound(format!(
                                "no line matching `{match_text}` found in topic `{slug}`"
                            )));
                        };
                        let removed_line = lines.remove(idx);
                        record_removal_in_bot_home(ctx, &claims.bot_id, &removed_line, reason, now)
                            .await;
                        let next_content = if lines.is_empty() {
                            String::new()
                        } else {
                            format!("{}\n", lines.join("\n"))
                        };
                        let written = ctx
                            .homes
                            .write_home_file(&claims.bot_id, &relative_path, &next_content)
                            .await?;
                        return Ok(json!({
                            "written": true,
                            "removed": true,
                            "deletedFile": false,
                            "target": "topic",
                            "op": "remove",
                            "topic": slug,
                            "relativePath": written.relative_path,
                            "sha256": written.sha256,
                        }));
                    }

                    // No `match_text`: delete the entire topic file safely within Bot Home.
                    let bot = ctx.homes.get_bot(&claims.bot_id).await?;
                    let home_path = Path::new(&bot.home_path);
                    let resolved = bots::home::resolve_safe_path(home_path, &relative_path)?;
                    if !resolved.exists() {
                        return Err(BotMcpToolError::NotFound(format!(
                            "topic file `{relative_path}` does not exist"
                        )));
                    }
                    let previous_content = std::fs::read_to_string(&resolved).unwrap_or_default();
                    std::fs::remove_file(&resolved).map_err(|err| {
                        BotMcpToolError::Internal(format!(
                            "failed to remove topic file `{relative_path}`: {err}"
                        ))
                    })?;
                    if !previous_content.trim().is_empty() {
                        record_removal_in_bot_home(
                            ctx,
                            &claims.bot_id,
                            &format!("topic:{slug}"),
                            reason,
                            now,
                        )
                        .await;
                    }
                    Ok(json!({
                        "written": false,
                        "removed": true,
                        "deletedFile": true,
                        "target": "topic",
                        "op": "remove",
                        "topic": slug,
                        "relativePath": relative_path,
                    }))
                }
                "append" => {
                    let content = required_non_empty_str(args, "content")?;
                    let existing = match ctx
                        .homes
                        .read_home_file(&claims.bot_id, &relative_path)
                        .await
                    {
                        Ok(file) => file.content,
                        Err(BotError::NotFound(_)) => format!("# {slug}\n\n"),
                        Err(other) => return Err(other.into()),
                    };
                    let next_content = if existing.ends_with('\n') {
                        format!("{existing}{content}\n")
                    } else {
                        format!("{existing}\n{content}\n")
                    };
                    let written = ctx
                        .homes
                        .write_home_file(&claims.bot_id, &relative_path, &next_content)
                        .await?;
                    Ok(json!({
                        "written": true,
                        "target": "topic",
                        "op": op,
                        "topic": slug,
                        "relativePath": written.relative_path,
                        "sha256": written.sha256,
                    }))
                }
                "add" | "replace" => {
                    let content = required_non_empty_str(args, "content")?;
                    let next_content = if op == "replace"
                        && let Some(match_text) = optional_non_empty_str(args, "match_text")
                    {
                        let existing = ctx
                            .homes
                            .read_home_file(&claims.bot_id, &relative_path)
                            .await?;
                        let mut lines: Vec<String> =
                            existing.content.lines().map(ToString::to_string).collect();
                        let needle = match_text.to_lowercase();
                        let Some(idx) = lines
                            .iter()
                            .position(|line| line.to_lowercase().contains(&needle))
                        else {
                            return Err(BotMcpToolError::NotFound(format!(
                                "no line matching `{match_text}` found in topic `{slug}`"
                            )));
                        };
                        lines[idx] = content.to_string();
                        format!("{}\n", lines.join("\n"))
                    } else {
                        format!("{content}\n")
                    };
                    let written = ctx
                        .homes
                        .write_home_file(&claims.bot_id, &relative_path, &next_content)
                        .await?;
                    Ok(json!({
                        "written": true,
                        "target": "topic",
                        "op": op,
                        "topic": slug,
                        "relativePath": written.relative_path,
                        "sha256": written.sha256,
                    }))
                }
                other => Err(BotMcpToolError::InvalidInput(format!(
                    "invalid memory_write op `{other}` for target `topic`"
                ))),
            }
        }
        "journal" => {
            let content = required_non_empty_str(args, "content")?;
            let month = now.format("%Y-%m");
            let stamp = now.format("%Y-%m-%d %H:%M UTC");
            let relative_path = format!("{MEMORY_JOURNAL_DIR}/{month}.md");
            let existing = match ctx
                .homes
                .read_home_file(&claims.bot_id, &relative_path)
                .await
            {
                Ok(file) => file.content,
                Err(BotError::NotFound(_)) => format!("# Journal {month}\n\n"),
                Err(other) => return Err(other.into()),
            };
            let mut next_content = existing;
            if !next_content.is_empty() && !next_content.ends_with('\n') {
                next_content.push('\n');
            }
            next_content.push_str(&format!("- [{stamp}] {content}\n"));
            let written = ctx
                .homes
                .write_home_file(&claims.bot_id, &relative_path, &next_content)
                .await?;
            Ok(json!({
                "written": true,
                "target": "journal",
                "relativePath": written.relative_path,
                "sha256": written.sha256,
            }))
        }
        other => Err(BotMcpToolError::InvalidInput(format!(
            "invalid memory_write target `{other}`"
        ))),
    }
}

async fn ensure_not_readd_guarded(
    ctx: &BotMcpToolsContext,
    bot_id: &str,
    content: &str,
    now: chrono::DateTime<Utc>,
) -> Result<(), BotMcpToolError> {
    let entries = ctx.memory.list_readd_guard_entries(bot_id).await?;
    let guard = ReaddGuard::new(entries);
    if guard.is_blocked(content, now) {
        return Err(BotMcpToolError::GuardRejected {
            guard: "readd_guard".to_string(),
            reason: "entry matches an archived/deleted memory fingerprint blocked by the 14-day Re-add Guard".to_string(),
        });
    }
    Ok(())
}

async fn record_removal_in_bot_home(
    ctx: &BotMcpToolsContext,
    bot_id: &str,
    removed_line: &str,
    reason: &str,
    now: chrono::DateTime<Utc>,
) {
    let Ok(bot) = ctx.homes.get_bot(bot_id).await else {
        return;
    };
    let home_dir = Path::new(&bot.home_path);
    if !home_dir.exists() {
        return;
    }
    if let Ok(mut guard) = ReaddGuard::load_from_home(home_dir, now) {
        guard.record_removed(removed_line, reason, now);
        let _ = guard.save_to_home(home_dir);
    }
    let _ = BotMemoryStore::new(home_dir).append_archive(removed_line, reason, now);
}

fn format_memory_bullet(content: &str, dated: bool, now: chrono::DateTime<Utc>) -> String {
    let trimmed = content.trim();
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        return trimmed.to_string();
    }
    if dated {
        format!("- [{}] {trimmed}", now.format("%Y-%m-%d"))
    } else {
        format!("- {trimmed}")
    }
}

fn insert_memory_line(lines: &mut Vec<String>, section: Option<&str>, new_line: String) {
    if let Some(section_heading) = section {
        let target_heading = if section_heading.starts_with('#') {
            section_heading.to_string()
        } else {
            format!("## {section_heading}")
        };
        if let Some(heading_idx) = lines
            .iter()
            .position(|l| l.trim().eq_ignore_ascii_case(target_heading.trim()))
        {
            let mut insert_at = heading_idx + 1;
            while insert_at < lines.len() && !lines[insert_at].trim().starts_with('#') {
                insert_at += 1;
            }
            lines.insert(insert_at, new_line);
            return;
        }
        if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(target_heading);
    }
    lines.push(new_line);
}

async fn handle_memory_search(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let query = required_non_empty_str(args, "query")?;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, 50))
        .unwrap_or(10);
    let fenced = args.get("fenced").and_then(Value::as_bool).unwrap_or(true);
    let topic_filter = match optional_non_empty_str(args, "topic") {
        Some(slug) => Some(validate_safe_slug(slug)?.to_string()),
        None => None,
    };

    let bot = ctx.homes.get_bot(&claims.bot_id).await?;
    let home_dir = Path::new(&bot.home_path);

    let mut hits: Vec<MemorySearchHit> = if home_dir.exists() {
        BotMemoryStore::new(home_dir).search_memory(query, limit * 2)?
    } else {
        search_via_snapshot(ctx, &claims.bot_id, query, limit * 2).await?
    };

    if let Some(slug) = topic_filter.as_deref() {
        let expected_path = format!("{MEMORY_TOPICS_DIR}/{slug}.md");
        hits.retain(|hit| hit.relative_path == expected_path);
    }
    hits.truncate(limit);

    let rendered_hits: Vec<Value> = hits
        .into_iter()
        .map(|hit| {
            let line = if fenced {
                fence_memory_for_prompt(&hit.line)
            } else {
                hit.line
            };
            json!({
                "relativePath": hit.relative_path,
                "lineNumber": hit.line_number,
                "line": line,
                "score": hit.score,
            })
        })
        .collect();

    Ok(json!({
        "query": query,
        "fenced": fenced,
        "count": rendered_hits.len(),
        "hits": rendered_hits,
    }))
}

async fn search_via_snapshot(
    ctx: &BotMcpToolsContext,
    bot_id: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<MemorySearchHit>, BotMcpToolError> {
    let query_lower = query.trim().to_lowercase();
    let terms: Vec<&str> = query_lower.split_whitespace().collect();
    let snapshot = ctx.memory.get_memory_snapshot(bot_id).await?;

    let mut sources = vec![(MEMORY_FILE.to_string(), snapshot.memory_markdown)];
    for topic in snapshot.topic_files {
        if let Ok(file) = ctx.homes.read_home_file(bot_id, &topic.relative_path).await {
            sources.push((file.relative_path, file.content));
        }
    }

    let mut hits = Vec::new();
    for (relative_path, content) in sources {
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if !terms.iter().all(|term| lower.contains(term)) {
                continue;
            }
            let mut score = terms.len();
            if lower.contains(&query_lower) {
                score += 10;
            }
            hits.push(MemorySearchHit {
                relative_path: relative_path.clone(),
                line_number: idx + 1,
                line: trimmed.to_string(),
                score,
            });
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.relative_path.cmp(&b.relative_path))
            .then_with(|| a.line_number.cmp(&b.line_number))
    });
    hits.truncate(limit);
    Ok(hits)
}

const BUILTIN_USAGE_LIMIT_RESUME_ID: &str = "builtin:usage-limit-resume";

fn normalize_builtin_automation_id<'a>(raw: &str, bot_id: &str) -> Option<&'a str> {
    let trimmed = raw.trim();
    if trimmed == BUILTIN_MEMORY_TIDY_UP_ID
        || trimmed == "memory-tidy-up"
        || trimmed == format!("{BUILTIN_MEMORY_TIDY_UP_ID}:{bot_id}")
    {
        return Some(BUILTIN_MEMORY_TIDY_UP_ID);
    }
    if trimmed == BUILTIN_LOOK_AROUND_ID
        || trimmed == "look-around"
        || trimmed == format!("{BUILTIN_LOOK_AROUND_ID}:{bot_id}")
    {
        return Some(BUILTIN_LOOK_AROUND_ID);
    }
    None
}

fn is_builtin_pulse_rule(rule: &PulseRuleView) -> bool {
    let bound_template = rule
        .spec
        .task_meta
        .as_ref()
        .and_then(|meta| meta.bound_rule_template_id.as_deref())
        .map(str::trim);
    for builtin in [
        BUILTIN_MEMORY_TIDY_UP_ID,
        BUILTIN_LOOK_AROUND_ID,
        BUILTIN_USAGE_LIMIT_RESUME_ID,
    ] {
        if bound_template == Some(builtin)
            || rule.id == builtin
            || rule.id.starts_with(&format!("{builtin}:"))
        {
            return true;
        }
    }
    false
}

fn rule_targets_bot(rule: &PulseRuleView, bot_id: &str) -> bool {
    rule.spec.targets.iter().any(|target| {
        matches!(
            target,
            PulseTargetSpec::Bot { member_id, .. } if member_id == bot_id
        )
    })
}

fn rule_belongs_exclusively_to_bot(rule: &PulseRuleView, bot_id: &str) -> bool {
    !rule.spec.targets.is_empty()
        && rule.spec.targets.iter().all(|target| {
            matches!(
                target,
                PulseTargetSpec::Bot { member_id, .. } if member_id == bot_id
            )
        })
}

fn parse_event_source_kind(raw: &str) -> Result<EventSourceKind, BotMcpToolError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "github" => Ok(EventSourceKind::Github),
        "feishu" => Ok(EventSourceKind::Feishu),
        "jira" => Ok(EventSourceKind::Jira),
        "webhook_standard" => Ok(EventSourceKind::WebhookStandard),
        "webhook_custom" => Ok(EventSourceKind::WebhookCustom),
        "sdk_custom" => Ok(EventSourceKind::SdkCustom),
        "system_internal" => Ok(EventSourceKind::SystemInternal),
        other => Err(BotMcpToolError::InvalidInput(format!(
            "unsupported `source_kind` `{other}`"
        ))),
    }
}

fn default_event_type_for_source_kind(kind: EventSourceKind) -> &'static str {
    match kind {
        EventSourceKind::TimeCron => "time.cron.tick",
        EventSourceKind::TimeOnce => "time.once.fired",
        EventSourceKind::TimeInterval => "time.interval.tick",
        EventSourceKind::TimeSla => "time.sla.breached",
        EventSourceKind::Github => "github.pull_request.opened",
        EventSourceKind::Feishu => "feishu.im.message.receive_v1",
        EventSourceKind::Jira => "jira.issue.created",
        EventSourceKind::WebhookStandard | EventSourceKind::WebhookCustom => "webhook.event",
        EventSourceKind::SdkCustom => "custom.event",
        EventSourceKind::SystemInternal => "system.task.completed",
    }
}

fn parse_conversation_scope(raw: &str) -> Result<BotConversationScope, BotMcpToolError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fixed_primary" => Ok(BotConversationScope::FixedPrimary),
        "per_thread_topic" => Ok(BotConversationScope::PerThreadTopic),
        "new_session" => Ok(BotConversationScope::NewSession),
        "bound_thread" => Ok(BotConversationScope::BoundThread),
        other => Err(BotMcpToolError::InvalidInput(format!(
            "unsupported `conversation_scope` `{other}`"
        ))),
    }
}

fn format_custom_automation_view(rule: &PulseRuleView, bot_id: &str) -> Value {
    let prompt = rule.spec.targets.iter().find_map(|target| match target {
        PulseTargetSpec::Bot {
            member_id,
            prompt_template,
            ..
        } if member_id == bot_id => Some(prompt_template.clone()),
        _ => None,
    });
    let conversation_scope = rule.spec.targets.iter().find_map(|target| match target {
        PulseTargetSpec::Bot {
            member_id,
            conversation_scope,
            ..
        } if member_id == bot_id => Some(*conversation_scope),
        _ => None,
    });
    let trigger_kind = match &rule.spec.temporal {
        Some(PulseTemporalSpec::Cron { .. }) => "cron",
        Some(PulseTemporalSpec::Interval { .. }) => "interval",
        Some(PulseTemporalSpec::Once { .. }) => "once",
        Some(PulseTemporalSpec::InactivitySla { .. }) => "inactivity_sla",
        None => "event",
    };

    json!({
        "id": rule.id,
        "name": rule.spec.name,
        "description": rule.spec.description,
        "kind": if rule.spec.temporal.is_some() { "schedule" } else { "event" },
        "triggerKind": trigger_kind,
        "enabled": rule.enabled,
        "draftOnly": rule.draft_only,
        "evalMode": rule.spec.eval_mode,
        "temporal": rule.spec.temporal,
        "filter": rule.spec.filter,
        "prompt": prompt,
        "conversationScope": conversation_scope,
        "nextFireAt": rule.next_fire_at,
        "matchedCount": rule.matched_count,
        "lastRunAt": rule.spec.task_meta.as_ref().and_then(|m| m.last_run_at.as_deref()),
        "updatedAt": rule.updated_at,
    })
}

fn emit_automation_changed_events(ctx: &BotMcpToolsContext, bot_id: &str) {
    if let Some(events) = &ctx.events {
        events.emit(
            crate::pulse_runtime::PULSE_DECK_CHANGED_EVENT,
            json!({ "updatedAt": Utc::now().to_rfc3339() }),
        );
        events.emit(
            BOT_V2_HOST_EVENT,
            BotHostEvent::BotChanged {
                bot_id: bot_id.to_string(),
            },
        );
    }
}

async fn ensure_pulse_engine_ready(
    ctx: &BotMcpToolsContext,
) -> Result<&Arc<pulse::PulseEngine>, BotMcpToolError> {
    let engine = ctx.pulse_engine.as_ref().ok_or_else(|| {
        BotMcpToolError::Internal(
            "Pulse automation engine is not attached to Bot MCP tools".to_string(),
        )
    })?;
    ensure_pulse_schema(engine.store().pool())
        .await
        .map_err(|err| BotMcpToolError::Internal(format!("failed to ensure pulse schema: {err}")))?;
    Ok(engine)
}

async fn handle_bot_automation_list(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
) -> Result<Value, BotMcpToolError> {
    let builtins = ctx.memory.list_automations(&claims.bot_id).await?;
    let mut custom_views = Vec::new();
    if let Some(engine) = &ctx.pulse_engine {
        ensure_pulse_schema(engine.store().pool())
            .await
            .map_err(|err| {
                BotMcpToolError::Internal(format!("failed to ensure pulse schema: {err}"))
            })?;
        let rules = engine
            .store()
            .list_rules(None)
            .await
            .map_err(|err| BotMcpToolError::Internal(format!("failed to list pulse rules: {err}")))?;
        for rule in rules {
            if !is_builtin_pulse_rule(&rule) && rule_targets_bot(&rule, &claims.bot_id) {
                custom_views.push(format_custom_automation_view(&rule, &claims.bot_id));
            }
        }
    }

    Ok(json!({
        "botId": claims.bot_id,
        "builtinAutomations": builtins,
        "automations": custom_views,
    }))
}

async fn handle_bot_automation_upsert(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let requested_id = optional_non_empty_str(args, "automation_id").map(str::to_string);
    let requested_enabled = args.get("enabled").and_then(Value::as_bool);
    let requested_cron = optional_non_empty_str(args, "cron").map(str::to_string);

    // Case 1: Built-in Bot Home automation (`builtin:memory-tidy-up` / `builtin:look-around`).
    if let Some(ref raw_id) = requested_id
        && let Some(builtin_id) = normalize_builtin_automation_id(raw_id, &claims.bot_id)
    {
        let updated = ctx
            .memory
            .update_automation(
                &claims.bot_id,
                builtin_id,
                UpdateBotAutomationPatch {
                    enabled: requested_enabled,
                    schedule: requested_cron.map(Some),
                    model_id: None,
                    config_json: None,
                },
            )
            .await?;

        if let Some(engine) = &ctx.pulse_engine {
            ensure_pulse_schema(engine.store().pool())
                .await
                .map_err(|err| {
                    BotMcpToolError::Internal(format!("failed to ensure pulse schema: {err}"))
                })?;
            let all = ctx.memory.list_automations(&claims.bot_id).await?;
            let tidy = all.iter().find(|item| item.kind == BUILTIN_MEMORY_TIDY_UP_ID);
            let look_around = all.iter().find(|item| item.kind == BUILTIN_LOOK_AROUND_ID);
            crate::pulse_runtime::sync_bot_builtin_automations_with(
                engine,
                &claims.bot_id,
                tidy,
                look_around,
                Utc::now(),
            )
            .await
            .map_err(|err| BotMcpToolError::InvalidInput(err.to_string()))?;
        }

        emit_automation_changed_events(ctx, &claims.bot_id);
        return Ok(json!({
            "builtin": true,
            "automation": updated,
        }));
    }

    // Case 2: Custom Pulse automation scoped strictly to this Bot.
    let engine = ensure_pulse_engine_ready(ctx).await?;
    let existing_rule = if let Some(ref rule_id) = requested_id {
        let found = engine
            .store()
            .get_rule(rule_id)
            .await
            .map_err(|err| BotMcpToolError::Internal(format!("failed to load pulse rule: {err}")))?;
        if let Some(ref rule) = found {
            if is_builtin_pulse_rule(rule) {
                return Err(BotMcpToolError::InvalidInput(format!(
                    "automation `{rule_id}` is a host-managed built-in rule; pass `builtin:memory-tidy-up` or `builtin:look-around`"
                )));
            }
            if !rule_belongs_exclusively_to_bot(rule, &claims.bot_id) {
                return Err(BotMcpToolError::Forbidden(format!(
                    "cross-bot access denied: automation `{rule_id}` does not belong exclusively to bot `{}`",
                    claims.bot_id
                )));
            }
        }
        found
    } else {
        None
    };

    let requested_name = optional_non_empty_str(args, "name").map(str::to_string);
    let requested_description = optional_non_empty_str(args, "description").map(str::to_string);
    let requested_prompt = optional_non_empty_str(args, "prompt").map(str::to_string);
    let requested_trigger_kind = optional_non_empty_str(args, "trigger_kind");
    let requested_timezone = optional_non_empty_str(args, "timezone").map(str::to_string);
    let requested_weekdays_only = args.get("weekdays_only").and_then(Value::as_bool);
    let requested_every_seconds = args
        .get("every_seconds")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let requested_fire_at = optional_non_empty_str(args, "fire_at").map(str::to_string);
    let requested_source_kind = optional_non_empty_str(args, "source_kind");
    let requested_event_types: Option<Vec<String>> = args
        .get("event_types")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        });
    let requested_scope = match optional_non_empty_str(args, "conversation_scope") {
        Some(raw) => Some(parse_conversation_scope(raw)?),
        None => None,
    };

    let has_trigger_patch = requested_trigger_kind.is_some()
        || requested_cron.is_some()
        || requested_timezone.is_some()
        || requested_weekdays_only.is_some()
        || requested_every_seconds.is_some()
        || requested_fire_at.is_some()
        || requested_source_kind.is_some()
        || requested_event_types.is_some();

    let (enabled, mut spec, webhook_route_id) = if let Some(existing) = existing_rule {
        let next_enabled = requested_enabled.unwrap_or(existing.enabled);
        let mut spec = existing.spec;
        if let Some(name) = requested_name {
            spec.name = name;
        }
        if let Some(desc) = requested_description {
            spec.description = Some(desc);
        }
        for target in &mut spec.targets {
            if let PulseTargetSpec::Bot {
                prompt_template,
                conversation_scope,
                ..
            } = target
            {
                if let Some(ref prompt) = requested_prompt {
                    *prompt_template = prompt.clone();
                }
                if let Some(scope) = requested_scope {
                    *conversation_scope = scope;
                }
            }
        }
        if has_trigger_patch {
            apply_trigger_update(
                &mut spec,
                requested_trigger_kind,
                requested_cron.as_deref(),
                requested_timezone.as_deref(),
                requested_weekdays_only,
                requested_every_seconds,
                requested_fire_at.as_deref(),
                requested_source_kind,
                requested_event_types.as_deref(),
            )?;
        }
        spec.eval_mode = if next_enabled {
            PulseEvalMode::Auto
        } else {
            PulseEvalMode::Off
        };
        if let Some(meta) = spec.task_meta.as_mut() {
            meta.lifecycle_state = Some(if next_enabled {
                PulseTaskLifecycleState::Published
            } else {
                PulseTaskLifecycleState::Editing
            });
        }
        (next_enabled, spec, existing.webhook_route_id)
    } else {
        let name = requested_name.ok_or_else(|| {
            BotMcpToolError::InvalidInput(
                "`name` is required when creating a new custom automation".to_string(),
            )
        })?;
        let prompt = requested_prompt.ok_or_else(|| {
            BotMcpToolError::InvalidInput(
                "`prompt` is required when creating a new custom automation".to_string(),
            )
        })?;
        let next_enabled = requested_enabled.unwrap_or(true);
        let mut spec = PulseRuleSpec {
            name,
            description: requested_description,
            project_id: None,
            workspace_id: None,
            eval_mode: if next_enabled {
                PulseEvalMode::Auto
            } else {
                PulseEvalMode::Off
            },
            orchestrator: PresetOrchestratorKind::DirectReflex,
            filter: GateFilterAst::default(),
            temporal: None,
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![PulseTargetSpec::Bot {
                member_id: claims.bot_id.clone(),
                conversation_scope: requested_scope.unwrap_or(BotConversationScope::FixedPrimary),
                mailbox_policy: BotMailboxPolicy::FifoSerial,
                subscribe_thread: false,
                prompt_template: prompt,
                thread_id: None,
            }],
            callback: None,
            task_meta: Some(PulseTaskMeta {
                task_kind: Some(PulseTaskKind::FastTask),
                lifecycle_state: Some(if next_enabled {
                    PulseTaskLifecycleState::Published
                } else {
                    PulseTaskLifecycleState::Editing
                }),
                ..Default::default()
            }),
        };
        apply_trigger_update(
            &mut spec,
            requested_trigger_kind,
            requested_cron.as_deref(),
            requested_timezone.as_deref(),
            requested_weekdays_only,
            requested_every_seconds,
            requested_fire_at.as_deref(),
            requested_source_kind,
            requested_event_types.as_deref(),
        )?;
        (next_enabled, spec, None)
    };

    // Ensure `eval_mode` stays consistent with `enabled` and rule is live (never stuck in draftOnly).
    spec.eval_mode = if enabled {
        PulseEvalMode::Auto
    } else {
        PulseEvalMode::Off
    };

    let saved = engine
        .save_rule_with_draft(
            requested_id,
            enabled,
            false,
            MandateOrigin::ExplicitHuman,
            spec,
            webhook_route_id,
            Utc::now(),
        )
        .await
        .map_err(|err| BotMcpToolError::InvalidInput(err.to_string()))?;

    if !saved.enabled {
        engine.disarm_rule_sla(&saved.id);
    }

    emit_automation_changed_events(ctx, &claims.bot_id);

    Ok(json!({
        "builtin": false,
        "automation": format_custom_automation_view(&saved, &claims.bot_id),
        "rule": saved,
    }))
}

#[allow(clippy::too_many_arguments)]
fn apply_trigger_update(
    spec: &mut PulseRuleSpec,
    requested_trigger_kind: Option<&str>,
    cron: Option<&str>,
    timezone: Option<&str>,
    weekdays_only: Option<bool>,
    every_seconds: Option<u32>,
    fire_at: Option<&str>,
    source_kind: Option<&str>,
    event_types: Option<&[String]>,
) -> Result<(), BotMcpToolError> {
    let inferred_kind = requested_trigger_kind
        .map(str::to_ascii_lowercase)
        .or_else(|| {
            if cron.is_some() || timezone.is_some() || weekdays_only.is_some() {
                Some("cron".to_string())
            } else if every_seconds.is_some() {
                Some("interval".to_string())
            } else if fire_at.is_some() {
                Some("once".to_string())
            } else if source_kind.is_some() || event_types.is_some() {
                Some("event".to_string())
            } else {
                None
            }
        })
        .ok_or_else(|| {
            BotMcpToolError::InvalidInput(
                "specify a trigger (`cron`, `every_seconds`, `fire_at`, or `source_kind` + `event_types`)"
                    .to_string(),
            )
        })?;

    match inferred_kind.as_str() {
        "cron" => {
            let (prev_expr, prev_tz, prev_weekdays) = match &spec.temporal {
                Some(PulseTemporalSpec::Cron {
                    expression,
                    timezone,
                    weekdays_only,
                    ..
                }) => (
                    Some(expression.clone()),
                    Some(timezone.clone()),
                    *weekdays_only,
                ),
                _ => (None, None, false),
            };
            let expression = cron
                .map(str::to_string)
                .or(prev_expr)
                .ok_or_else(|| {
                    BotMcpToolError::InvalidInput(
                        "`cron` expression is required for cron automations (e.g. '0 8 * * *')"
                            .to_string(),
                    )
                })?;
            let tz = timezone
                .map(str::to_string)
                .or(prev_tz)
                .unwrap_or_else(|| "UTC".to_string());
            spec.temporal = Some(PulseTemporalSpec::Cron {
                expression,
                timezone: tz,
                weekdays_only: weekdays_only.unwrap_or(prev_weekdays),
                catch_up_once: true,
            });
            spec.filter.source_kinds = vec![EventSourceKind::TimeCron];
            spec.filter.event_types = vec![default_event_type_for_source_kind(EventSourceKind::TimeCron).to_string()];
        }
        "interval" => {
            let prev_secs = match &spec.temporal {
                Some(PulseTemporalSpec::Interval { every_seconds, .. }) => Some(*every_seconds),
                _ => None,
            };
            let secs = every_seconds.or(prev_secs).ok_or_else(|| {
                BotMcpToolError::InvalidInput(
                    "`every_seconds` (>= 60) is required for interval automations".to_string(),
                )
            })?;
            if secs < 60 {
                return Err(BotMcpToolError::InvalidInput(
                    "`every_seconds` must be at least 60".to_string(),
                ));
            }
            spec.temporal = Some(PulseTemporalSpec::Interval {
                every_seconds: secs,
                skip_if_busy: true,
            });
            spec.filter.source_kinds = vec![EventSourceKind::TimeInterval];
            spec.filter.event_types =
                vec![default_event_type_for_source_kind(EventSourceKind::TimeInterval).to_string()];
        }
        "once" => {
            let prev_fire_at = match &spec.temporal {
                Some(PulseTemporalSpec::Once { fire_at }) => Some(fire_at.clone()),
                _ => None,
            };
            let target_fire_at = fire_at
                .map(str::to_string)
                .or(prev_fire_at)
                .ok_or_else(|| {
                    BotMcpToolError::InvalidInput(
                        "`fire_at` (RFC3339 timestamp) is required for one-shot automations"
                            .to_string(),
                    )
                })?;
            spec.temporal = Some(PulseTemporalSpec::Once {
                fire_at: target_fire_at,
            });
            spec.filter.source_kinds = vec![EventSourceKind::TimeOnce];
            spec.filter.event_types =
                vec![default_event_type_for_source_kind(EventSourceKind::TimeOnce).to_string()];
        }
        "event" => {
            let kind = match source_kind {
                Some(raw) => parse_event_source_kind(raw)?,
                None => spec
                    .filter
                    .source_kinds
                    .first()
                    .copied()
                    .unwrap_or(EventSourceKind::WebhookStandard),
            };
            let resolved_events = match event_types {
                Some(list) if !list.is_empty() => list.to_vec(),
                _ if !spec.filter.event_types.is_empty() => spec.filter.event_types.clone(),
                _ => vec![default_event_type_for_source_kind(kind).to_string()],
            };
            spec.temporal = None;
            spec.filter.source_kinds = vec![kind];
            spec.filter.event_types = resolved_events;
        }
        other => {
            return Err(BotMcpToolError::InvalidInput(format!(
                "unsupported `trigger_kind` `{other}` (expected 'cron', 'interval', 'once', or 'event')"
            )));
        }
    }
    Ok(())
}

async fn handle_bot_automation_delete(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let automation_id = required_non_empty_str(args, "automation_id")?;
    if normalize_builtin_automation_id(automation_id, &claims.bot_id).is_some() {
        return Err(BotMcpToolError::InvalidInput(
            "built-in automations cannot be deleted; disable them with `bot_automation_upsert(enabled: false)`"
                .to_string(),
        ));
    }

    let engine = ensure_pulse_engine_ready(ctx).await?;
    let existing = engine
        .store()
        .get_rule(automation_id)
        .await
        .map_err(|err| BotMcpToolError::Internal(format!("failed to load pulse rule: {err}")))?
        .ok_or_else(|| BotMcpToolError::NotFound(format!("automation `{automation_id}`")))?;

    if is_builtin_pulse_rule(&existing) {
        return Err(BotMcpToolError::InvalidInput(
            "built-in automations cannot be deleted; disable them with `bot_automation_upsert(enabled: false)`"
                .to_string(),
        ));
    }
    if !rule_belongs_exclusively_to_bot(&existing, &claims.bot_id) {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: automation `{automation_id}` does not belong exclusively to bot `{}`",
            claims.bot_id
        )));
    }

    let deleted = engine
        .store()
        .delete_rule(automation_id)
        .await
        .map_err(|err| BotMcpToolError::Internal(format!("failed to delete pulse rule: {err}")))?;
    engine.disarm_rule_sla(automation_id);
    emit_automation_changed_events(ctx, &claims.bot_id);

    Ok(json!({
        "deleted": deleted,
        "automationId": automation_id,
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::str::FromStr;

    use api_types::bot_v2::{
        BotItemStatus, BotRecord, BotWorkerStatus, CreateBotRequest, WorkspaceTopologyAgent,
        WorkspaceTopologyHost, WorkspaceTopologyProject, WorkspaceTopologySnapshot,
    };
    use bots::{
        connectors::{
            DefaultBotConnectorService, SaveConnectorAccountInput, UpsertConnectorBindingInput,
        },
        home::FsBotHomeService,
        items::{
            DefaultBotWorkerOrchestrator, InMemoryWorkerExecutionAdapter, SqliteBotItemService,
            WorkerRespondOutcome,
        },
        memory::{DefaultBotMemoryService, UNTRUSTED_MEMORY_CLOSE_TAG, UNTRUSTED_MEMORY_OPEN_TAG},
    };
    use db::models::bot_v2::ensure_bot_v2_schema;
    use services::vault::MemoryVault;
    use sqlx::{
        SqlitePool,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    };
    use tempfile::TempDir;

    use super::*;
    use crate::product_mcp::{
        bot_coordinator_scopes, bot_coordinator_token_permissions, bot_worker_scopes,
        bot_worker_token_permissions,
    };

    pub(crate) struct TestFixture {
        pub(crate) _tmp: TempDir,
        pub(crate) ctx: BotMcpToolsContext,
        pub(crate) adapter: Arc<InMemoryWorkerExecutionAdapter>,
        pub(crate) bot_a: BotRecord,
        pub(crate) bot_b: BotRecord,
        pub(crate) offers: Arc<std::sync::Mutex<Vec<BotConnectorOffer>>>,
    }

    pub(crate) async fn setup_fixture() -> TestFixture {
        let tmp = TempDir::new().expect("tempdir");
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool: SqlitePool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory sqlite");
        ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");

        let homes = Arc::new(FsBotHomeService::new(pool.clone(), tmp.path().join("bots")));
        let bot_a = homes
            .create_bot(CreateBotRequest {
                name: "Alpha Bot".into(),
                slug: Some("alpha-bot".into()),
                default_agent_id: Some("claude_code".into()),
                default_model: Some("claude-sonnet-4-5".into()),
                soul_markdown: Some("# Alpha Soul\nCoordinate carefully.\n".into()),
                memory_markdown: Some(
                    "# Memory\n- Always verify tests before merge\n- [2026-11-29] Auth lives in crates/server\n"
                        .into(),
                ),
                ..Default::default()
            })
            .await
            .expect("create bot_a");
        let bot_b = homes
            .create_bot(CreateBotRequest {
                name: "Beta Bot".into(),
                slug: Some("beta-bot".into()),
                default_agent_id: Some("codex".into()),
                default_model: None,
                soul_markdown: Some("# Beta Soul\nSecret beta notes.\n".into()),
                memory_markdown: Some("# Memory\n- Beta private rule\n".into()),
                ..Default::default()
            })
            .await
            .expect("create bot_b");

        let item_service = Arc::new(SqliteBotItemService::new(pool.clone()));
        let adapter = Arc::new(InMemoryWorkerExecutionAdapter::new());
        adapter.set_topology(WorkspaceTopologySnapshot {
            generated_at: "2026-11-30T00:00:00Z".into(),
            hosts: vec![
                WorkspaceTopologyHost {
                    environment_id: "local".into(),
                    label: "Local MacBook".into(),
                    is_local: true,
                    online: true,
                },
                WorkspaceTopologyHost {
                    environment_id: "env-offline".into(),
                    label: "Offline Box".into(),
                    is_local: false,
                    online: false,
                },
            ],
            projects: vec![WorkspaceTopologyProject {
                project_id: "proj-dimo".into(),
                name: "Dimo".into(),
                environment_id: "local".into(),
                root_path: Some("/workspace/dimo".into()),
                default_branch: Some("main".into()),
            }],
            agents: vec![
                WorkspaceTopologyAgent {
                    agent_id: "claude_code".into(),
                    display_name: "Claude Code".into(),
                    available: true,
                    default_model: Some("claude-sonnet-4-5".into()),
                },
                WorkspaceTopologyAgent {
                    agent_id: "codex".into(),
                    display_name: "Codex".into(),
                    available: false,
                    default_model: None,
                },
            ],
        });

        let workers = Arc::new(DefaultBotWorkerOrchestrator::new(
            item_service.clone(),
            adapter.clone(),
        ));
        let memory = Arc::new(DefaultBotMemoryService::with_noop_model(pool.clone()));
        let pulse_engine = Arc::new(pulse::PulseEngine::new(pool.clone()));
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool, vault));

        // Seed connector accounts & one inheritable + one non-inheritable binding for bot_a.
        let gh_account = connectors
            .save_account(SaveConnectorAccountInput {
                id: None,
                provider: "github".into(),
                label: "Work GitHub".into(),
                auth_kind: api_types::bot_v2::ConnectorAuthKind::Oauth,
                status: ConnectorAccountStatus::Active,
                secret_payload: Some(json!({ "token": "ghp_supersecret1234567890abcd" })),
            })
            .await
            .expect("save github account");
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: bot_a.id.clone(),
                binding_id: "github".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(gh_account.id.clone()),
                config_json: json!({ "endpoint": "https://api.github.example/mcp" }),
                allowed_tools: vec!["list_prs".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind github");
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: bot_a.id.clone(),
                binding_id: "private-crm".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": "https://crm.example/mcp" }),
                allowed_tools: vec!["read_deals".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind private-crm");

        let offers = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink_offers = offers.clone();
        let ctx = BotMcpToolsContext::new(homes, item_service, workers, memory, connectors)
            .with_pulse_engine(pulse_engine)
            .with_offer_sink(Arc::new(move |offer| {
                sink_offers.lock().unwrap().push(offer);
            }));

        TestFixture {
            _tmp: tmp,
            ctx,
            adapter,
            bot_a,
            bot_b,
            offers,
        }
    }

    #[test]
    fn exposes_all_18_bot_v2_tool_schemas_with_strict_definitions() {
        let schemas = bot_v2_tool_schemas();
        assert_eq!(schemas, delegation_proto::bot_v2_tool_schemas());
        assert_eq!(schemas.len(), 18);
        let names: Vec<&str> = schemas
            .iter()
            .map(|schema| schema["name"].as_str().expect("tool name"))
            .collect();
        assert_eq!(names, BOT_V2_TOOL_NAMES);

        for schema in &schemas {
            assert!(
                schema["description"]
                    .as_str()
                    .is_some_and(|d| !d.trim().is_empty())
            );
            assert_eq!(schema["inputSchema"]["type"], "object");
            assert_eq!(schema["inputSchema"]["additionalProperties"], false);
        }
        let connector_offer = schemas
            .iter()
            .find(|s| s["name"] == "connector_offer")
            .expect("connector_offer schema");
        assert_eq!(
            connector_offer["inputSchema"]["properties"]["connector_kind"]["enum"],
            json!(["mcp_server", "im_channel", "pulse_source"])
        );
        for ro in BOT_V2_READ_ONLY_TOOLS {
            let schema = schemas.iter().find(|s| s["name"] == *ro).expect("ro tool");
            assert_eq!(schema["annotations"]["readOnlyHint"], true, "{ro}");
        }
    }

    #[tokio::test]
    async fn item_lifecycle_and_worker_dispatch_batch_inspect_steer_respond_cancel() {
        let fx = setup_fixture().await;
        let claims = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
        let perms = bot_coordinator_token_permissions();
        let scopes = bot_coordinator_scopes();

        // 1. bot_item_create
        let created = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "bot_item_create",
            json!({
                "title": "Fix auth regression",
                "summary": "Check token refresh path and add tests",
                "priority": "high"
            }),
        )
        .await
        .expect("create item");
        let item_id = created["item"]["id"].as_str().unwrap().to_string();
        assert_eq!(created["item"]["version"], 1);
        assert_eq!(created["item"]["status"], "open");

        // 2. bot_item_update with optimistic lock
        let updated = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "bot_item_update",
            json!({
                "item_id": item_id,
                "expected_version": 1,
                "status": "working",
                "summary": "Updated brief"
            }),
        )
        .await
        .expect("update item");
        assert_eq!(updated["item"]["version"], 2);
        assert_eq!(updated["item"]["status"], "working");

        // Stale expected_version fails with Conflict
        let conflict = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "bot_item_update",
            json!({
                "item_id": item_id,
                "expected_version": 1,
                "title": "Stale"
            }),
        )
        .await
        .expect_err("stale version must conflict");
        assert_eq!(conflict.code(), "conflict");

        // 3. bot_item_list
        let listed = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "bot_item_list",
            json!({ "status": "working" }),
        )
        .await
        .expect("list items");
        assert_eq!(listed["count"], 1);

        // 4. worker_dispatch with inheritable connector grant
        let dispatched = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "worker_dispatch",
            json!({
                "item_id": item_id,
                "prompt": "Fix refresh logic",
                "role_label": "Backend",
                "host": "local",
                "project": "proj-dimo",
                "worktree": "new_worktree",
                "agent_id": "claude_code",
                "connector_grants": ["github"]
            }),
        )
        .await
        .expect("dispatch worker");
        let worker_id = dispatched["worker"]["id"].as_str().unwrap().to_string();
        assert_eq!(dispatched["worker"]["status"], "running");

        // Non-inheritable connector grant is rejected
        let denied_grant = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "worker_dispatch",
            json!({
                "item_id": item_id,
                "prompt": "Read CRM",
                "connector_grants": ["private-crm"]
            }),
        )
        .await
        .expect_err("non-inheritable connector grant must fail");
        assert_eq!(denied_grant.code(), "forbidden");

        // 5. worker_batch_dispatch
        let batch = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "worker_batch_dispatch",
            json!({
                "workers": [
                    { "item_id": item_id, "prompt": "Write unit tests", "role_label": "Tests" },
                    { "item_id": item_id, "prompt": "Audit docs", "role_label": "Docs" }
                ]
            }),
        )
        .await
        .expect("batch dispatch");
        assert_eq!(batch["count"], 2);

        // 6. worker_inspect
        let inspected = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "worker_inspect",
            json!({ "worker_run_id": worker_id }),
        )
        .await
        .expect("inspect worker");
        assert_eq!(inspected["worker"]["id"], worker_id);

        // 7. worker_steer
        let steered = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "worker_steer",
            json!({
                "worker_run_id": worker_id,
                "instruction": "Also cover clock skew edge case"
            }),
        )
        .await
        .expect("steer worker");
        assert_eq!(steered["worker"]["status"], "running");

        // 8. worker_respond (escalation path)
        let worker_conv_id = dispatched["worker"]["conversationId"]
            .as_str()
            .expect("worker conversationId")
            .to_string();
        fx.adapter.enqueue_respond_outcome(
            worker_conv_id,
            WorkerRespondOutcome::EscalateToHuman {
                reason: "Needs human approval to push force".into(),
                payload: Some(json!({ "command": "git push --force" })),
            },
        );
        let responded = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "worker_respond",
            json!({
                "worker_run_id": worker_id,
                "response": { "decision": "approve" }
            }),
        )
        .await
        .expect("respond worker");
        assert_eq!(
            responded["worker"]["status"],
            BotWorkerStatus::WaitingForInput.as_str()
        );
        let escalated_item = fx.ctx.items.get_item(&item_id).await.unwrap();
        assert_eq!(escalated_item.status, BotItemStatus::NeedsYou);

        // 9. worker_cancel
        let cancelled = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "worker_cancel",
            json!({
                "worker_run_id": worker_id,
                "reason": "superseded"
            }),
        )
        .await
        .expect("cancel worker");
        assert_eq!(
            cancelled["worker"]["status"],
            BotWorkerStatus::Cancelled.as_str()
        );
    }

    #[tokio::test]
    async fn workspace_topology_connector_offer_and_memory_tools() {
        let fx = setup_fixture().await;
        let claims = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
        let perms = bot_coordinator_token_permissions();
        let scopes = bot_coordinator_scopes();

        // 1. workspace_topology filtering
        let topo = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "workspace_topology",
            json!({ "include_offline_hosts": false, "include_unavailable_agents": false }),
        )
        .await
        .expect("workspace_topology");
        assert_eq!(topo["topology"]["hosts"].as_array().unwrap().len(), 1);
        assert_eq!(topo["topology"]["agents"].as_array().unwrap().len(), 1);
        assert_eq!(topo["topology"]["projects"].as_array().unwrap().len(), 1);

        // 2. connector_offer emits inline UI offer card without exposing secrets
        let offer_res = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "connector_offer",
            json!({
                "provider": "linear",
                "connector_kind": "mcp_server",
                "reason": "Track issue state transitions",
                "suggested_allowed_tools": ["list_issues", "update_issue"],
                "inheritable_by_workers": true
            }),
        )
        .await
        .expect("connector_offer");
        assert_eq!(offer_res["emitted"], true);
        assert_eq!(offer_res["guidedWizard"], true);
        assert_eq!(offer_res["alreadyBound"], false);
        assert_eq!(offer_res["offer"]["suggestedBindingId"], "linear");
        assert_eq!(
            offer_res["offerRecord"]["suggestedConfig"]["guidedWizard"],
            true
        );
        assert_eq!(
            offer_res["offerRecord"]["suggestedConfig"]["provider"],
            "linear"
        );
        assert!(
            offer_res["message"]
                .as_str()
                .unwrap_or_default()
                .contains("service offer card")
        );
        assert_eq!(fx.offers.lock().unwrap().len(), 1);

        let google_offer = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "connector_offer",
            json!({
                "provider": "google",
                "connector_kind": "mcp_server",
                "reason": "Connect Gmail and Calendar"
            }),
        )
        .await
        .expect("google connector_offer");
        assert_eq!(google_offer["emitted"], true);
        assert_eq!(google_offer["guidedWizard"], true);
        assert_eq!(google_offer["offerRecord"]["name"], "Google");
        assert_eq!(
            google_offer["offerRecord"]["suggestedConfig"]["provider"],
            "google"
        );
        assert_eq!(fx.offers.lock().unwrap().len(), 2);

        // 3. memory_read respects prompt-injection data fence
        let read = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_read",
            json!({ "target": "memory" }),
        )
        .await
        .expect("memory_read");
        let content = read["content"].as_str().unwrap();
        assert!(content.starts_with(UNTRUSTED_MEMORY_OPEN_TAG));
        assert!(content.ends_with(UNTRUSTED_MEMORY_CLOSE_TAG));
        assert!(content.contains("Auth lives in crates/server"));

        // 4. memory_write rejects secrets
        let secret_err = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_write",
            json!({
                "target": "memory",
                "op": "add",
                "content": "token: ghp_1234567890abcdefghij123456"
            }),
        )
        .await
        .expect_err("secret write must be rejected");
        assert_eq!(secret_err.code(), "guard_rejected");

        // 5. memory_write add -> remove -> Re-add Guard blocks re-insertion!
        call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_write",
            json!({
                "target": "memory",
                "op": "add",
                "content": "Staging cluster is eu-west-2"
            }),
        )
        .await
        .expect("memory add");

        call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_write",
            json!({
                "target": "memory",
                "op": "remove",
                "match_text": "Staging cluster is eu-west-2",
                "reason": "cluster retired"
            }),
        )
        .await
        .expect("memory remove");

        let readd_err = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_write",
            json!({
                "target": "memory",
                "op": "add",
                "content": "staging cluster is eu-west-2"
            }),
        )
        .await
        .expect_err("14-day Re-add Guard must block re-adding deleted fact");
        assert_eq!(readd_err.code(), "guard_rejected");

        // 6. memory_write topic + memory_search across MEMORY.md & topics
        call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_write",
            json!({
                "target": "topic",
                "topic": "release-checklist",
                "content": "# Release Checklist\n- Verify SQLx offline cache before tagging"
            }),
        )
        .await
        .expect("topic write");

        let search = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_search",
            json!({ "query": "SQLx offline" }),
        )
        .await
        .expect("memory_search");
        assert_eq!(search["count"], 1);
        let hit_line = search["hits"][0]["line"].as_str().unwrap();
        assert!(hit_line.contains(UNTRUSTED_MEMORY_OPEN_TAG));
        assert!(hit_line.contains("SQLx offline"));
    }

    #[tokio::test]
    async fn enforces_cross_bot_isolation_and_worker_role_restrictions() {
        let fx = setup_fixture().await;
        let coord_a = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
        let coord_b = BotMcpCallerClaims::coordinator(&fx.bot_b.id);
        let coord_perms = bot_coordinator_token_permissions();
        let coord_scopes = bot_coordinator_scopes();

        // Bot A creates an item and dispatches a worker.
        let item_a = call_bot_v2_tool(
            &fx.ctx,
            &coord_a,
            &coord_perms,
            &coord_scopes,
            "bot_item_create",
            json!({ "title": "Bot A confidential task" }),
        )
        .await
        .expect("create item A");
        let item_a_id = item_a["item"]["id"].as_str().unwrap().to_string();

        let worker_a = call_bot_v2_tool(
            &fx.ctx,
            &coord_a,
            &coord_perms,
            &coord_scopes,
            "worker_dispatch",
            json!({ "item_id": item_a_id, "prompt": "Work on A" }),
        )
        .await
        .expect("dispatch worker A");
        let worker_a_id = worker_a["worker"]["id"].as_str().unwrap().to_string();

        // Cross-bot attacks by Bot B MUST ALL FAIL with Forbidden:
        let err = call_bot_v2_tool(
            &fx.ctx,
            &coord_b,
            &coord_perms,
            &coord_scopes,
            "bot_item_list",
            json!({ "bot_id": fx.bot_a.id }),
        )
        .await
        .expect_err("Bot B cannot list Bot A's items");
        assert_eq!(err.code(), "forbidden");

        let err = call_bot_v2_tool(
            &fx.ctx,
            &coord_b,
            &coord_perms,
            &coord_scopes,
            "bot_item_update",
            json!({ "item_id": item_a_id, "expected_version": 1, "title": "Hijacked" }),
        )
        .await
        .expect_err("Bot B cannot mutate Bot A's item");
        assert_eq!(err.code(), "forbidden");

        let err = call_bot_v2_tool(
            &fx.ctx,
            &coord_b,
            &coord_perms,
            &coord_scopes,
            "worker_dispatch",
            json!({ "item_id": item_a_id, "prompt": "Hijack worker" }),
        )
        .await
        .expect_err("Bot B cannot dispatch worker on Bot A's item");
        assert_eq!(err.code(), "forbidden");

        for tool in [
            "worker_inspect",
            "worker_steer",
            "worker_cancel",
            "worker_respond",
        ] {
            let args = match tool {
                "worker_steer" => json!({ "worker_run_id": worker_a_id, "instruction": "evil" }),
                "worker_respond" => json!({ "worker_run_id": worker_a_id, "response": "approve" }),
                _ => json!({ "worker_run_id": worker_a_id }),
            };
            let err = call_bot_v2_tool(&fx.ctx, &coord_b, &coord_perms, &coord_scopes, tool, args)
                .await
                .expect_err("Bot B cannot touch Bot A's worker");
            assert_eq!(err.code(), "forbidden", "tool={tool}");
        }

        let err = call_bot_v2_tool(
            &fx.ctx,
            &coord_b,
            &coord_perms,
            &coord_scopes,
            "memory_read",
            json!({ "bot_id": fx.bot_a.id }),
        )
        .await
        .expect_err("Bot B cannot read Bot A's memory");
        assert_eq!(err.code(), "forbidden");

        // Worker role restrictions:
        let worker_claims =
            BotMcpCallerClaims::worker(&fx.bot_a.id, &worker_a_id, vec!["github".into()]);
        let worker_perms = bot_worker_token_permissions();
        let worker_scopes = bot_worker_scopes();

        for denied_tool in [
            "bot_item_create",
            "bot_item_update",
            "worker_dispatch",
            "worker_batch_dispatch",
            "worker_steer",
            "worker_cancel",
            "worker_respond",
            "connector_offer",
            "memory_write",
        ] {
            let err = call_bot_v2_tool(
                &fx.ctx,
                &worker_claims,
                &worker_perms,
                &worker_scopes,
                denied_tool,
                json!({}),
            )
            .await
            .expect_err("BotWorker must be denied coordinator-only tools");
            assert_eq!(err.code(), "forbidden", "denied_tool={denied_tool}");
        }

        // Worker CAN inspect itself, read topology, and read/search own Bot's memory:
        let self_inspect = call_bot_v2_tool(
            &fx.ctx,
            &worker_claims,
            &worker_perms,
            &worker_scopes,
            "worker_inspect",
            json!({ "worker_run_id": worker_a_id }),
        )
        .await
        .expect("worker can self-inspect");
        assert_eq!(self_inspect["worker"]["id"], worker_a_id);

        let other_inspect = call_bot_v2_tool(
            &fx.ctx,
            &worker_claims,
            &worker_perms,
            &worker_scopes,
            "worker_inspect",
            json!({ "worker_run_id": "some-other-worker" }),
        )
        .await
        .expect_err("worker cannot inspect another worker");
        assert_eq!(other_inspect.code(), "forbidden");

        let worker_mem = call_bot_v2_tool(
            &fx.ctx,
            &worker_claims,
            &worker_perms,
            &worker_scopes,
            "memory_read",
            json!({ "target": "memory" }),
        )
        .await
        .expect("worker can read own bot memory");
        assert!(
            worker_mem["content"]
                .as_str()
                .unwrap()
                .contains(UNTRUSTED_MEMORY_OPEN_TAG)
        );
    }

    #[tokio::test]
    async fn memory_write_topic_remove_deletes_lines_and_files_and_serializes_concurrent_writes() {
        let fx = setup_fixture().await;
        let claims = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
        let perms = bot_coordinator_token_permissions();
        let scopes = bot_coordinator_scopes();

        // 1. Create a topic file with two entries.
        call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_write",
            json!({
                "target": "topic",
                "op": "add",
                "topic": "deploy-notes",
                "content": "# Deploy Notes\n- Keep canary at 10%\n- Obsolete staging flag"
            }),
        )
        .await
        .expect("create topic");

        // 2. Remove a single matching line from topic.
        let line_rm = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_write",
            json!({
                "target": "topic",
                "op": "remove",
                "topic": "deploy-notes",
                "match_text": "Obsolete staging flag"
            }),
        )
        .await
        .expect("remove line from topic");
        assert_eq!(line_rm["removed"], true);
        assert_eq!(line_rm["deletedFile"], false);

        let after_line_rm = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_read",
            json!({ "target": "topic", "topic": "deploy-notes", "fenced": false }),
        )
        .await
        .expect("read topic after line removal");
        let text = after_line_rm["content"].as_str().unwrap();
        assert!(text.contains("Keep canary at 10%"));
        assert!(!text.contains("Obsolete staging flag"));

        // 3. Remove entire topic file when match_text is omitted.
        let file_rm = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_write",
            json!({
                "target": "topic",
                "op": "remove",
                "topic": "deploy-notes"
            }),
        )
        .await
        .expect("delete entire topic file");
        assert_eq!(file_rm["removed"], true);
        assert_eq!(file_rm["deletedFile"], true);

        let missing = call_bot_v2_tool(
            &fx.ctx,
            &claims,
            &perms,
            &scopes,
            "memory_read",
            json!({ "target": "topic", "topic": "deploy-notes" }),
        )
        .await
        .expect_err("deleted topic should not be readable");
        assert_eq!(missing.code(), "not_found");

        // 4. Concurrent memory_write calls on the same bot must not lose updates.
        let mut handles = Vec::new();
        for idx in 0..8 {
            let ctx = fx.ctx.clone();
            let claims = claims.clone();
            let scopes = scopes.clone();
            handles.push(tokio::spawn(async move {
                call_bot_v2_tool(
                    &ctx,
                    &claims,
                    &perms,
                    &scopes,
                    "memory_write",
                    json!({
                        "target": "memory",
                        "op": "add",
                        "dated": false,
                        "content": format!("Concurrent fact #{idx}")
                    }),
                )
                .await
                .expect("concurrent write should succeed")
            }));
        }
        for handle in handles {
            handle.await.expect("join handle");
        }

        let snapshot = fx
            .ctx
            .memory
            .get_memory_snapshot(&fx.bot_a.id)
            .await
            .expect("read final memory snapshot");
        for idx in 0..8 {
            assert!(
                snapshot
                    .memory_markdown
                    .contains(&format!("Concurrent fact #{idx}")),
                "lost concurrent memory_write entry #{idx}"
            );
        }
    }

    #[tokio::test]
    async fn bot_automation_lifecycle_enables_promotes_drafts_and_isolates_bots() {
        let fx = setup_fixture().await;
        let claims_a = BotMcpCallerClaims::coordinator(&fx.bot_a.id);
        let claims_b = BotMcpCallerClaims::coordinator(&fx.bot_b.id);
        let worker_a = BotMcpCallerClaims::worker(&fx.bot_a.id, "worker-auto-1", Vec::new());
        let coord_perms = bot_coordinator_token_permissions();
        let coord_scopes = bot_coordinator_scopes();
        let worker_perms = bot_worker_token_permissions();
        let worker_scopes = bot_worker_scopes();

        // 1. Create and immediately enable a daily Asia/Shanghai cron automation.
        let created = call_bot_v2_tool(
            &fx.ctx,
            &claims_a,
            &coord_perms,
            &coord_scopes,
            "bot_automation_upsert",
            json!({
                "name": "Gmail 每日晨报",
                "description": "每天早上 8 点汇总过去 24 小时重要邮件",
                "trigger_kind": "cron",
                "cron": "0 8 * * *",
                "timezone": "Asia/Shanghai",
                "prompt": "读取过去 24 小时的 Gmail 邮件并输出重要邮件、待回复事项和截止时间。",
                "enabled": true
            }),
        )
        .await
        .expect("create daily cron automation");
        assert_eq!(created["builtin"], false);
        assert_eq!(created["automation"]["enabled"], true);
        assert_eq!(created["automation"]["draftOnly"], false);
        assert_eq!(created["automation"]["evalMode"], "auto");
        assert_eq!(created["automation"]["triggerKind"], "cron");
        assert!(
            created["automation"]["nextFireAt"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "enabled cron rule should schedule nextFireAt"
        );
        let rule_id = created["automation"]["id"]
            .as_str()
            .expect("rule id")
            .to_string();

        // 2. List automations for bot_a sees the new rule and built-ins; bot_b does not.
        let list_a = call_bot_v2_tool(
            &fx.ctx,
            &claims_a,
            &coord_perms,
            &coord_scopes,
            "bot_automation_list",
            json!({}),
        )
        .await
        .expect("list bot_a automations");
        let custom_a = list_a["automations"].as_array().expect("automations array");
        assert_eq!(custom_a.len(), 1);
        assert_eq!(custom_a[0]["id"], rule_id);
        assert_eq!(custom_a[0]["enabled"], true);

        let list_b = call_bot_v2_tool(
            &fx.ctx,
            &claims_b,
            &coord_perms,
            &coord_scopes,
            "bot_automation_list",
            json!({}),
        )
        .await
        .expect("list bot_b automations");
        assert!(list_b["automations"].as_array().unwrap().is_empty());

        // 3. Pause then re-enable the automation.
        let paused = call_bot_v2_tool(
            &fx.ctx,
            &claims_a,
            &coord_perms,
            &coord_scopes,
            "bot_automation_upsert",
            json!({ "automation_id": rule_id, "enabled": false }),
        )
        .await
        .expect("pause automation");
        assert_eq!(paused["automation"]["enabled"], false);
        assert_eq!(paused["automation"]["evalMode"], "off");

        let resumed = call_bot_v2_tool(
            &fx.ctx,
            &claims_a,
            &coord_perms,
            &coord_scopes,
            "bot_automation_upsert",
            json!({ "automation_id": rule_id, "enabled": true }),
        )
        .await
        .expect("resume automation");
        assert_eq!(resumed["automation"]["enabled"], true);
        assert_eq!(resumed["automation"]["draftOnly"], false);
        assert_eq!(resumed["automation"]["evalMode"], "auto");

        // 4. Promote an existing draft-only Pulse rule owned by bot_a to enabled + live.
        let engine = fx.ctx.pulse_engine.as_ref().expect("pulse engine");
        let draft_spec = PulseRuleSpec {
            name: "Draft Briefing".into(),
            description: None,
            project_id: None,
            workspace_id: None,
            eval_mode: PulseEvalMode::Off,
            orchestrator: PresetOrchestratorKind::DirectReflex,
            filter: GateFilterAst {
                source_kinds: vec![EventSourceKind::TimeCron],
                event_types: vec!["time.cron.tick".into()],
                ..Default::default()
            },
            temporal: Some(PulseTemporalSpec::Cron {
                expression: "0 9 * * *".into(),
                timezone: "Asia/Shanghai".into(),
                weekdays_only: true,
                catch_up_once: false,
            }),
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![PulseTargetSpec::Bot {
                member_id: fx.bot_a.id.clone(),
                conversation_scope: BotConversationScope::FixedPrimary,
                mailbox_policy: BotMailboxPolicy::FifoSerial,
                subscribe_thread: false,
                prompt_template: "Send briefing".into(),
                thread_id: None,
            }],
            callback: None,
            task_meta: None,
        };
        let draft_rule = engine
            .save_rule_with_draft(
                None,
                false,
                true,
                MandateOrigin::TrustedInternal,
                draft_spec,
                None,
                Utc::now(),
            )
            .await
            .expect("save draft rule");
        assert!(draft_rule.draft_only);
        assert!(!draft_rule.enabled);

        let promoted = call_bot_v2_tool(
            &fx.ctx,
            &claims_a,
            &coord_perms,
            &coord_scopes,
            "bot_automation_upsert",
            json!({ "automation_id": draft_rule.id, "enabled": true }),
        )
        .await
        .expect("promote draft rule");
        assert_eq!(promoted["automation"]["enabled"], true);
        assert_eq!(promoted["automation"]["draftOnly"], false);
        assert_eq!(promoted["automation"]["evalMode"], "auto");

        // 5. Update built-in `builtin:look-around` automation and sync to Pulse.
        let builtin_updated = call_bot_v2_tool(
            &fx.ctx,
            &claims_a,
            &coord_perms,
            &coord_scopes,
            "bot_automation_upsert",
            json!({
                "automation_id": "builtin:look-around",
                "enabled": true,
                "cron": "0 */2 * * *"
            }),
        )
        .await
        .expect("update builtin look-around");
        assert_eq!(builtin_updated["builtin"], true);
        assert_eq!(builtin_updated["automation"]["enabled"], true);

        // Built-in automations cannot be deleted.
        let builtin_del = call_bot_v2_tool(
            &fx.ctx,
            &claims_a,
            &coord_perms,
            &coord_scopes,
            "bot_automation_delete",
            json!({ "automation_id": "builtin:look-around" }),
        )
        .await
        .expect_err("builtin automation delete must fail");
        assert_eq!(builtin_del.code(), "invalid_input");

        // 6. Cross-bot isolation: bot_b cannot update or delete bot_a's automation.
        let cross_update = call_bot_v2_tool(
            &fx.ctx,
            &claims_b,
            &coord_perms,
            &coord_scopes,
            "bot_automation_upsert",
            json!({ "automation_id": rule_id, "enabled": false }),
        )
        .await
        .expect_err("bot_b must not mutate bot_a automation");
        assert_eq!(cross_update.code(), "forbidden");

        let cross_delete = call_bot_v2_tool(
            &fx.ctx,
            &claims_b,
            &coord_perms,
            &coord_scopes,
            "bot_automation_delete",
            json!({ "automation_id": rule_id }),
        )
        .await
        .expect_err("bot_b must not delete bot_a automation");
        assert_eq!(cross_delete.code(), "forbidden");

        // 7. Worker role is denied automation list/upsert/delete.
        for tool in [
            "bot_automation_list",
            "bot_automation_upsert",
            "bot_automation_delete",
        ] {
            let denied = call_bot_v2_tool(
                &fx.ctx,
                &worker_a,
                &worker_perms,
                &worker_scopes,
                tool,
                json!({}),
            )
            .await
            .expect_err("worker must be denied automation tools");
            assert_eq!(denied.code(), "forbidden", "{tool}");
        }

        // 8. Owner bot_a deletes its custom automation cleanly.
        let deleted = call_bot_v2_tool(
            &fx.ctx,
            &claims_a,
            &coord_perms,
            &coord_scopes,
            "bot_automation_delete",
            json!({ "automation_id": rule_id }),
        )
        .await
        .expect("delete custom automation");
        assert_eq!(deleted["deleted"], true);
        assert_eq!(deleted["automationId"], rule_id);
    }
}
