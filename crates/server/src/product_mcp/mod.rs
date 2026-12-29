//! Loopback HTTP entry for product MCP processes.

use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use application::{CommandRegistry, Principal, RegisteredCommand, SqliteConversationRepository};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use delegation::{
    AgentDelegationDefaults, DelegationListener, SecretVault, TokenEntry, TokenFeature,
    TokenPermissions, TokenRegistry,
    mode_limit::OrchestrationModeLimit,
    orchestration::{McpInvocationContext, OrchestrationService, orchestration_tool_schemas},
};
use delegation_proto::BrokerMessage;
use plugins::OfficialMcpRuntime;
use remote_protocol::CommandRequest;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::RwLock};
use uuid::Uuid;

use crate::{
    bot_mcp_tools::{
        BotMcpCallerClaims, BotMcpCallerRole, BotMcpToolsContext, BotMcpToolsHost,
        BotSessionTokenRegistry, SCOPE_BOT_AUTOMATION_READ, SCOPE_BOT_AUTOMATION_WRITE,
        SCOPE_BOT_CONNECTOR_OFFER, SCOPE_BOT_ITEM_READ, SCOPE_BOT_ITEM_WRITE,
        SCOPE_BOT_MEMORY_READ, SCOPE_BOT_MEMORY_WRITE, SCOPE_BOT_TOPOLOGY_READ,
        SCOPE_BOT_WORKER_CONTROL, SCOPE_BOT_WORKER_DISPATCH, SCOPE_BOT_WORKER_READ,
        SCOPE_BOT_WORKER_SELF_INSPECT, bot_v2_tool_schemas_for_caller, call_bot_v2_tool,
        is_bot_v2_tool,
    },
    browser_mcp_tools::{
        BrowserMcpToolsHost, browser_tool_schemas_for_service, call_browser_mcp_tool_with_project,
    },
};

static GLOBAL_BOT_TOOLS_HOST: OnceLock<BotMcpToolsHost> = OnceLock::new();
static GLOBAL_BOT_SESSION_TOKENS: OnceLock<Arc<BotSessionTokenRegistry>> = OnceLock::new();
static GLOBAL_BROWSER_TOOLS_HOST: OnceLock<BrowserMcpToolsHost> = OnceLock::new();
static ACTIVE_PRODUCT_MCP_STATE: OnceLock<std::sync::RwLock<Option<GatewayState>>> =
    OnceLock::new();

fn active_product_mcp_state_slot() -> &'static std::sync::RwLock<Option<GatewayState>> {
    ACTIVE_PRODUCT_MCP_STATE.get_or_init(|| std::sync::RwLock::new(None))
}

fn current_product_mcp_state() -> Option<GatewayState> {
    active_product_mcp_state_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Points the active product MCP runtime at the single main server port (`/api/v1/product-mcp`)
/// once the main dual-mode TCP listener is bound, without breaking external MCP clients.
pub(crate) fn bind_main_port_base(base: String) {
    if let Some(state) = current_product_mcp_state() {
        state.gate.set_http_base(Some(base));
    }
}

/// Router mounted under `/api/v1/product-mcp` on the single main dual-mode server port.
pub(crate) fn product_mcp_router() -> Router {
    Router::new()
        .route("/health", get(|| async { StatusCode::OK }))
        .route("/mcp", post(main_port_mcp_jsonrpc))
        .route("/internal/companion", post(main_port_companion))
        .route(
            "/internal/secrets/{secret_ref}",
            get(main_port_resolve_internal_secret),
        )
        .route(
            "/api/v1/call/{command}",
            post(main_port_v1_call).layer(DefaultBodyLimit::max(
                crate::runtime::MAX_COMMAND_BODY_BYTES,
            )),
        )
}

async fn main_port_mcp_jsonrpc(headers: HeaderMap, payload: Json<Value>) -> Response {
    let Some(state) = current_product_mcp_state() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    mcp_jsonrpc(State(state), headers, payload).await
}

async fn main_port_companion(headers: HeaderMap, message: Json<BrokerMessage>) -> Response {
    let Some(state) = current_product_mcp_state() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match companion(State(state), headers, message).await {
        Ok(resp) => resp.into_response(),
        Err(status) => status.into_response(),
    }
}

async fn main_port_resolve_internal_secret(
    headers: HeaderMap,
    secret_ref: Path<String>,
) -> Response {
    let Some(state) = current_product_mcp_state() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    resolve_internal_secret(State(state), headers, secret_ref).await
}

async fn main_port_v1_call(
    headers: HeaderMap,
    command: Path<String>,
    request: Json<CommandRequest<serde_json::Value>>,
) -> Response {
    let Some(state) = current_product_mcp_state() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    v1_call(State(state), headers, command, request).await
}

/// Returns the process-wide late-bound [`BrowserMcpToolsHost`] shared with the product MCP gateway.
pub fn global_browser_mcp_tools_host() -> BrowserMcpToolsHost {
    GLOBAL_BROWSER_TOOLS_HOST
        .get_or_init(BrowserMcpToolsHost::default)
        .clone()
}

/// Attaches the Host's native [`browser_host::BrowserService`] to the product MCP gateway.
pub async fn attach_product_mcp_browser_service(service: Arc<browser_host::BrowserService>) {
    global_browser_mcp_tools_host().attach(service).await;
}

/// Returns the process-wide late-bound [`BotMcpToolsHost`] shared with the product MCP gateway.
pub fn global_bot_mcp_tools_host() -> BotMcpToolsHost {
    GLOBAL_BOT_TOOLS_HOST
        .get_or_init(BotMcpToolsHost::default)
        .clone()
}

/// Attaches a concrete [`BotMcpToolsContext`] to the running product MCP gateway.
///
/// Designed for `W4-A` composition wiring without changing existing gateway constructors.
#[allow(dead_code)]
pub async fn attach_product_mcp_bot_tools(context: Arc<BotMcpToolsContext>) {
    global_bot_mcp_tools_host().attach(context).await;
}

/// Returns the process-wide [`BotSessionTokenRegistry`] binding session tokens and
/// conversation IDs to authenticated [`BotMcpCallerClaims`].
pub fn global_bot_session_tokens() -> Arc<BotSessionTokenRegistry> {
    GLOBAL_BOT_SESSION_TOKENS
        .get_or_init(|| Arc::new(BotSessionTokenRegistry::new()))
        .clone()
}

#[async_trait::async_trait]
pub trait ProductMcpSessionLookup: Send + Sync {
    async fn resolve(&self, conversation_id: Uuid) -> Option<(String, PathBuf)>;
    async fn is_space_session(&self, conversation_id: Uuid) -> bool;
    async fn resolve_project_id(&self, _conversation_id: Uuid) -> Option<Uuid> {
        None
    }
}

/// Late-bound application command registry attached once `HostRuntime::build`
/// finishes initializing `CommandRegistry`.
#[derive(Clone, Default)]
pub struct ProductMcpCommandHost {
    commands: Arc<RwLock<Option<CommandRegistry<SqliteConversationRepository>>>>,
}

impl ProductMcpCommandHost {
    pub async fn attach_commands(&self, commands: CommandRegistry<SqliteConversationRepository>) {
        *self.commands.write().await = Some(commands);
    }

    async fn commands(&self) -> Option<CommandRegistry<SqliteConversationRepository>> {
        self.commands.read().await.clone()
    }
}

#[derive(Clone)]
struct GatewayState {
    listener: Arc<DelegationListener>,
    tokens: Arc<TokenRegistry>,
    gate: Arc<OfficialMcpRuntime>,
    sessions: Arc<dyn ProductMcpSessionLookup>,
    command_host: ProductMcpCommandHost,
    orchestration: Option<Arc<OrchestrationService>>,
    bot_tools: BotMcpToolsHost,
    bot_sessions: Arc<BotSessionTokenRegistry>,
    browser_tools: BrowserMcpToolsHost,
    secret_vault: Arc<SecretVault>,
}

/// Registers the active product MCP gateway state without binding a standalone TCP listener
/// or spawning a detached `axum::serve` task. Requests are served through the single main
/// server port under `/api/v1/product-mcp` once [`bind_main_port_base`] populates the base URL.
#[allow(clippy::too_many_arguments)]
pub fn register_product_mcp_gateway(
    listener: Arc<DelegationListener>,
    tokens: Arc<TokenRegistry>,
    gate: Arc<OfficialMcpRuntime>,
    sessions: Arc<dyn ProductMcpSessionLookup>,
    command_host: ProductMcpCommandHost,
    orchestration: Option<Arc<OrchestrationService>>,
    secret_vault: Arc<SecretVault>,
) {
    let state = GatewayState {
        listener,
        tokens,
        gate,
        sessions,
        command_host,
        orchestration,
        bot_tools: global_bot_mcp_tools_host(),
        bot_sessions: global_bot_session_tokens(),
        browser_tools: global_browser_mcp_tools_host(),
        secret_vault,
    };
    *active_product_mcp_state_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(state);
}

pub async fn start_product_mcp_gateway(
    listener: Arc<DelegationListener>,
    tokens: Arc<TokenRegistry>,
    gate: Arc<OfficialMcpRuntime>,
    sessions: Arc<dyn ProductMcpSessionLookup>,
    command_host: ProductMcpCommandHost,
) -> Result<String, std::io::Error> {
    start_product_mcp_gateway_with_orchestration(
        listener,
        tokens,
        gate,
        sessions,
        command_host,
        None,
    )
    .await
}

pub async fn start_product_mcp_gateway_with_orchestration(
    listener: Arc<DelegationListener>,
    tokens: Arc<TokenRegistry>,
    gate: Arc<OfficialMcpRuntime>,
    sessions: Arc<dyn ProductMcpSessionLookup>,
    command_host: ProductMcpCommandHost,
    orchestration: Option<Arc<OrchestrationService>>,
) -> Result<String, std::io::Error> {
    start_product_mcp_gateway_with_orchestration_and_secrets(
        listener,
        tokens,
        gate,
        sessions,
        command_host,
        orchestration,
        Arc::new(SecretVault::new()),
    )
    .await
}

pub async fn start_product_mcp_gateway_with_orchestration_and_secrets(
    listener: Arc<DelegationListener>,
    tokens: Arc<TokenRegistry>,
    gate: Arc<OfficialMcpRuntime>,
    sessions: Arc<dyn ProductMcpSessionLookup>,
    command_host: ProductMcpCommandHost,
    orchestration: Option<Arc<OrchestrationService>>,
    secret_vault: Arc<SecretVault>,
) -> Result<String, std::io::Error> {
    start_product_mcp_gateway_full(
        listener,
        tokens,
        gate,
        sessions,
        command_host,
        orchestration,
        global_bot_mcp_tools_host(),
        global_bot_session_tokens(),
        secret_vault,
    )
    .await
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub async fn start_product_mcp_gateway_with_bot_tools(
    listener: Arc<DelegationListener>,
    tokens: Arc<TokenRegistry>,
    gate: Arc<OfficialMcpRuntime>,
    sessions: Arc<dyn ProductMcpSessionLookup>,
    command_host: ProductMcpCommandHost,
    orchestration: Option<Arc<OrchestrationService>>,
    bot_tools: BotMcpToolsHost,
    bot_sessions: Arc<BotSessionTokenRegistry>,
) -> Result<String, std::io::Error> {
    start_product_mcp_gateway_full(
        listener,
        tokens,
        gate,
        sessions,
        command_host,
        orchestration,
        bot_tools,
        bot_sessions,
        Arc::new(SecretVault::new()),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn start_product_mcp_gateway_full(
    listener: Arc<DelegationListener>,
    tokens: Arc<TokenRegistry>,
    gate: Arc<OfficialMcpRuntime>,
    sessions: Arc<dyn ProductMcpSessionLookup>,
    command_host: ProductMcpCommandHost,
    orchestration: Option<Arc<OrchestrationService>>,
    bot_tools: BotMcpToolsHost,
    bot_sessions: Arc<BotSessionTokenRegistry>,
    secret_vault: Arc<SecretVault>,
) -> Result<String, std::io::Error> {
    let listener_tcp = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener_tcp.local_addr()?;
    let base = format!("http://{addr}");
    gate.set_http_base(Some(base.clone()));
    let state = GatewayState {
        listener,
        tokens,
        gate,
        sessions,
        command_host,
        orchestration,
        bot_tools,
        bot_sessions,
        browser_tools: global_browser_mcp_tools_host(),
        secret_vault,
    };
    *active_product_mcp_state_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(state.clone());
    spawn_product_mcp_router(listener_tcp, state, base)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn start_product_mcp_gateway_with_isolated_browser(
    listener: Arc<DelegationListener>,
    tokens: Arc<TokenRegistry>,
    gate: Arc<OfficialMcpRuntime>,
    sessions: Arc<dyn ProductMcpSessionLookup>,
    command_host: ProductMcpCommandHost,
    orchestration: Option<Arc<OrchestrationService>>,
    bot_tools: BotMcpToolsHost,
    bot_sessions: Arc<BotSessionTokenRegistry>,
    browser_tools: BrowserMcpToolsHost,
) -> Result<String, std::io::Error> {
    let listener_tcp = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener_tcp.local_addr()?;
    let base = format!("http://{addr}");
    gate.set_http_base(Some(base.clone()));
    let state = GatewayState {
        listener,
        tokens,
        gate,
        sessions,
        command_host,
        orchestration,
        bot_tools,
        bot_sessions,
        browser_tools,
        secret_vault: Arc::new(SecretVault::new()),
    };
    spawn_product_mcp_router(listener_tcp, state, base)
}

fn spawn_product_mcp_router(
    listener_tcp: TcpListener,
    state: GatewayState,
    base: String,
) -> Result<String, std::io::Error> {
    let app = Router::new()
        .route("/health", get(|| async { StatusCode::OK }))
        .route("/mcp", post(mcp_jsonrpc))
        .route("/internal/companion", post(companion))
        .route(
            "/internal/secrets/{secret_ref}",
            get(resolve_internal_secret),
        )
        .route(
            "/api/v1/call/{command}",
            post(v1_call).layer(DefaultBodyLimit::max(
                crate::runtime::MAX_COMMAND_BODY_BYTES,
            )),
        )
        .with_state(state);
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener_tcp, app).await {
            tracing::warn!("product MCP gateway stopped: {error}");
        }
    });
    Ok(base)
}

async fn resolve_internal_secret(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    Path(secret_ref): Path<String>,
) -> Response {
    let Some(bearer) = extract_bearer(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !state.gate.is_valid_product_token(bearer) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let conversation_id = match headers
        .get("x-dimo-conversation-id")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => match Uuid::parse_str(raw) {
            Ok(id) => Some(id),
            Err(_) => {
                let mut resp = (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error_code": "secret_not_found" })),
                )
                    .into_response();
                resp.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                return resp;
            }
        },
        None => None,
    };

    let mut resp = match state
        .secret_vault
        .resolve_secret_ref(&secret_ref, conversation_id)
    {
        Some(plaintext) => (StatusCode::OK, Json(json!({ "value": plaintext }))).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error_code": "secret_not_found" })),
        )
            .into_response(),
    };
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())?;
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .or_else(|| trimmed.strip_prefix("BEARER "))
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

fn superagent_scopes() -> BTreeSet<String> {
    let mut scopes = RegisteredCommand::all()
        .into_iter()
        .map(|cmd| cmd.required_scope().to_owned())
        .collect::<BTreeSet<_>>();
    for extra in [
        "workspace.write",
        "artifact.read",
        "artifact.preview",
        "plugin.read",
        "plugin.write",
        "plugin.surface",
        "delegation.read",
        "delegation.cancel",
    ] {
        scopes.insert(extra.to_owned());
    }
    scopes
}

/// Least-privilege scopes for a Bot v2 Coordinator session (ADR-0095).
///
/// Grants the Bot v2 Coordinator tool family, Pulse/Workflow/Search/Bot/Group
/// command scopes, declared plugin CLI read/invoke visibility (`plugin.read`,
/// `plugin.cli`), and read-only topology/orchestration visibility, explicitly
/// excluding unrestricted global admin scopes (`plugin.write`, `plugin.surface`,
/// `workspace.write`, `delegation.cancel`).
pub fn bot_coordinator_scopes() -> BTreeSet<String> {
    [
        SCOPE_BOT_ITEM_READ,
        SCOPE_BOT_ITEM_WRITE,
        SCOPE_BOT_WORKER_DISPATCH,
        SCOPE_BOT_WORKER_READ,
        SCOPE_BOT_WORKER_CONTROL,
        SCOPE_BOT_TOPOLOGY_READ,
        SCOPE_BOT_CONNECTOR_OFFER,
        SCOPE_BOT_MEMORY_READ,
        SCOPE_BOT_MEMORY_WRITE,
        SCOPE_BOT_AUTOMATION_READ,
        SCOPE_BOT_AUTOMATION_WRITE,
        "automation.read",
        "automation.write",
        "workflow.read",
        "workflow.write",
        "workflow.run",
        "workflow.approve",
        "conversation.read",
        "conversation.write",
        "application.call",
        "plugin.read",
        "plugin.cli",
        "workspace.read",
        "project.read",
        "delegation.read",
        "artifact.read",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Minimal least-privilege scopes for a dispatched Bot Worker session (ADR-0095).
///
/// Excludes `bot_item_create`/`bot_item_update`, `worker_dispatch`, `worker_steer`,
/// `worker_cancel`, `worker_respond`, `connector_offer`, `memory_write`, and all
/// Host admin/plugin/workspace mutation scopes.
pub fn bot_worker_scopes() -> BTreeSet<String> {
    [
        SCOPE_BOT_MEMORY_READ,
        SCOPE_BOT_TOPOLOGY_READ,
        SCOPE_BOT_WORKER_SELF_INSPECT,
        "artifact.read",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Least-privilege [`TokenPermissions`] for a Bot v2 Coordinator session.
pub fn bot_coordinator_token_permissions() -> TokenPermissions {
    TokenPermissions {
        delegation: true,
        feedback: true,
        ask: true,
        session_info: true,
        session_control: false,
        workspace_write: false,
        collaboration: true,
        space_session: true,
    }
}

/// Minimal least-privilege [`TokenPermissions`] for a dispatched Bot Worker session.
pub fn bot_worker_token_permissions() -> TokenPermissions {
    TokenPermissions {
        delegation: false,
        feedback: true,
        ask: true,
        session_info: false,
        session_control: false,
        workspace_write: false,
        collaboration: false,
        space_session: false,
    }
}

fn scopes_for_bot_claims(claims: &BotMcpCallerClaims) -> BTreeSet<String> {
    match claims.role {
        BotMcpCallerRole::Coordinator => bot_coordinator_scopes(),
        BotMcpCallerRole::Worker => {
            let mut scopes = bot_worker_scopes();
            if claims.allow_worker_fanout {
                scopes.insert(SCOPE_BOT_WORKER_DISPATCH.to_owned());
            }
            scopes
        }
    }
}

async fn v1_call(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    Path(command): Path<String>,
    Json(request): Json<CommandRequest<serde_json::Value>>,
) -> Response {
    let Some(bearer) = extract_bearer(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let is_product_token = state.gate.is_valid_product_token(bearer);
    let is_session_token = state.tokens.lookup(bearer).is_some();
    if !is_product_token && !is_session_token {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let bot_claims = match resolve_authenticated_bot_claims(&state, &headers, bearer) {
        Ok(claims) => claims,
        Err((status, message)) => {
            return (
                status,
                Json(serde_json::json!({
                    "error_code": "forbidden",
                    "message": message,
                })),
            )
                .into_response();
        }
    };
    let Some(commands) = state.command_host.commands().await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "error_code": "host_starting",
                "message": "Host command registry is still initializing",
            })),
        )
            .into_response();
    };
    let product = headers
        .get("x-dimo-product")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("superagent");
    let (principal_name, scopes) = if let Some(claims) = bot_claims {
        match claims.role {
            BotMcpCallerRole::Coordinator => (
                format!("dimo-bot-coordinator:{}", claims.bot_id),
                bot_coordinator_scopes(),
            ),
            BotMcpCallerRole::Worker => (
                format!("dimo-bot-worker:{}", claims.bot_id),
                scopes_for_bot_claims(&claims),
            ),
        }
    } else if product == "bot-coordinator" {
        ("dimo-bot-coordinator".to_string(), bot_coordinator_scopes())
    } else if product == "bot-worker" {
        ("dimo-bot-worker".to_string(), bot_worker_scopes())
    } else if is_session_token {
        ("dimo-session-cli".to_string(), superagent_scopes())
    } else {
        ("dimo-superagent-mcp".to_string(), superagent_scopes())
    };
    let principal = Principal::remote(&principal_name, scopes);
    match commands
        .execute_name(&principal, &command, request.operation_id, request.args)
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(error) => crate::runtime::application_error_response(error),
    }
}

async fn companion(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    Json(mut message): Json<BrokerMessage>,
) -> Result<Json<delegation_proto::BrokerResponse>, StatusCode> {
    let bearer = extract_bearer(&headers).ok_or(StatusCode::UNAUTHORIZED)?;

    // 1. Registered per-session bearer token (e.g. Bot Coordinator / Bot Worker / injected stdio companion).
    if let Some(entry) = state.tokens.lookup(bearer) {
        if let Some(header_conv) = extract_conversation_id(&headers)
            && header_conv != entry.parent_conversation_id
        {
            return Err(StatusCode::FORBIDDEN);
        }
        if let BrokerMessage::Collaborate(ref req) = message
            && is_bot_v2_space_tool(&req.name)
            && state
                .tokens
                .authorize(bearer, TokenFeature::Collaboration)
                .is_some()
        {
            let bot_claims = state.bot_sessions.lookup_token(bearer).or_else(|| {
                state
                    .bot_sessions
                    .lookup_conversation(entry.parent_conversation_id)
            });
            if let Some(resp) = try_handle_bot_v2_space_collaborate(
                &state,
                bot_claims,
                &req.name,
                req.arguments.clone(),
            )
            .await
            {
                return Ok(Json(resp));
            }
        }
        rewrite_token(&mut message, bearer, &entry.parent_connection_id);
        let response = state.listener.handle_message(message).await;
        return Ok(Json(response));
    }

    // 2. Shared product token + X-Dimo-Conversation-Id (never allowed to impersonate a Bot session).
    let product = headers
        .get("x-dimo-product")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("superagent");
    let expected = state.gate.token_for_product(product);
    if expected.as_deref() != Some(bearer) && !state.gate.is_valid_product_token(bearer) {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let conversation_id = extract_conversation_id(&headers);
    if let Some(conversation_id) = conversation_id
        && state
            .bot_sessions
            .lookup_conversation(conversation_id)
            .is_some()
    {
        return Err(StatusCode::FORBIDDEN);
    }

    if product != "bot-worker"
        && product != "session"
        && let BrokerMessage::Collaborate(ref req) = message
        && is_bot_v2_space_tool(&req.name)
        && let Some(resp) =
            try_handle_bot_v2_space_collaborate(&state, None, &req.name, req.arguments.clone())
                .await
    {
        return Ok(Json(resp));
    }

    if let Some(conversation_id) = conversation_id
        && let Some((connection_id, working_root)) = state.sessions.resolve(conversation_id).await
    {
        let ephemeral = Uuid::new_v4().to_string();
        let bot_claims = state.bot_sessions.lookup_conversation(conversation_id);
        let permissions = if let Some(claims) = bot_claims {
            match claims.role {
                BotMcpCallerRole::Coordinator => bot_coordinator_token_permissions(),
                BotMcpCallerRole::Worker => bot_worker_token_permissions(),
            }
        } else if product == "bot-coordinator" {
            bot_coordinator_token_permissions()
        } else if product == "bot-worker" {
            bot_worker_token_permissions()
        } else if product == "session" {
            let bits = state.gate.session_features();
            TokenPermissions {
                feedback: bits & plugins::SESSION_FEAT_FEEDBACK != 0,
                ask: bits & plugins::SESSION_FEAT_ASK != 0,
                session_info: bits & plugins::SESSION_FEAT_SESSIONS != 0,
                session_control: bits & plugins::SESSION_FEAT_SESSION_CONTROL != 0,
                ..TokenPermissions::default()
            }
        } else if product == "superagent" {
            let delegation_on = state.gate.allow_delegation_mcp();
            let bits = state.gate.session_features();
            let space_session =
                delegation_on && state.sessions.is_space_session(conversation_id).await;
            TokenPermissions {
                delegation: delegation_on,
                feedback: bits & plugins::SESSION_FEAT_FEEDBACK != 0,
                ask: bits & plugins::SESSION_FEAT_ASK != 0,
                session_info: delegation_on || (bits & plugins::SESSION_FEAT_SESSIONS != 0),
                session_control: bits & plugins::SESSION_FEAT_SESSION_CONTROL != 0,
                workspace_write: delegation_on,
                collaboration: delegation_on,
                space_session,
            }
        } else {
            let space_session = state.sessions.is_space_session(conversation_id).await;
            TokenPermissions {
                delegation: true,
                session_info: true,
                workspace_write: true,
                collaboration: true,
                space_session,
                ..TokenPermissions::default()
            }
        };
        state.tokens.register_with_permissions(
            ephemeral.clone(),
            TokenEntry {
                parent_connection_id: connection_id.clone(),
                parent_conversation_id: conversation_id,
                working_root,
            },
            permissions,
        );
        struct EphemeralTokenGuard<'a> {
            tokens: &'a TokenRegistry,
            token: String,
        }
        impl Drop for EphemeralTokenGuard<'_> {
            fn drop(&mut self) {
                self.tokens.revoke(&self.token);
            }
        }
        let guard = EphemeralTokenGuard {
            tokens: &state.tokens,
            token: ephemeral.clone(),
        };
        rewrite_token(&mut message, &ephemeral, &connection_id);
        let response = state.listener.handle_message(message).await;
        drop(guard);
        return Ok(Json(response));
    }

    Ok(Json(unbound_conversation_response()))
}

fn unbound_conversation_response() -> delegation_proto::BrokerResponse {
    delegation_proto::BrokerResponse::Error {
        code: "missing_conversation".to_string(),
        message: "host conversation context is missing".to_string(),
    }
}

fn is_bot_v2_space_tool(name: &str) -> bool {
    matches!(
        name,
        "list_spaces"
            | "read_space_messages"
            | "list_space_messages"
            | "post_space_message"
            | "post_to_space"
    )
}

async fn try_handle_bot_v2_space_collaborate(
    state: &GatewayState,
    claims: Option<BotMcpCallerClaims>,
    tool_name: &str,
    arguments: Value,
) -> Option<delegation_proto::BrokerResponse> {
    let ctx = state.bot_tools.context().await?;
    let handler = ctx.space_collaboration_handler.as_ref()?;
    match handler(claims, tool_name.to_string(), arguments).await {
        Ok(Some(payload)) => Some(delegation_proto::BrokerResponse::Payload(payload)),
        Ok(None) => None,
        Err(err) => {
            let (error_code, message) = match err {
                bots::BotError::NotFound(msg) => ("not_found", msg),
                bots::BotError::InvalidInput(msg) => ("invalid_input", msg),
                bots::BotError::GuardRejected { guard: _, reason } => ("forbidden", reason),
                other => ("space_collaboration_error", other.to_string()),
            };
            Some(delegation_proto::BrokerResponse::Payload(json!({
                "error_code": error_code,
                "message": message,
            })))
        }
    }
}

fn rewrite_token(message: &mut BrokerMessage, token: &str, connection_id: &str) {
    match message {
        BrokerMessage::Call(req) => {
            req.token = token.to_string();
            req.parent_connection_id = connection_id.to_string();
        }
        BrokerMessage::Status(req) => req.token = token.to_string(),
        BrokerMessage::CancelTask(req) => req.token = token.to_string(),
        BrokerMessage::Cancel(req) => req.token = token.to_string(),
        BrokerMessage::Feedback(req) => req.token = token.to_string(),
        BrokerMessage::CommitFeedback(req) => req.token = token.to_string(),
        BrokerMessage::Ask(req) => req.token = token.to_string(),
        BrokerMessage::RequestSecret(req) => req.token = token.to_string(),
        BrokerMessage::SessionInfo(req) => req.token = token.to_string(),
        BrokerMessage::SessionSend(req) => req.token = token.to_string(),
        BrokerMessage::SessionCancel(req) => req.token = token.to_string(),
        BrokerMessage::SessionWait(req) => req.token = token.to_string(),
        BrokerMessage::Collaborate(req) => req.token = token.to_string(),
        BrokerMessage::Ping => {}
    }
}

fn extract_conversation_id(headers: &HeaderMap) -> Option<Uuid> {
    headers
        .get("x-dimo-conversation-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
        .filter(|id| !id.is_nil())
}

fn resolve_authenticated_bot_claims(
    state: &GatewayState,
    headers: &HeaderMap,
    bearer: &str,
) -> Result<Option<BotMcpCallerClaims>, (StatusCode, String)> {
    let header_conv = extract_conversation_id(headers);
    let token_entry = state.tokens.lookup(bearer);

    if let Some(claims) = state.bot_sessions.lookup_token(bearer) {
        if let (Some(header_id), Some(entry)) = (header_conv, token_entry.as_ref())
            && header_id != entry.parent_conversation_id
        {
            return Err((
                StatusCode::FORBIDDEN,
                "X-Dimo-Conversation-Id does not match authenticated session token".to_string(),
            ));
        }
        return Ok(Some(claims));
    }

    if let Some(entry) = token_entry {
        if let Some(header_id) = header_conv
            && header_id != entry.parent_conversation_id
        {
            return Err((
                StatusCode::FORBIDDEN,
                "X-Dimo-Conversation-Id does not match authenticated session token".to_string(),
            ));
        }
        return Ok(state
            .bot_sessions
            .lookup_conversation(entry.parent_conversation_id));
    }

    if let Some(header_id) = header_conv
        && state.bot_sessions.lookup_conversation(header_id).is_some()
    {
        return Err((
            StatusCode::FORBIDDEN,
            "shared product token cannot impersonate a Bot session via X-Dimo-Conversation-Id; a bound Bot session token is required".to_string(),
        ));
    }

    Ok(None)
}

fn bot_worker_has_browser_grant(claims: &BotMcpCallerClaims) -> bool {
    claims
        .worker_connector_grants
        .iter()
        .any(|grant| grant.eq_ignore_ascii_case("browser"))
}

fn default_permissions_for_bot_role(role: BotMcpCallerRole) -> TokenPermissions {
    match role {
        BotMcpCallerRole::Coordinator => bot_coordinator_token_permissions(),
        BotMcpCallerRole::Worker => bot_worker_token_permissions(),
    }
}

mod jsonrpc;

#[cfg(test)]
#[path = "tests.rs"]
mod mcp_http_tests;

#[cfg(test)]
pub(crate) use jsonrpc::remote_mcp_jsonrpc;
pub(crate) use jsonrpc::remote_mcp_jsonrpc_with_auth;
#[allow(unused_imports)]
use jsonrpc::*;
