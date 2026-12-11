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
    AgentDelegationDefaults, DelegationListener, SecretVault, TokenEntry, TokenPermissions,
    TokenRegistry,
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
        BrowserMcpToolsHost, browser_tool_schemas_for_service, call_browser_mcp_tool,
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
        .route("/internal/secrets/{secret_ref}", get(resolve_internal_secret))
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
        collaboration: false,
        space_session: false,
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

/// Unified Streamable HTTP JSON-RPC 2.0 MCP endpoint for Dimo's agent
/// orchestration, delegation, cross-project thread launch, and Bot v2 tools.
///
/// Accepts either:
/// - Per-session Bearer tokens registered in `TokenRegistry`, or
/// - Product tokens validated by `OfficialMcpRuntime` paired with
///   `X-Dimo-Conversation-Id` (never allowed to impersonate a Bot session).
async fn mcp_jsonrpc(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    let id = payload.get("id").cloned();
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    match method {
        "initialize" => {
            return jsonrpc_ok(
                id,
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "dimo-orchestration-mcp",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                }),
            );
        }
        "notifications/initialized" => {
            return StatusCode::ACCEPTED.into_response();
        }
        "ping" => {
            return jsonrpc_ok(id, json!({}));
        }
        "tools/list" => {
            let Some(bearer) = extract_bearer(&headers) else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            if state.tokens.lookup(bearer).is_none() && !state.gate.is_valid_product_token(bearer) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let bot_claims = match resolve_authenticated_bot_claims(&state, &headers, bearer) {
                Ok(claims) => claims,
                Err((status, message)) => {
                    return (
                        status,
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": id.unwrap_or(Value::Null),
                            "error": {
                                "code": -32001,
                                "message": message,
                            },
                        })),
                    )
                        .into_response();
                }
            };
            let allow_browser = match bot_claims.as_ref() {
                None => true,
                Some(claims) => {
                    claims.role == BotMcpCallerRole::Coordinator
                        || bot_worker_has_browser_grant(claims)
                }
            };
            let mut tools = if let Some(claims) = bot_claims {
                let permissions = state
                    .tokens
                    .permissions(bearer)
                    .unwrap_or_else(|| default_permissions_for_bot_role(claims.role));
                let scopes = scopes_for_bot_claims(&claims);
                bot_v2_tool_schemas_for_caller(&claims, &permissions, &scopes)
            } else {
                orchestration_tool_schemas()
            };
            if allow_browser
                && let Some(browser) = state.browser_tools.service().await
            {
                tools.extend(browser_tool_schemas_for_service(&browser));
            }
            return jsonrpc_ok(
                id,
                json!({
                    "tools": tools,
                }),
            );
        }
        "tools/call" => {}
        other => {
            return jsonrpc_err(id, -32601, format!("method '{other}' not found"));
        }
    }

    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    let Some(tool_name) = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return jsonrpc_err(id, -32602, "params.name is required");
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let parent_tool_use_id = extract_tool_use_id(&headers, params.get("_meta"));
    let ctx = match resolve_mcp_invocation_context(&state, &headers, parent_tool_use_id).await {
        Ok(ctx) => ctx,
        Err((status, message)) => {
            if status == StatusCode::UNAUTHORIZED {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            if status == StatusCode::FORBIDDEN {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "error": {
                            "code": -32001,
                            "message": message,
                        },
                    })),
                )
                    .into_response();
            }
            return jsonrpc_err(id, -32001, message);
        }
    };
    let bearer = extract_bearer(&headers).unwrap_or_default();
    let bot_claims = match resolve_authenticated_bot_claims(&state, &headers, bearer) {
        Ok(claims) => claims,
        Err((status, message)) => {
            return (
                status,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": id.unwrap_or(Value::Null),
                    "error": {
                        "code": -32001,
                        "message": message,
                    },
                })),
            )
                .into_response();
        }
    };

    if delegation_proto::is_browser_tool(tool_name) {
        if let Some(claims) = bot_claims.as_ref()
            && claims.role == BotMcpCallerRole::Worker
            && !bot_worker_has_browser_grant(claims)
        {
            let payload = json!({
                "error_code": "forbidden",
                "message": "Bot Worker session does not have the 'browser' connector grant required to invoke built-in browser tools",
            });
            let text =
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
            return jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": true,
                }),
            );
        }
        let browser = state
            .browser_tools
            .service()
            .await
            .unwrap_or_else(|| Arc::new(browser_host::BrowserService::unavailable()));
        let conv_id = (!ctx.caller_conversation_id.is_nil()).then_some(ctx.caller_conversation_id);
        let outcome =
            call_browser_mcp_tool(&browser, &state.secret_vault, conv_id, tool_name, arguments)
                .await;
        return jsonrpc_ok(id, outcome);
    }

    if is_bot_v2_tool(tool_name) {
        let Some(mut claims) = bot_claims else {
            let payload = json!({
                "error_code": "forbidden",
                "message": "Bot v2 tools require an authenticated Bot Coordinator or Bot Worker session",
            });
            let text =
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
            return jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": true,
                }),
            );
        };
        let Some(bot_ctx) = state.bot_tools.context().await else {
            return jsonrpc_err(
                id,
                -32000,
                "bot v2 MCP tools service is not enabled on this gateway",
            );
        };
        // Enforce monotonic request mode_limit ceiling across Bot v2 tool invocations.
        claims.mode_limit = claims.mode_limit.intersect(ctx.mode_limit);
        let scopes = scopes_for_bot_claims(&claims);
        return match call_bot_v2_tool(
            &bot_ctx,
            &claims,
            &ctx.permissions,
            &scopes,
            tool_name,
            arguments,
        )
        .await
        {
            Ok(value) => {
                let text =
                    serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
                jsonrpc_ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "structuredContent": value,
                        "isError": false,
                    }),
                )
            }
            Err(error) => {
                let payload = error.to_json_error();
                let text =
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| error.to_string());
                jsonrpc_ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "structuredContent": payload,
                        "isError": true,
                    }),
                )
            }
        };
    }

    if let Some(claims) = bot_claims.as_ref() {
        let role_label = match claims.role {
            BotMcpCallerRole::Coordinator => "Bot Coordinator",
            BotMcpCallerRole::Worker => "Bot Worker",
        };
        let payload = json!({
            "error_code": "forbidden",
            "message": format!(
                "{role_label} session is not permitted to invoke legacy global orchestration tool '{tool_name}'; use scoped Bot v2 tools instead"
            ),
        });
        let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
        return jsonrpc_ok(
            id,
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": payload,
                "isError": true,
            }),
        );
    }

    let Some(orchestration) = state.orchestration.as_ref() else {
        return jsonrpc_err(
            id,
            -32000,
            "orchestration service is not enabled on this gateway",
        );
    };

    // Keep OrchestrationConfig limits in sync with live Host settings.
    sync_orchestration_config_from_gate(orchestration, &state.gate);

    match orchestration.call_tool(&ctx, tool_name, arguments).await {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": value,
                    "isError": false,
                }),
            )
        }
        Err(error) => {
            let payload = error.to_json_error();
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| error.to_string());
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": true,
                }),
            )
        }
    }
}

/// Authenticated remote Streamable HTTP MCP handler mounted at `/mcp` and
/// `/api/v1/mcp` for cross-machine `environment_id` forwarding and external
/// OAuth 2.1 MCP clients.
#[cfg(test)]
pub(crate) async fn remote_mcp_jsonrpc(headers: HeaderMap, payload: Json<Value>) -> Response {
    remote_mcp_jsonrpc_with_auth(headers, payload, None).await
}

pub(crate) async fn remote_mcp_jsonrpc_with_auth(
    headers: HeaderMap,
    Json(payload): Json<Value>,
    oauth: Option<crate::mcp_oauth::VerifiedMcpOAuthToken>,
) -> Response {
    let id = payload.get("id").cloned();
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    match method {
        "initialize" => {
            return jsonrpc_ok(
                id,
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "dimo-remote-orchestration",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
            );
        }
        "notifications/initialized" => {
            return StatusCode::ACCEPTED.into_response();
        }
        "ping" => {
            return jsonrpc_ok(id, json!({}));
        }
        "tools/list" => {
            let mut tools = orchestration_tool_schemas();
            if let Some(verified) = oauth.as_ref() {
                tools.retain(|tool| {
                    let Some(name) = tool.get("name").and_then(Value::as_str) else {
                        return false;
                    };
                    if crate::mcp_oauth::is_external_disallowed_tool(name) {
                        return false;
                    }
                    if verified.scope == crate::mcp_oauth::McpOAuthScope::Read {
                        verified.scope.allows_tool(name, &json!({})) || name == "pending_request"
                    } else {
                        true
                    }
                });
            }
            return jsonrpc_ok(
                id,
                json!({
                    "tools": tools,
                }),
            );
        }
        "tools/call" => {}
        other => {
            return jsonrpc_err(id, -32601, format!("method '{other}' not found"));
        }
    }

    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    let Some(tool_name) = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return jsonrpc_err(id, -32602, "params.name is required");
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    if let Some(verified) = oauth.as_ref()
        && let Err(err) = verified.check_tool_access(tool_name, &arguments)
    {
        let err_payload = err.to_json_error();
        let text =
            serde_json::to_string_pretty(&err_payload).unwrap_or_else(|_| err.to_string());
        return jsonrpc_ok(
            id,
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": err_payload,
                "isError": true,
            }),
        );
    }

    let Some(orchestration) = crate::delegation_runtime::active_orchestration_service() else {
        return jsonrpc_err(
            id,
            -32000,
            "orchestration service is not enabled on this host",
        );
    };

    // When authenticated via OAuth 2.1, pin mode_limit directly to the granted
    // scope ceiling so X-Dimo-Mode-Limit can NEVER escalate privileges.
    // Otherwise (paired host/device token), fail closed to approval_required if
    // X-Dimo-Mode-Limit is absent or invalid.
    let mode_limit = if let Some(verified) = oauth.as_ref() {
        verified.mode_limit
    } else {
        headers
            .get("x-dimo-mode-limit")
            .and_then(|v| v.to_str().ok())
            .and_then(OrchestrationModeLimit::from_header_value)
            .unwrap_or_else(OrchestrationModeLimit::approval_required)
    };

    let caller_conversation_id = headers
        .get("x-dimo-conversation-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
        .unwrap_or(Uuid::nil());

    let ctx = McpInvocationContext {
        caller_connection_id: String::new(),
        caller_conversation_id,
        working_root: PathBuf::from("."),
        permissions: TokenPermissions {
            delegation: true,
            feedback: true,
            ask: true,
            session_info: true,
            session_control: true,
            workspace_write: true,
            collaboration: false,
            space_session: false,
        },
        mode_limit,
        parent_tool_use_id: extract_tool_use_id(&headers, params.get("_meta")),
    };

    match orchestration.call_tool(&ctx, tool_name, arguments).await {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": value,
                    "isError": false,
                }),
            )
        }
        Err(error) => {
            let payload = error.to_json_error();
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| error.to_string());
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": true,
                }),
            )
        }
    }
}

async fn resolve_mcp_invocation_context(
    state: &GatewayState,
    headers: &HeaderMap,
    parent_tool_use_id: String,
) -> Result<McpInvocationContext, (StatusCode, String)> {
    let bearer = extract_bearer(headers)
        .ok_or_else(|| (StatusCode::UNAUTHORIZED, "missing bearer token".to_string()))?;

    let header_mode_limit = headers
        .get("x-dimo-mode-limit")
        .and_then(|v| v.to_str().ok())
        .and_then(OrchestrationModeLimit::from_header_value);

    // 1. Direct per-session token registered in TokenRegistry (zero DB lookup for identity).
    if let Some(entry) = state.tokens.lookup(bearer) {
        if let Some(header_conv) = extract_conversation_id(headers)
            && header_conv != entry.parent_conversation_id
        {
            return Err((
                StatusCode::FORBIDDEN,
                "X-Dimo-Conversation-Id does not match authenticated session token".to_string(),
            ));
        }
        let permissions = state.tokens.permissions(bearer).unwrap_or_default();
        let mut base_limit = state.tokens.mode_limit(bearer).unwrap_or_default();
        if let Some(header_limit) = header_mode_limit {
            base_limit = base_limit.intersect(header_limit);
        }
        let effective_limit = if let Some(orch) = state.orchestration.as_ref() {
            orch.resolve_caller_mode_limit(entry.parent_conversation_id, base_limit)
                .await
        } else {
            base_limit
        };
        return Ok(McpInvocationContext {
            caller_connection_id: entry.parent_connection_id,
            caller_conversation_id: entry.parent_conversation_id,
            working_root: entry.working_root,
            permissions,
            mode_limit: effective_limit,
            parent_tool_use_id,
        });
    }

    // 2. Product token + X-Dimo-Conversation-Id (used by dimo-mcp proxy or remote Host forwarding).
    let product = headers
        .get("x-dimo-product")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("superagent");
    let expected = state.gate.token_for_product(product);
    if expected.as_deref() != Some(bearer) && !state.gate.is_valid_product_token(bearer) {
        return Err((StatusCode::UNAUTHORIZED, "invalid bearer token".to_string()));
    }

    let conversation_id = headers
        .get("x-dimo-conversation-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
        .unwrap_or(Uuid::nil());

    // Never allow a shared product token to impersonate a registered Bot session.
    if !conversation_id.is_nil()
        && state
            .bot_sessions
            .lookup_conversation(conversation_id)
            .is_some()
    {
        return Err((
            StatusCode::FORBIDDEN,
            "shared product token cannot impersonate a Bot session via X-Dimo-Conversation-Id; a bound Bot session token is required".to_string(),
        ));
    }

    let (connection_id, working_root) = if !conversation_id.is_nil() {
        state
            .sessions
            .resolve(conversation_id)
            .await
            .unwrap_or_else(|| (String::new(), PathBuf::from(".")))
    } else {
        (String::new(), PathBuf::from("."))
    };

    let permissions = if product == "bot-worker" {
        bot_worker_token_permissions()
    } else if product == "bot-coordinator" {
        bot_coordinator_token_permissions()
    } else {
        let delegation_on = state.gate.allow_delegation_mcp();
        let bits = state.gate.session_features();
        let space_session = if delegation_on && !conversation_id.is_nil() {
            state.sessions.is_space_session(conversation_id).await
        } else {
            false
        };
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
    };

    let base_limit = header_mode_limit.unwrap_or_default();
    let effective_limit = if let Some(orch) = state.orchestration.as_ref()
        && !conversation_id.is_nil()
    {
        orch.resolve_caller_mode_limit(conversation_id, base_limit)
            .await
    } else {
        base_limit
    };

    Ok(McpInvocationContext {
        caller_connection_id: connection_id,
        caller_conversation_id: conversation_id,
        working_root,
        permissions,
        mode_limit: effective_limit,
        parent_tool_use_id,
    })
}

fn extract_tool_use_id(headers: &HeaderMap, meta: Option<&Value>) -> String {
    if let Some(meta) = meta {
        for key in [
            "tool_use_id",
            "toolCallId",
            "tool_call_id",
            "progressToken",
            "progress_token",
        ] {
            if let Some(val) = meta.get(key) {
                if let Some(s) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    return s.to_string();
                }
                if let Some(n) = val.as_i64() {
                    return n.to_string();
                }
                if let Some(n) = val.as_u64() {
                    return n.to_string();
                }
            }
        }
    }
    headers
        .get("x-dimo-tool-use-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_default()
}

fn sync_orchestration_config_from_gate(
    orchestration: &OrchestrationService,
    gate: &OfficialMcpRuntime,
) {
    let Some(limits) = gate.host_delegation_limits() else {
        return;
    };
    orchestration.update_config(|next| {
        next.depth_limit = limits.depth_limit.clamp(1, 8);
        next.conversation_list_default_days = limits.conversation_list_default_days.clamp(1, 365);
        next.delay_max_hours = limits.delay_max_hours.clamp(1, 720);
        next.agent_defaults = limits
            .agent_defaults
            .into_iter()
            .map(|(agent_id, (mode_id, config_values))| {
                (
                    agent_id,
                    AgentDelegationDefaults {
                        mode_id,
                        config_values,
                    },
                )
            })
            .collect();
    });
}

fn jsonrpc_ok(id: Option<Value>, result: Value) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "result": result,
    }))
    .into_response()
}

fn jsonrpc_err(id: Option<Value>, code: i64, message: impl Into<String>) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "error": {
            "code": code,
            "message": message.into(),
        },
    }))
    .into_response()
}

#[cfg(test)]
mod mcp_http_tests {
    use delegation::{
        ChildStatusLookup, ChildStatusRecord, ConnectionSpawner, DelegationBroker,
        DelegationCompletedEvent, DelegationConfig, DelegationError, DelegationEventEmitter,
        DelegationLink, DelegationMetaWriter, DelegationStartedEvent, DepthLookup, SpawnerError,
    };

    use super::*;

    struct NullLookup;
    #[async_trait::async_trait]
    impl ProductMcpSessionLookup for NullLookup {
        async fn resolve(&self, _conversation_id: Uuid) -> Option<(String, PathBuf)> {
            None
        }
        async fn is_space_session(&self, _conversation_id: Uuid) -> bool {
            false
        }
    }

    struct NullSpawner;
    #[async_trait::async_trait]
    impl ConnectionSpawner for NullSpawner {
        async fn spawn(
            &self,
            _: &str,
            _: agents::AgentId,
            _: Option<String>,
            _: Uuid,
        ) -> Result<String, SpawnerError> {
            Err(SpawnerError::Spawn("noop".into()))
        }
        async fn create_child_conversation(
            &self,
            id: Uuid,
            _: &str,
            _: &DelegationLink,
        ) -> Result<Uuid, SpawnerError> {
            Ok(id)
        }
        async fn send_prompt_linked(
            &self,
            _: &str,
            id: Uuid,
            _: String,
            _: DelegationLink,
        ) -> Result<Uuid, SpawnerError> {
            Ok(id)
        }
        async fn cancel(&self, _: &str) -> Result<(), SpawnerError> {
            Ok(())
        }
        async fn release_child(&self, _: Uuid) -> Result<(), SpawnerError> {
            Ok(())
        }
        async fn disconnect(&self, _: &str) -> Result<(), SpawnerError> {
            Ok(())
        }
    }

    struct NullDepth;
    #[async_trait::async_trait]
    impl DepthLookup for NullDepth {
        async fn parent_session_id(&self, _: Uuid) -> Result<Option<Uuid>, DelegationError> {
            Ok(None)
        }
        async fn active_durable_children(&self, _: Uuid) -> Result<u32, DelegationError> {
            Ok(0)
        }
    }

    struct NullStatus;
    #[async_trait::async_trait]
    impl ChildStatusLookup for NullStatus {
        async fn status_by_call_id(&self, _: &str) -> Option<ChildStatusRecord> {
            None
        }
    }

    struct NullMeta;
    #[async_trait::async_trait]
    impl DelegationMetaWriter for NullMeta {
        async fn write_meta(&self, _: &str, _: &str, _: Value) {}
    }

    struct NullEmitter;
    #[async_trait::async_trait]
    impl DelegationEventEmitter for NullEmitter {
        async fn emit_started(&self, _: DelegationStartedEvent) {}
        async fn emit_completed(&self, _: DelegationCompletedEvent) {}
    }

    struct NullParent;
    #[async_trait::async_trait]
    impl delegation::ParentSessionLookup for NullParent {
        async fn contains_session(&self, _: &str, _: Uuid) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn mcp_endpoint_handles_initialize_and_authenticated_tools_list() {
        let tokens = Arc::new(TokenRegistry::new());
        let gate = Arc::new(OfficialMcpRuntime::default());
        gate.publish_binding(plugins::OfficialMcpBinding {
            plugin_id: "dimo.delegation".into(),
            binary_id: "dimo-mcp".into(),
            product: "delegation".into(),
            features: plugins::SESSION_FEAT_ALL,
            token: "test-product-token".into(),
        });

        let broker = Arc::new(DelegationBroker::new(
            Arc::new(NullSpawner),
            Arc::new(NullDepth),
            Arc::new(NullStatus),
            Arc::new(NullMeta),
            Arc::new(NullEmitter),
            DelegationConfig::default(),
        ));
        let listener = Arc::new(DelegationListener::new(
            broker,
            tokens.clone(),
            Arc::new(NullParent),
        ));
        let base = start_product_mcp_gateway_with_orchestration(
            listener,
            tokens,
            gate,
            Arc::new(NullLookup),
            ProductMcpCommandHost::default(),
            None,
        )
        .await
        .expect("start gateway");

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. initialize succeeds without auth.
        let init: Value = client
            .post(format!("{base}/mcp"))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {}
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            init["result"]["serverInfo"]["name"],
            "dimo-orchestration-mcp"
        );

        // 2. tools/list without bearer token returns 401.
        let unauth = client
            .post(format!("{base}/mcp"))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

        // 3. tools/list with valid product token returns all 20 tools.
        let list: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth("test-product-token")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/list",
                "params": {}
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let tools = list["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 20);
        assert!(tools.iter().any(|t| t["name"] == "delegate_task"));
        assert!(tools.iter().any(|t| t["name"] == "thread_launch"));
        assert!(
            tools
                .iter()
                .any(|t| t["name"] == "orchestrator_capabilities")
        );
        assert!(tools.iter().any(|t| t["name"] == "environment_links"));
    }

    #[tokio::test]
    async fn remote_mcp_jsonrpc_handles_initialize_and_tools_list() {
        let init_resp = remote_mcp_jsonrpc(
            HeaderMap::new(),
            Json(json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "initialize",
                "params": {}
            })),
        )
        .await;
        assert_eq!(init_resp.status(), StatusCode::OK);
        let init_bytes = axum::body::to_bytes(init_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let init_json: Value = serde_json::from_slice(&init_bytes).unwrap();
        assert_eq!(init_json["id"], 7);
        assert_eq!(
            init_json["result"]["serverInfo"]["name"],
            "dimo-remote-orchestration"
        );

        let list_resp = remote_mcp_jsonrpc(
            HeaderMap::new(),
            Json(json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/list",
                "params": {}
            })),
        )
        .await;
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_bytes = axum::body::to_bytes(list_resp.into_body(), 1024 * 256)
            .await
            .unwrap();
        let list_json: Value = serde_json::from_slice(&list_bytes).unwrap();
        assert_eq!(list_json["id"], 8);
        assert_eq!(
            list_json["result"]["tools"]
                .as_array()
                .expect("tools array")
                .len(),
            20
        );
    }

    #[tokio::test]
    async fn internal_secrets_resolver_enforces_product_token_and_conversation_scope() {
        let tokens = Arc::new(TokenRegistry::new());
        let gate = Arc::new(OfficialMcpRuntime::default());
        gate.publish_binding(plugins::OfficialMcpBinding {
            plugin_id: "dimo.delegation".into(),
            binary_id: "dimo-mcp".into(),
            product: "delegation".into(),
            features: plugins::SESSION_FEAT_ALL,
            token: "secret-gateway-token".into(),
        });

        let broker = Arc::new(DelegationBroker::new(
            Arc::new(NullSpawner),
            Arc::new(NullDepth),
            Arc::new(NullStatus),
            Arc::new(NullMeta),
            Arc::new(NullEmitter),
            DelegationConfig::default(),
        ));
        let vault = broker.secret_vault();
        let conversation_id = Uuid::new_v4();
        let (request_id, _rx) = vault.create_request(
            conversation_id,
            delegation_proto::SecretRequestSpec {
                title: "API key".into(),
                reason: None,
                fields: vec![delegation_proto::SecretFieldSpec {
                    id: "api_key".into(),
                    label: "API Key".into(),
                    description: None,
                    required: true,
                    placeholder: None,
                    delivery: delegation_proto::SecretDeliveryMode::SecretRef,
                }],
            },
        );
        let summary = vault
            .submit_request(
                &request_id,
                std::collections::HashMap::from([(
                    "api_key".to_string(),
                    "sk-internal-test-value".to_string(),
                )]),
            )
            .expect("submit secret");
        let secret_ref = match &summary.fields[0] {
            delegation::DeliveredSecretField::SecretRef { secret_ref, .. } => secret_ref.clone(),
            other => panic!("expected secret_ref, got {other:?}"),
        };

        let listener = Arc::new(DelegationListener::new(
            broker,
            tokens.clone(),
            Arc::new(NullParent),
        ));
        let base = start_product_mcp_gateway_with_orchestration_and_secrets(
            listener,
            tokens,
            gate,
            Arc::new(NullLookup),
            ProductMcpCommandHost::default(),
            None,
            vault,
        )
        .await
        .expect("start gateway");

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // Missing bearer token -> 401.
        let unauth = client
            .get(format!("{base}/internal/secrets/{secret_ref}"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

        // Wrong conversation scope -> 404.
        let wrong_scope = client
            .get(format!("{base}/internal/secrets/{secret_ref}"))
            .bearer_auth("secret-gateway-token")
            .header("X-Dimo-Conversation-Id", Uuid::new_v4().to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_scope.status(), reqwest::StatusCode::NOT_FOUND);

        // Valid product token + matching conversation ID -> 200 with Cache-Control: no-store.
        let ok = client
            .get(format!("{base}/internal/secrets/{secret_ref}"))
            .bearer_auth("secret-gateway-token")
            .header("X-Dimo-Conversation-Id", conversation_id.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), reqwest::StatusCode::OK);
        assert!(
            ok.headers()
                .get(reqwest::header::CACHE_CONTROL)
                .unwrap()
                .to_str()
                .unwrap()
                .contains("no-store")
        );
        let body: Value = ok.json().await.unwrap();
        assert_eq!(body["value"], "sk-internal-test-value");
    }

    #[test]
    fn bot_coordinator_and_worker_scopes_enforce_least_privilege() {
        let superagent = superagent_scopes();
        let coord = bot_coordinator_scopes();
        let worker = bot_worker_scopes();

        // Superagent retains global admin scopes.
        assert!(superagent.contains("plugin.write"));
        assert!(superagent.contains("plugin.surface"));
        assert!(superagent.contains("workspace.write"));
        assert!(superagent.contains("delegation.cancel"));

        // Coordinator gets full Bot v2 management + read-only topology/orchestration,
        // NEVER global admin/plugin/workspace mutation scopes.
        for expected in [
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
            "workspace.read",
            "project.read",
            "delegation.read",
            "artifact.read",
        ] {
            assert!(coord.contains(expected), "coordinator missing {expected}");
        }
        for forbidden in [
            "plugin.write",
            "plugin.surface",
            "workspace.write",
            "delegation.cancel",
        ] {
            assert!(
                !coord.contains(forbidden),
                "coordinator must not have {forbidden}"
            );
        }

        // Worker gets minimal read-only scopes and NO Coordinator escalation scopes.
        for expected in [
            SCOPE_BOT_MEMORY_READ,
            SCOPE_BOT_TOPOLOGY_READ,
            SCOPE_BOT_WORKER_SELF_INSPECT,
            "artifact.read",
        ] {
            assert!(worker.contains(expected), "worker missing {expected}");
        }
        for forbidden in [
            SCOPE_BOT_ITEM_WRITE,
            SCOPE_BOT_WORKER_DISPATCH,
            SCOPE_BOT_WORKER_CONTROL,
            SCOPE_BOT_CONNECTOR_OFFER,
            SCOPE_BOT_MEMORY_WRITE,
            SCOPE_BOT_AUTOMATION_READ,
            SCOPE_BOT_AUTOMATION_WRITE,
            "plugin.write",
            "workspace.write",
            "delegation.cancel",
        ] {
            assert!(
                !worker.contains(forbidden),
                "worker must not have {forbidden}"
            );
        }

        let coord_perms = bot_coordinator_token_permissions();
        assert!(coord_perms.delegation);
        assert!(!coord_perms.workspace_write);
        assert!(!coord_perms.session_control);

        let worker_perms = bot_worker_token_permissions();
        assert!(!worker_perms.delegation);
        assert!(!worker_perms.workspace_write);
        assert!(!worker_perms.session_control);
        assert!(!worker_perms.collaboration);
        assert!(!worker_perms.space_session);
    }

    #[tokio::test]
    async fn mcp_endpoint_enforces_coordinator_vs_worker_bot_v2_tools() {
        let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
        let tokens = Arc::new(TokenRegistry::new());
        let gate = Arc::new(OfficialMcpRuntime::default());
        let bot_tools = BotMcpToolsHost::default();
        bot_tools.attach(Arc::new(fx.ctx.clone())).await;
        let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

        let coord_conv = Uuid::new_v4();
        let coord_token = "bot-coord-session-token";
        tokens.register_with_permissions(
            coord_token.to_string(),
            TokenEntry {
                parent_connection_id: "conn-coord".into(),
                parent_conversation_id: coord_conv,
                working_root: PathBuf::from(&fx.bot_a.home_path),
            },
            bot_coordinator_token_permissions(),
        );
        bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator(&fx.bot_a.id));

        let broker = Arc::new(DelegationBroker::new(
            Arc::new(NullSpawner),
            Arc::new(NullDepth),
            Arc::new(NullStatus),
            Arc::new(NullMeta),
            Arc::new(NullEmitter),
            DelegationConfig::default(),
        ));
        let listener = Arc::new(DelegationListener::new(
            broker,
            tokens.clone(),
            Arc::new(NullParent),
        ));
        let base = start_product_mcp_gateway_with_bot_tools(
            listener,
            tokens.clone(),
            gate,
            Arc::new(NullLookup),
            ProductMcpCommandHost::default(),
            None,
            bot_tools,
            bot_sessions.clone(),
        )
        .await
        .expect("start gateway");

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Coordinator tools/list exposes all 18 Bot v2 tools.
        let coord_list: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/list",
                "params": {}
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let coord_tools = coord_list["result"]["tools"].as_array().unwrap();
        assert_eq!(coord_tools.len(), 18);
        assert!(coord_tools.iter().any(|t| t["name"] == "bot_item_create"));
        assert!(coord_tools.iter().any(|t| t["name"] == "worker_dispatch"));
        assert!(coord_tools.iter().any(|t| t["name"] == "connector_offer"));
        assert!(
            coord_tools
                .iter()
                .any(|t| t["name"] == "google_setup_control")
        );
        assert!(coord_tools.iter().any(|t| t["name"] == "bot_automation_list"));
        assert!(coord_tools.iter().any(|t| t["name"] == "bot_automation_upsert"));
        assert!(coord_tools.iter().any(|t| t["name"] == "bot_automation_delete"));

        // 2. Coordinator creates an item and dispatches a worker via /mcp.
        let created: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "bot_item_create",
                    "arguments": {
                        "title": "Harden Bot MCP permissions",
                        "priority": "high"
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(created["result"]["isError"], false);
        let item_id = created["result"]["structuredContent"]["item"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        let dispatched: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "worker_dispatch",
                    "arguments": {
                        "item_id": item_id,
                        "prompt": "Verify worker scope isolation",
                        "connector_grants": ["github"]
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(dispatched["result"]["isError"], false);
        let worker_run_id = dispatched["result"]["structuredContent"]["worker"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        // 3. Register a Worker token with least-privilege permissions & claims.
        let worker_conv = Uuid::new_v4();
        let worker_token = "bot-worker-session-token";
        tokens.register_with_permissions(
            worker_token.to_string(),
            TokenEntry {
                parent_connection_id: "conn-worker".into(),
                parent_conversation_id: worker_conv,
                working_root: PathBuf::from(&fx.bot_a.home_path),
            },
            bot_worker_token_permissions(),
        );
        bot_sessions.register_token(
            worker_token,
            BotMcpCallerClaims::worker(&fx.bot_a.id, &worker_run_id, vec!["github".into()]),
        );

        // Worker tools/list only exposes read-only worker tools.
        let worker_list: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(worker_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "tools/list",
                "params": {}
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let worker_tool_names: Vec<&str> = worker_list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            worker_tool_names,
            vec![
                "worker_inspect",
                "workspace_topology",
                "memory_read",
                "memory_search",
            ]
        );

        // Worker is DENIED coordinator-only tools and Host delegation tools.
        for denied in [
            "bot_item_create",
            "worker_dispatch",
            "connector_offer",
            "memory_write",
            "delegate_task",
        ] {
            let resp: Value = client
                .post(format!("{base}/mcp"))
                .bearer_auth(worker_token)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 14,
                    "method": "tools/call",
                    "params": {
                        "name": denied,
                        "arguments": {}
                    }
                }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(resp["result"]["isError"], true, "worker denied {denied}");
            assert_eq!(
                resp["result"]["structuredContent"]["error_code"], "forbidden",
                "worker forbidden {denied}"
            );
        }

        // Worker CAN self-inspect and read own Bot memory.
        let self_inspect: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(worker_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 15,
                "method": "tools/call",
                "params": {
                    "name": "worker_inspect",
                    "arguments": { "worker_run_id": worker_run_id }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(self_inspect["result"]["isError"], false);
        assert_eq!(
            self_inspect["result"]["structuredContent"]["worker"]["id"],
            worker_run_id
        );

        // Worker CANNOT read another Bot's memory (cross-bot isolation).
        let cross_bot: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(worker_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 16,
                "method": "tools/call",
                "params": {
                    "name": "memory_read",
                    "arguments": { "bot_id": fx.bot_b.id }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(cross_bot["result"]["isError"], true);
        assert_eq!(
            cross_bot["result"]["structuredContent"]["error_code"],
            "forbidden"
        );
    }

    #[tokio::test]
    async fn mcp_endpoint_rejects_spoofed_conversation_header_and_legacy_tools_for_bots() {
        let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
        let tokens = Arc::new(TokenRegistry::new());
        let gate = Arc::new(OfficialMcpRuntime::default());
        gate.publish_binding(plugins::OfficialMcpBinding {
            plugin_id: "dimo.delegation".into(),
            binary_id: "dimo-mcp".into(),
            product: "superagent".into(),
            features: plugins::SESSION_FEAT_ALL,
            token: "shared-product-token".into(),
        });
        let bot_tools = BotMcpToolsHost::default();
        bot_tools.attach(Arc::new(fx.ctx.clone())).await;
        let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

        let coord_conv = Uuid::new_v4();
        let coord_token = "bound-coord-token";
        tokens.register_with_permissions(
            coord_token.to_string(),
            TokenEntry {
                parent_connection_id: "conn-coord".into(),
                parent_conversation_id: coord_conv,
                working_root: PathBuf::from(&fx.bot_a.home_path),
            },
            bot_coordinator_token_permissions(),
        );
        bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator(&fx.bot_a.id));
        bot_sessions
            .register_conversation(coord_conv, BotMcpCallerClaims::coordinator(&fx.bot_a.id));

        let broker = Arc::new(DelegationBroker::new(
            Arc::new(NullSpawner),
            Arc::new(NullDepth),
            Arc::new(NullStatus),
            Arc::new(NullMeta),
            Arc::new(NullEmitter),
            DelegationConfig::default(),
        ));
        let listener = Arc::new(DelegationListener::new(
            broker,
            tokens.clone(),
            Arc::new(NullParent),
        ));
        let base = start_product_mcp_gateway_with_bot_tools(
            listener,
            tokens,
            gate,
            Arc::new(NullLookup),
            ProductMcpCommandHost::default(),
            None,
            bot_tools,
            bot_sessions,
        )
        .await
        .expect("start gateway");

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Shared product token spoofing X-Dimo-Conversation-Id for a Bot Coordinator -> 403.
        let spoof_list = client
            .post(format!("{base}/mcp"))
            .bearer_auth("shared-product-token")
            .header("x-dimo-conversation-id", coord_conv.to_string())
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/list",
                "params": {}
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(spoof_list.status(), reqwest::StatusCode::FORBIDDEN);

        let spoof_call = client
            .post(format!("{base}/mcp"))
            .bearer_auth("shared-product-token")
            .header("x-dimo-conversation-id", coord_conv.to_string())
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "tools/call",
                "params": {
                    "name": "bot_item_create",
                    "arguments": { "title": "Spoofed item" }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(spoof_call.status(), reqwest::StatusCode::FORBIDDEN);

        // 2. Bound coordinator token sending a mismatched X-Dimo-Conversation-Id -> 403.
        let mismatch_call = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .header("x-dimo-conversation-id", Uuid::new_v4().to_string())
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 22,
                "method": "tools/call",
                "params": {
                    "name": "bot_item_list",
                    "arguments": {}
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(mismatch_call.status(), reqwest::StatusCode::FORBIDDEN);

        // 3. Authenticated Bot Coordinator is DENIED legacy global orchestration tools.
        for legacy_tool in [
            "delegate_task",
            "thread_launch",
            "create_threads",
            "project_create",
            "thread_send",
        ] {
            let resp: Value = client
                .post(format!("{base}/mcp"))
                .bearer_auth(coord_token)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 23,
                    "method": "tools/call",
                    "params": {
                        "name": legacy_tool,
                        "arguments": {}
                    }
                }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(
                resp["result"]["isError"], true,
                "coordinator denied {legacy_tool}"
            );
            assert_eq!(
                resp["result"]["structuredContent"]["error_code"], "forbidden",
                "coordinator forbidden {legacy_tool}"
            );
        }

        // 4. Request X-Dimo-Mode-Limit ceiling is enforced into worker_respond _modeLimit.
        let created: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 24,
                "method": "tools/call",
                "params": {
                    "name": "bot_item_create",
                    "arguments": { "title": "Mode limit check" }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let item_id = created["result"]["structuredContent"]["item"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let dispatched: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 25,
                "method": "tools/call",
                "params": {
                    "name": "worker_dispatch",
                    "arguments": { "item_id": item_id, "prompt": "Check ceiling" }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let worker_id = dispatched["result"]["structuredContent"]["worker"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let worker_conv_id = dispatched["result"]["structuredContent"]["worker"]["conversationId"]
            .as_str()
            .unwrap()
            .to_string();

        let respond: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .header(
                "x-dimo-mode-limit",
                OrchestrationModeLimit::approval_required().to_header_value(),
            )
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 26,
                "method": "tools/call",
                "params": {
                    "name": "worker_respond",
                    "arguments": {
                        "worker_run_id": worker_id,
                        "response": {
                            "approved": true,
                            "_modeLimit": OrchestrationModeLimit::default().to_header_value()
                        }
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(respond["result"]["isError"], false);
        let captured = fx.adapter.recorded_responses(&worker_conv_id);
        let last_payload = captured
            .last()
            .expect("worker_respond should deliver payload to adapter");
        assert_eq!(
            last_payload["_modeLimit"].as_str(),
            Some(
                OrchestrationModeLimit::approval_required()
                    .to_header_value()
                    .as_str()
            )
        );
    }

    #[tokio::test]
    async fn companion_endpoint_accepts_bound_bot_session_token_and_rejects_spoofing_or_invalid_token()
    {
        let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
        let tokens = Arc::new(TokenRegistry::new());
        let gate = Arc::new(OfficialMcpRuntime::default());
        gate.publish_binding(plugins::OfficialMcpBinding {
            plugin_id: "dimo.delegation".into(),
            binary_id: "dimo-mcp".into(),
            product: "superagent".into(),
            features: plugins::SESSION_FEAT_ALL,
            token: "shared-product-token".into(),
        });
        let bot_tools = BotMcpToolsHost::default();
        bot_tools.attach(Arc::new(fx.ctx.clone())).await;
        let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

        let coord_conv = Uuid::new_v4();
        let coord_token = "bound-coord-companion-token";
        tokens.register_with_permissions(
            coord_token.to_string(),
            TokenEntry {
                parent_connection_id: "conn-coord".into(),
                parent_conversation_id: coord_conv,
                working_root: PathBuf::from(&fx.bot_a.home_path),
            },
            bot_coordinator_token_permissions(),
        );
        bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator(&fx.bot_a.id));
        bot_sessions
            .register_conversation(coord_conv, BotMcpCallerClaims::coordinator(&fx.bot_a.id));

        let broker = Arc::new(DelegationBroker::new(
            Arc::new(NullSpawner),
            Arc::new(NullDepth),
            Arc::new(NullStatus),
            Arc::new(NullMeta),
            Arc::new(NullEmitter),
            DelegationConfig::default(),
        ));
        let listener = Arc::new(DelegationListener::new(
            broker,
            tokens.clone(),
            Arc::new(NullParent),
        ));
        let base = start_product_mcp_gateway_with_bot_tools(
            listener,
            tokens,
            gate,
            Arc::new(NullLookup),
            ProductMcpCommandHost::default(),
            None,
            bot_tools,
            bot_sessions,
        )
        .await
        .expect("start gateway");

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let feedback_msg = BrokerMessage::Feedback(delegation_proto::BrokerFeedbackRequest {
            token: coord_token.to_string(),
        });

        // 1. Bound Bot Coordinator session token succeeds on /internal/companion (HTTP 200).
        let ok_resp = client
            .post(format!("{base}/internal/companion"))
            .bearer_auth(coord_token)
            .header("x-dimo-product", "bot-coordinator")
            .header("x-dimo-conversation-id", coord_conv.to_string())
            .json(&feedback_msg)
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let parsed: delegation_proto::BrokerResponse = ok_resp.json().await.unwrap();
        assert!(
            !matches!(parsed, delegation_proto::BrokerResponse::Error { ref code, .. } if code == "missing_conversation" || code == "unauthorized"),
            "bound session token must reach broker without missing_conversation/unauthorized: {parsed:?}"
        );

        // 2. Bound Bot Coordinator token with mismatched X-Dimo-Conversation-Id -> 403.
        let mismatch_resp = client
            .post(format!("{base}/internal/companion"))
            .bearer_auth(coord_token)
            .header("x-dimo-product", "bot-coordinator")
            .header("x-dimo-conversation-id", Uuid::new_v4().to_string())
            .json(&feedback_msg)
            .send()
            .await
            .unwrap();
        assert_eq!(mismatch_resp.status(), StatusCode::FORBIDDEN);

        // 3. Shared product token spoofing a Bot session conversation ID -> 403.
        let spoof_resp = client
            .post(format!("{base}/internal/companion"))
            .bearer_auth("shared-product-token")
            .header("x-dimo-product", "bot-coordinator")
            .header("x-dimo-conversation-id", coord_conv.to_string())
            .json(&feedback_msg)
            .send()
            .await
            .unwrap();
        assert_eq!(spoof_resp.status(), StatusCode::FORBIDDEN);

        // 4. Missing or unknown bearer token -> 401.
        let unauth_resp = client
            .post(format!("{base}/internal/companion"))
            .header("x-dimo-product", "bot-coordinator")
            .json(&feedback_msg)
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        let bad_token_resp = client
            .post(format!("{base}/internal/companion"))
            .bearer_auth("not-a-valid-token")
            .header("x-dimo-product", "bot-coordinator")
            .json(&feedback_msg)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_token_resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn browser_mcp_tools_exposed_globally_and_gated_for_workers_and_settings() {
        use async_trait::async_trait;
        use browser_host::{BrowserBounds, BrowserHostError, BrowserService, BrowserSettings, NativeTabs};

        struct StubNative;
        #[async_trait]
        impl NativeTabs for StubNative {
            async fn open(&self, _: &str, _: &str, _: &BrowserBounds, _: &str) -> Result<(), BrowserHostError> { Ok(()) }
            async fn navigate(&self, _: &str, _: &str) -> Result<(), BrowserHostError> { Ok(()) }
            async fn close(&self, _: &str) -> Result<(), BrowserHostError> { Ok(()) }
            async fn set_bounds(&self, _: &str, _: &BrowserBounds) -> Result<(), BrowserHostError> { Ok(()) }
            async fn eval(&self, _: &str, _: &str) -> Result<String, BrowserHostError> {
                Ok(r#"{"generation":"1.0.1.abc","title":"Demo","url":"https://example.com/","viewport":{"width":1280,"height":800,"dpr":1.0},"tree":"- button \"OK\" [ref=e1]","refsCount":1,"truncated":false}"#.to_owned())
            }
            async fn current_url(&self, _: &str) -> Result<String, BrowserHostError> {
                Ok("https://example.com/".to_owned())
            }
            async fn go_back(&self, _: &str) -> Result<(), BrowserHostError> { Ok(()) }
            async fn go_forward(&self, _: &str) -> Result<(), BrowserHostError> { Ok(()) }
            async fn reload(&self, _: &str) -> Result<(), BrowserHostError> { Ok(()) }
            async fn set_zoom(&self, _: &str, _: f64) -> Result<(), BrowserHostError> { Ok(()) }
            async fn open_devtools(&self, _: &str) -> Result<(), BrowserHostError> { Ok(()) }
            async fn set_device(&self, _: &str, _: &str) -> Result<(), BrowserHostError> { Ok(()) }
            async fn inject(&self, _: &str, _: &str) -> Result<(), BrowserHostError> { Ok(()) }
        }

        let browser = Arc::new(BrowserService::new(Arc::new(StubNative), true));
        let browser_host = BrowserMcpToolsHost::default();
        browser_host.attach(browser.clone()).await;

        let gate = Arc::new(OfficialMcpRuntime::default());
        gate.publish_binding(plugins::OfficialMcpBinding {
            plugin_id: "host.superagent".into(),
            binary_id: "dimo-mcp".into(),
            product: "superagent".into(),
            features: 0,
            token: "workspace-product-token".into(),
        });

        let tokens = Arc::new(TokenRegistry::new());
        let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

        let coord_token = "browser-test-coord-token";
        let coord_conv = Uuid::new_v4();
        tokens.register_product_token(
            coord_token.into(),
            TokenEntry {
                parent_connection_id: "conn-coord".into(),
                parent_conversation_id: coord_conv,
                working_root: PathBuf::from("/tmp/coord"),
            },
            bot_coordinator_token_permissions(),
            "bot-coordinator",
        );
        bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator("bot-1"));

        let worker_denied_token = "browser-test-worker-denied";
        let worker_denied_conv = Uuid::new_v4();
        tokens.register_product_token(
            worker_denied_token.into(),
            TokenEntry {
                parent_connection_id: "conn-w1".into(),
                parent_conversation_id: worker_denied_conv,
                working_root: PathBuf::from("/tmp/w1"),
            },
            bot_worker_token_permissions(),
            "bot-worker",
        );
        bot_sessions.register_token(
            worker_denied_token,
            BotMcpCallerClaims::worker("bot-1", "wrun-1", vec!["github".into()]),
        );

        let worker_allowed_token = "browser-test-worker-allowed";
        let worker_allowed_conv = Uuid::new_v4();
        tokens.register_product_token(
            worker_allowed_token.into(),
            TokenEntry {
                parent_connection_id: "conn-w2".into(),
                parent_conversation_id: worker_allowed_conv,
                working_root: PathBuf::from("/tmp/w2"),
            },
            bot_worker_token_permissions(),
            "bot-worker",
        );
        bot_sessions.register_token(
            worker_allowed_token,
            BotMcpCallerClaims::worker("bot-1", "wrun-2", vec!["browser".into()]),
        );

        let broker = Arc::new(DelegationBroker::new(
            Arc::new(NullSpawner),
            Arc::new(NullDepth),
            Arc::new(NullStatus),
            Arc::new(NullMeta),
            Arc::new(NullEmitter),
            DelegationConfig::default(),
        ));
        let listener = Arc::new(DelegationListener::new(
            broker,
            tokens.clone(),
            Arc::new(NullParent),
        ));
        let base = start_product_mcp_gateway_with_isolated_browser(
            listener,
            tokens,
            gate,
            Arc::new(NullLookup),
            ProductMcpCommandHost::default(),
            None,
            BotMcpToolsHost::default(),
            bot_sessions,
            browser_host,
        )
        .await
        .expect("start gateway");

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Ordinary Workspace session sees and calls browser tools.
        let ws_list: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth("workspace-product-token")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let ws_tools = ws_list["result"]["tools"].as_array().expect("tools");
        assert!(ws_tools.iter().any(|t| t["name"] == "browser_open_tab"));
        assert!(ws_tools.iter().any(|t| t["name"] == "browser_snapshot"));

        let ws_open: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth("workspace-product-token")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "browser_open_tab", "arguments": { "url": "https://example.com/", "waitForLoad": false } }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ws_open["result"]["isError"], false);

        let ws_snap: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth("workspace-product-token")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "browser_snapshot", "arguments": {} }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ws_snap["result"]["isError"], false);

        // 2. Bot Coordinator sees and calls browser_list_tabs.
        let coord_list: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .json(&json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {} }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            coord_list["result"]["tools"]
                .as_array()
                .expect("tools")
                .iter()
                .any(|t| t["name"] == "browser_list_tabs")
        );
        let coord_tabs: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(coord_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "browser_list_tabs", "arguments": {} }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(coord_tabs["result"]["isError"], false);

        // 3. Bot Worker without 'browser' grant cannot see or call browser tools.
        let w_denied_list: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(worker_denied_token)
            .json(&json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list", "params": {} }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            !w_denied_list["result"]["tools"]
                .as_array()
                .expect("tools")
                .iter()
                .any(|t| t["name"] == "browser_list_tabs")
        );
        let w_denied_call: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(worker_denied_token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": { "name": "browser_list_tabs", "arguments": {} }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(w_denied_call["result"]["isError"], true);
        assert_eq!(
            w_denied_call["result"]["structuredContent"]["error_code"],
            "forbidden"
        );

        // 4. Bot Worker with 'browser' grant sees and calls browser_list_tabs.
        let w_allowed_list: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth(worker_allowed_token)
            .json(&json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/list", "params": {} }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            w_allowed_list["result"]["tools"]
                .as_array()
                .expect("tools")
                .iter()
                .any(|t| t["name"] == "browser_list_tabs")
        );

        // 5. Disabling toolsEnabled immediately hides all browser_* tools.
        let disabled = BrowserSettings {
            tools_enabled: false,
            ..Default::default()
        };
        browser.apply_settings(disabled);
        let after_disable: Value = client
            .post(format!("{base}/mcp"))
            .bearer_auth("workspace-product-token")
            .json(&json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list", "params": {} }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            !after_disable["result"]["tools"]
                .as_array()
                .expect("tools")
                .iter()
                .any(|t| t["name"].as_str().unwrap_or_default().starts_with("browser_"))
        );
    }

    #[tokio::test]
    async fn v1_call_accepts_product_session_and_bot_tokens_and_blocks_spoofing() {
        let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
        let tokens = Arc::new(TokenRegistry::new());
        let gate = Arc::new(OfficialMcpRuntime::default());
        gate.publish_binding(plugins::OfficialMcpBinding {
            plugin_id: "dimo.delegation".into(),
            binary_id: "dimo-mcp".into(),
            product: "superagent".into(),
            features: plugins::SESSION_FEAT_ALL,
            token: "v1-product-token".into(),
        });
        let bot_tools = BotMcpToolsHost::default();
        bot_tools.attach(Arc::new(fx.ctx.clone())).await;
        let bot_sessions = Arc::new(BotSessionTokenRegistry::new());

        // Regular non-Bot session token registered in TokenRegistry.
        let regular_conv = Uuid::new_v4();
        let regular_token = "dimo_cst_regular_session_tok";
        tokens.register_with_permissions(
            regular_token.to_string(),
            TokenEntry {
                parent_connection_id: "conn-regular".into(),
                parent_conversation_id: regular_conv,
                working_root: PathBuf::from(&fx.bot_a.home_path),
            },
            TokenPermissions::default(),
        );

        // Bound Bot Coordinator session token.
        let coord_conv = Uuid::new_v4();
        let coord_token = "dimo_cst_coord_tok";
        tokens.register_with_permissions(
            coord_token.to_string(),
            TokenEntry {
                parent_connection_id: "conn-coord".into(),
                parent_conversation_id: coord_conv,
                working_root: PathBuf::from(&fx.bot_a.home_path),
            },
            bot_coordinator_token_permissions(),
        );
        bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator(&fx.bot_a.id));
        bot_sessions
            .register_conversation(coord_conv, BotMcpCallerClaims::coordinator(&fx.bot_a.id));

        // Bound Bot Worker session token.
        let worker_conv = Uuid::new_v4();
        let worker_token = "dimo_cst_worker_tok";
        tokens.register_with_permissions(
            worker_token.to_string(),
            TokenEntry {
                parent_connection_id: "conn-worker".into(),
                parent_conversation_id: worker_conv,
                working_root: PathBuf::from(&fx.bot_a.home_path),
            },
            bot_worker_token_permissions(),
        );
        bot_sessions.register_token(
            worker_token,
            BotMcpCallerClaims::worker(&fx.bot_a.id, "wrun-1", Vec::new()),
        );
        bot_sessions.register_conversation(
            worker_conv,
            BotMcpCallerClaims::worker(&fx.bot_a.id, "wrun-1", Vec::new()),
        );

        let broker = Arc::new(DelegationBroker::new(
            Arc::new(NullSpawner),
            Arc::new(NullDepth),
            Arc::new(NullStatus),
            Arc::new(NullMeta),
            Arc::new(NullEmitter),
            DelegationConfig::default(),
        ));
        let listener = Arc::new(DelegationListener::new(
            broker,
            tokens.clone(),
            Arc::new(NullParent),
        ));
        let base = start_product_mcp_gateway_with_bot_tools(
            listener,
            tokens,
            gate,
            Arc::new(NullLookup),
            ProductMcpCommandHost::default(),
            None,
            bot_tools,
            bot_sessions,
        )
        .await
        .expect("start gateway");

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let body = json!({ "operation_id": Uuid::new_v4().to_string(), "args": {} });

        // 1. Missing or unknown bearer token -> 401.
        let unauth = client
            .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let bad_tok = client
            .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
            .bearer_auth("bogus-token")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_tok.status(), StatusCode::UNAUTHORIZED);

        // 2. Valid product token, regular session token, Bot Coordinator token, and Bot Worker
        //    token all pass auth (reaching host_starting 503 because command_host is unattached).
        for (token, conv_id) in [
            ("v1-product-token", None),
            (regular_token, Some(regular_conv)),
            (coord_token, Some(coord_conv)),
            (worker_token, Some(worker_conv)),
        ] {
            let mut req = client
                .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
                .bearer_auth(token)
                .json(&body);
            if let Some(id) = conv_id {
                req = req.header("x-dimo-conversation-id", id.to_string());
            }
            let resp = req.send().await.unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::SERVICE_UNAVAILABLE,
                "token {token} should pass auth and reach command_host"
            );
        }

        // 3. Mismatched X-Dimo-Conversation-Id on a bound session token -> 403.
        let mismatch = client
            .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
            .bearer_auth(regular_token)
            .header("x-dimo-conversation-id", Uuid::new_v4().to_string())
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(mismatch.status(), StatusCode::FORBIDDEN);

        // 4. Shared product token spoofing a Bot conversation ID -> 403.
        let spoof = client
            .post(format!("{base}/api/v1/call/pulse_deck_snapshot"))
            .bearer_auth("v1-product-token")
            .header("x-dimo-conversation-id", coord_conv.to_string())
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(spoof.status(), StatusCode::FORBIDDEN);

        // 5. Coordinator scopes include Pulse/Workflow/Search/Bot/Group command scopes while
        //    strictly excluding global admin scopes.
        let coord = bot_coordinator_scopes();
        for required in [
            "automation.read",
            "automation.write",
            "workflow.read",
            "workflow.write",
            "workflow.run",
            "workflow.approve",
            "conversation.read",
            "conversation.write",
            "application.call",
        ] {
            assert!(coord.contains(required), "coordinator missing {required}");
        }
    }
}
