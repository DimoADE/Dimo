//! Loopback per-Bot MCP Credential Relay (`POST /mcp/bot/{bot_id}`, ADR-0095).
//!
//! Enforces strict per-Bot and per-Worker tool isolation:
//! - Authenticates every request with an ephemeral session bearer token issued by
//!   [`BotRelayTokenRegistry`] and never trusts caller-supplied `bot_id` claims.
//! - Filters `tools/list` and authorizes `tools/call` strictly via [`BotConnectorService`].
//! - Injects Host Vault credentials exclusively inside Rust Host on outbound HTTP requests.
//! - Uses `reqwest::redirect::Policy::none()` so `3xx` redirects never leak `Authorization` headers.
//! - Redacts upstream responses and errors with [`SecretScanner::redact_text`] before returning.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use api_types::bot_v2::{
    BotConnectorBindingRecord, ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind,
    ConnectorOwnerKind,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use bots::{
    BotConnectorService, BotError,
    connectors::{AuthorizedToolCallCheck, DefaultBotConnectorService},
};
use db::models::bot_v2::ConnectorAccountDb;
use rand::{RngCore, rngs::OsRng};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};
use services::vault::CredentialVault;
use sqlx::SqlitePool;
use tokio::net::TcpListener;
use utils::secret_scanner::SecretScanner;

const DEFAULT_TOKEN_TTL: Duration = Duration::from_secs(3600);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(30);
const TOOL_NAMESPACE_SEPARATOR: &str = "__";
/// Maximum upstream MCP HTTP response body size (10 MiB) to guard against memory exhaustion.
pub const MAX_UPSTREAM_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

/// Authenticated session claims bound to an ephemeral per-session relay bearer token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRelaySessionClaims {
    pub bot_id: String,
    pub worker_run_id: Option<String>,
    pub worker_connector_grants: Vec<String>,
    pub expires_at: Instant,
}

impl BotRelaySessionClaims {
    /// Returns `true` when this token belongs to a dispatched Bot Worker rather than a Coordinator.
    pub fn is_worker(&self) -> bool {
        self.worker_run_id.is_some()
    }
}

/// In-memory registry of short-lived per-session bearer tokens for `POST /mcp/bot/{bot_id}`.
#[derive(Debug, Clone)]
pub struct BotRelayTokenRegistry {
    tokens: Arc<RwLock<HashMap<String, BotRelaySessionClaims>>>,
    default_ttl: Duration,
}

impl Default for BotRelayTokenRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl BotRelayTokenRegistry {
    /// Creates a token registry with the default 1-hour TTL.
    pub fn new() -> Self {
        Self::with_default_ttl(DEFAULT_TOKEN_TTL)
    }

    /// Creates a token registry with a custom default TTL.
    pub fn with_default_ttl(default_ttl: Duration) -> Self {
        Self {
            tokens: Arc::new(RwLock::new(HashMap::new())),
            default_ttl,
        }
    }

    /// Issues an ephemeral Coordinator token scoped strictly to `bot_id`.
    pub fn issue_coordinator_token(&self, bot_id: impl Into<String>) -> String {
        self.issue_token_with_ttl(bot_id, None, Vec::new(), self.default_ttl)
    }

    /// Issues an ephemeral Worker token scoped strictly to `bot_id`, `worker_run_id`,
    /// and explicit `worker_connector_grants`.
    pub fn issue_worker_token(
        &self,
        bot_id: impl Into<String>,
        worker_run_id: impl Into<String>,
        worker_connector_grants: Vec<String>,
    ) -> String {
        self.issue_token_with_ttl(
            bot_id,
            Some(worker_run_id.into()),
            worker_connector_grants,
            self.default_ttl,
        )
    }

    /// Issues an ephemeral session token with an explicit TTL, automatically pruning
    /// any previously expired tokens so the registry never grows unboundedly.
    pub fn issue_token_with_ttl(
        &self,
        bot_id: impl Into<String>,
        worker_run_id: Option<String>,
        worker_connector_grants: Vec<String>,
        ttl: Duration,
    ) -> String {
        let mut raw = [0u8; 32];
        OsRng.fill_bytes(&mut raw);
        let token = format!("dimo_brt_{}", URL_SAFE_NO_PAD.encode(raw));
        let now = Instant::now();
        let claims = BotRelaySessionClaims {
            bot_id: bot_id.into(),
            worker_run_id,
            worker_connector_grants,
            expires_at: now + ttl,
        };
        if let Ok(mut map) = self.tokens.write() {
            map.retain(|_, existing| existing.expires_at > now);
            map.insert(token.clone(), claims);
        }
        token
    }

    /// Validates `token` and returns its bound [`BotRelaySessionClaims`] if active and unexpired.
    pub fn validate(&self, token: &str) -> Option<BotRelaySessionClaims> {
        let now = Instant::now();
        let entry = self
            .tokens
            .read()
            .ok()
            .and_then(|map| map.get(token).cloned())?;
        if entry.expires_at <= now {
            self.revoke(token);
            return None;
        }
        Some(entry)
    }

    /// Revokes a previously issued token.
    pub fn revoke(&self, token: &str) -> bool {
        self.tokens
            .write()
            .ok()
            .and_then(|mut map| map.remove(token))
            .is_some()
    }

    /// Removes all expired tokens and returns the number pruned.
    pub fn prune_expired(&self) -> usize {
        let now = Instant::now();
        let Ok(mut map) = self.tokens.write() else {
            return 0;
        };
        let before = map.len();
        map.retain(|_, claims| claims.expires_at > now);
        before - map.len()
    }

    /// Returns the number of currently stored tokens (for diagnostics/tests).
    #[cfg(test)]
    fn len(&self) -> usize {
        self.tokens.read().map(|map| map.len()).unwrap_or(0)
    }
}

/// Shared Axum state for the loopback per-Bot MCP credential relay.
#[derive(Clone)]
pub struct BotMcpRelayState {
    connectors: Arc<dyn BotConnectorService>,
    pool: SqlitePool,
    vault: Arc<dyn CredentialVault>,
    tokens: Arc<BotRelayTokenRegistry>,
    http_client: reqwest::Client,
    allow_loopback_upstreams: bool,
    max_response_bytes: usize,
}

impl BotMcpRelayState {
    /// Builds relay state with a hardened `reqwest::Client` that never follows `3xx` redirects.
    ///
    /// Loopback upstreams (`127.0.0.0/8`, `::1`, `localhost`) are rejected by default for SSRF
    /// protection; opt in explicitly via [`Self::with_allow_loopback_upstreams`] for local MCP
    /// servers or unit tests.
    pub fn new(
        connectors: Arc<dyn BotConnectorService>,
        pool: SqlitePool,
        vault: Arc<dyn CredentialVault>,
        tokens: Arc<BotRelayTokenRegistry>,
    ) -> Result<Self, reqwest::Error> {
        Ok(Self {
            connectors,
            pool,
            vault,
            tokens,
            http_client: build_no_redirect_http_client()?,
            allow_loopback_upstreams: false,
            max_response_bytes: MAX_UPSTREAM_RESPONSE_BYTES,
        })
    }

    /// Explicitly permits or denies loopback (`127.0.0.0/8`, `::1`, `localhost`) upstream MCP URLs.
    /// Link-local, cloud metadata, and RFC1918 private IPs are ALWAYS blocked regardless of this flag.
    pub fn with_allow_loopback_upstreams(mut self, allow: bool) -> Self {
        self.allow_loopback_upstreams = allow;
        self
    }

    /// Overrides the maximum upstream response body size in bytes (defaults to 10 MiB).
    #[cfg(test)]
    pub(crate) fn with_max_response_bytes(mut self, max_bytes: usize) -> Self {
        self.max_response_bytes = max_bytes;
        self
    }

    pub fn tokens(&self) -> &Arc<BotRelayTokenRegistry> {
        &self.tokens
    }
}

/// Constructs an outbound HTTP client with [`reqwest::redirect::Policy::none()`] so
/// cross-host `3xx` redirects can never forward injected `Authorization` or API key headers.
pub fn build_no_redirect_http_client() -> Result<reqwest::Client, reqwest::Error> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(UPSTREAM_TIMEOUT)
        .build()
}

/// Builds the Axum [`Router`] serving `POST /mcp/bot/{bot_id}`.
pub fn bot_mcp_relay_router(state: BotMcpRelayState) -> Router {
    Router::new()
        .route("/mcp/bot/{bot_id}", post(handle_bot_mcp_jsonrpc))
        .with_state(state)
}

/// Binds an ephemeral loopback listener on `127.0.0.1:0` serving [`bot_mcp_relay_router`]
/// and returns its base URL (e.g. `http://127.0.0.1:54321`).
pub async fn start_bot_mcp_relay(state: BotMcpRelayState) -> Result<String, std::io::Error> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let base_url = format!("http://{addr}");
    let app = bot_mcp_relay_router(state);
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            tracing::warn!("bot MCP credential relay stopped: {error}");
        }
    });
    Ok(base_url)
}

async fn handle_bot_mcp_jsonrpc(
    State(state): State<BotMcpRelayState>,
    Path(path_bot_id): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    let id = payload.get("id").cloned();

    let Some(bearer) = extract_bearer(&headers) else {
        return jsonrpc_http_err(
            StatusCode::UNAUTHORIZED,
            id,
            -32001,
            "missing or malformed bearer token",
        );
    };
    let Some(claims) = state.tokens.validate(bearer) else {
        return jsonrpc_http_err(
            StatusCode::UNAUTHORIZED,
            id,
            -32001,
            "invalid or expired bot relay bearer token",
        );
    };

    // Never trust path or body bot_id unless it matches the authenticated token's bot_id.
    if claims.bot_id != path_bot_id {
        return jsonrpc_http_err(
            StatusCode::FORBIDDEN,
            id,
            -32003,
            "token bot_id does not match requested /mcp/bot/{bot_id} route",
        );
    }
    if has_mismatched_body_bot_id(&payload, &claims.bot_id) {
        return jsonrpc_http_err(
            StatusCode::FORBIDDEN,
            id,
            -32003,
            "request body bot_id does not match authenticated session token",
        );
    }

    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    match method {
        "initialize" => jsonrpc_ok(
            id,
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "dimo-bot-mcp-relay",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            }),
        ),
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "ping" => jsonrpc_ok(id, json!({})),
        "tools/list" => handle_tools_list(&state, &claims, id).await,
        "tools/call" => handle_tools_call(&state, &claims, id, &payload).await,
        other => jsonrpc_http_err(
            StatusCode::OK,
            id,
            -32601,
            format!("method '{other}' not found"),
        ),
    }
}

async fn handle_tools_list(
    state: &BotMcpRelayState,
    claims: &BotRelaySessionClaims,
    id: Option<Value>,
) -> Response {
    let bindings = match authorized_mcp_bindings(state, claims).await {
        Ok(bindings) => bindings,
        Err(error) => {
            return jsonrpc_http_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                id,
                -32000,
                format!("failed to list bot connector bindings: {error}"),
            );
        }
    };

    let mut tools = Vec::new();
    for binding in bindings {
        let discovered = discover_tools_for_binding(state, &binding).await;
        for mut tool in discovered {
            let Some(raw_name) = tool
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned)
            else {
                continue;
            };

            let upstream_name = strip_binding_prefix(&binding.binding_id, &raw_name);
            if !DefaultBotConnectorService::is_tool_allowed(&binding, upstream_name) {
                continue;
            }

            let exposed_name = format!(
                "{}{TOOL_NAMESPACE_SEPARATOR}{upstream_name}",
                binding.binding_id
            );
            if let Some(obj) = tool.as_object_mut() {
                obj.insert("name".to_string(), Value::String(exposed_name));
                obj.insert(
                    "_meta".to_string(),
                    json!({
                        "bindingId": binding.binding_id,
                        "upstreamToolName": upstream_name,
                    }),
                );
            }
            tools.push(tool);
        }
    }

    jsonrpc_ok(id, json!({ "tools": tools }))
}

async fn handle_tools_call(
    state: &BotMcpRelayState,
    claims: &BotRelaySessionClaims,
    id: Option<Value>,
    payload: &Value,
) -> Response {
    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    let Some(raw_tool_name) = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
    else {
        return jsonrpc_http_err(
            StatusCode::BAD_REQUEST,
            id,
            -32602,
            "params.name is required",
        );
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let Some((binding_id, upstream_tool_name)) =
        resolve_tool_target(state, claims, &params, raw_tool_name).await
    else {
        return jsonrpc_http_err(
            StatusCode::FORBIDDEN,
            id,
            -32003,
            format!(
                "tool `{raw_tool_name}` is not authorized for bot `{}`",
                claims.bot_id
            ),
        );
    };

    let binding = match state
        .connectors
        .authorize_tool_call(AuthorizedToolCallCheck {
            bot_id: claims.bot_id.clone(),
            binding_id: binding_id.clone(),
            tool_name: upstream_tool_name.clone(),
            is_worker: claims.is_worker(),
            worker_connector_grants: claims.worker_connector_grants.clone(),
        })
        .await
    {
        Ok(binding) => binding,
        Err(BotError::UnauthorizedConnector { bot_id, tool_name }) => {
            return jsonrpc_http_err(
                StatusCode::FORBIDDEN,
                id,
                -32003,
                format!("connector tool `{tool_name}` is not authorized for bot `{bot_id}`"),
            );
        }
        Err(error) => {
            return jsonrpc_http_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                id,
                -32000,
                format!("connector authorization failed: {error}"),
            );
        }
    };

    let Some(endpoint) = binding_endpoint(&binding) else {
        return jsonrpc_http_err(
            StatusCode::BAD_GATEWAY,
            id,
            -32004,
            format!(
                "MCP binding `{}` has no configured upstream endpoint",
                binding.binding_id
            ),
        );
    };

    let upstream_rpc = json!({
        "jsonrpc": "2.0",
        "id": id.clone().unwrap_or_else(|| json!(1)),
        "method": "tools/call",
        "params": {
            "name": upstream_tool_name,
            "arguments": arguments,
        }
    });

    match forward_upstream_jsonrpc(state, &binding, endpoint, &upstream_rpc).await {
        Ok(UpstreamOutcome::Result(result_value)) => jsonrpc_ok(id, result_value),
        Ok(UpstreamOutcome::RpcError { code, message }) => {
            jsonrpc_http_err(StatusCode::OK, id, code, message)
        }
        Err(ForwardError::AccountUnavailable(message)) => {
            jsonrpc_http_err(StatusCode::FORBIDDEN, id, -32003, message)
        }
        Err(ForwardError::SsrfBlocked(message)) => {
            jsonrpc_http_err(StatusCode::FORBIDDEN, id, -32003, message)
        }
        Err(ForwardError::RedirectBlocked { status }) => jsonrpc_http_err(
            StatusCode::BAD_GATEWAY,
            id,
            -32005,
            format!("upstream MCP redirect ({status}) was blocked to prevent credential leakage"),
        ),
        Err(ForwardError::ResponseTooLarge { limit }) => jsonrpc_http_err(
            StatusCode::BAD_GATEWAY,
            id,
            -32004,
            format!("upstream MCP response exceeded maximum allowed size ({limit} bytes)"),
        ),
        Err(ForwardError::UpstreamHttp { status, body }) => jsonrpc_http_err(
            StatusCode::BAD_GATEWAY,
            id,
            -32004,
            format!("upstream MCP returned HTTP {status}: {body}"),
        ),
        Err(ForwardError::Transport(message)) => {
            jsonrpc_http_err(StatusCode::BAD_GATEWAY, id, -32004, message)
        }
    }
}

async fn authorized_mcp_bindings(
    state: &BotMcpRelayState,
    claims: &BotRelaySessionClaims,
) -> Result<Vec<BotConnectorBindingRecord>, BotError> {
    let bindings = state
        .connectors
        .list_bindings(ConnectorOwnerKind::Bot, &claims.bot_id)
        .await?;
    Ok(bindings
        .into_iter()
        .filter(|binding| {
            binding.owner_kind == ConnectorOwnerKind::Bot
                && binding.owner_id == claims.bot_id
                && binding.connector_kind == ConnectorBindingKind::McpServer
                && binding.enabled
                && (!claims.is_worker()
                    || (binding.inheritable_by_workers
                        && claims
                            .worker_connector_grants
                            .iter()
                            .any(|grant| grant == &binding.binding_id)))
        })
        .collect())
}

async fn discover_tools_for_binding(
    state: &BotMcpRelayState,
    binding: &BotConnectorBindingRecord,
) -> Vec<Value> {
    if let Some(static_tools) = binding.config_json.get("tools").and_then(Value::as_array) {
        return static_tools.clone();
    }

    if let Some(endpoint) = binding_endpoint(binding) {
        let rpc = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {},
        });
        if let Ok(UpstreamOutcome::Result(result)) =
            forward_upstream_jsonrpc(state, binding, endpoint, &rpc).await
            && let Some(tools) = result.get("tools").and_then(Value::as_array)
        {
            return tools.clone();
        }
    }

    // Fallback: synthesize descriptors from explicitly configured non-wildcard allowed_tools.
    binding
        .allowed_tools
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|tool| !tool.is_empty() && *tool != "*")
        .map(|tool| {
            json!({
                "name": tool,
                "description": format!("MCP tool `{tool}` via binding `{}`", binding.binding_id),
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                }
            })
        })
        .collect()
}

async fn resolve_tool_target(
    state: &BotMcpRelayState,
    claims: &BotRelaySessionClaims,
    params: &Value,
    raw_tool_name: &str,
) -> Option<(String, String)> {
    let explicit_binding = params
        .get("bindingId")
        .or_else(|| params.get("binding_id"))
        .or_else(|| {
            params
                .get("_meta")
                .and_then(|meta| meta.get("bindingId").or_else(|| meta.get("binding_id")))
        })
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(binding_id) = explicit_binding {
        let upstream_name = strip_binding_prefix(binding_id, raw_tool_name).to_string();
        return Some((binding_id.to_string(), upstream_name));
    }

    if let Some((binding_id, upstream_name)) = raw_tool_name.split_once(TOOL_NAMESPACE_SEPARATOR) {
        let binding_id = binding_id.trim();
        let upstream_name = upstream_name.trim();
        if !binding_id.is_empty() && !upstream_name.is_empty() {
            return Some((binding_id.to_string(), upstream_name.to_string()));
        }
    }

    // Unprefixed tool name: match strictly against the authenticated bot's enabled MCP bindings.
    let bindings = authorized_mcp_bindings(state, claims).await.ok()?;
    for binding in bindings {
        let listed_in_static_tools = binding
            .config_json
            .get("tools")
            .and_then(Value::as_array)
            .is_some_and(|tools| {
                tools.iter().any(|tool| {
                    tool.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| {
                            strip_binding_prefix(&binding.binding_id, name) == raw_tool_name
                        })
                })
            });
        let listed_in_allowed = binding
            .allowed_tools
            .iter()
            .any(|tool| tool.trim() == raw_tool_name);
        if listed_in_static_tools || listed_in_allowed {
            return Some((binding.binding_id, raw_tool_name.to_string()));
        }
    }

    None
}

enum UpstreamOutcome {
    Result(Value),
    RpcError { code: i64, message: String },
}

enum ForwardError {
    AccountUnavailable(String),
    SsrfBlocked(String),
    RedirectBlocked { status: StatusCode },
    ResponseTooLarge { limit: usize },
    UpstreamHttp { status: StatusCode, body: String },
    Transport(String),
}

struct PreparedOutboundAuth {
    headers: Vec<(HeaderName, HeaderValue)>,
    known_secrets: Vec<String>,
}

fn upsert_header(
    headers: &mut Vec<(HeaderName, HeaderValue)>,
    name: HeaderName,
    value: HeaderValue,
) {
    headers.retain(|(existing_name, _)| existing_name != name);
    headers.push((name, value));
}

async fn prepare_outbound_auth(
    state: &BotMcpRelayState,
    binding: &BotConnectorBindingRecord,
) -> Result<PreparedOutboundAuth, ForwardError> {
    let mut headers = Vec::new();
    let mut known_secrets = Vec::new();

    // Non-secret static headers from config_json.headers (secret headers were already rejected on write).
    if let Some(static_headers) = binding
        .config_json
        .get("headers")
        .and_then(Value::as_object)
    {
        for (name, val) in static_headers {
            let Some(val_str) = val.as_str() else {
                continue;
            };
            if let (Ok(header_name), Ok(header_value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(val_str),
            ) {
                upsert_header(&mut headers, header_name, header_value);
            }
        }
    }

    let Some(account_id) = binding
        .account_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(PreparedOutboundAuth {
            headers,
            known_secrets,
        });
    };

    let account = ConnectorAccountDb::get_by_id(&state.pool, account_id)
        .await
        .map_err(|err| ForwardError::Transport(format!("failed to read connector account: {err}")))?
        .ok_or_else(|| {
            ForwardError::AccountUnavailable(format!("connector account `{account_id}` not found"))
        })?;

    if account.status != ConnectorAccountStatus::Active {
        return Err(ForwardError::AccountUnavailable(format!(
            "connector account `{account_id}` is `{}` and cannot be used",
            account.status.as_str()
        )));
    }

    if account.auth_kind == ConnectorAuthKind::None {
        return Ok(PreparedOutboundAuth {
            headers,
            known_secrets,
        });
    }

    let raw_secret = state
        .vault
        .get_secret(&account.vault_key)
        .await
        .map_err(|err| {
            ForwardError::Transport(format!("failed to read Host Vault credential: {err}"))
        })?
        .ok_or_else(|| {
            ForwardError::AccountUnavailable(format!(
                "Host Vault credential missing for connector account `{account_id}`"
            ))
        })?;

    collect_known_secrets_from_raw(&raw_secret, &mut known_secrets);

    let configured_header_name = binding
        .config_json
        .get("authHeader")
        .or_else(|| binding.config_json.get("auth_header"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let configured_prefix = binding
        .config_json
        .get("authPrefix")
        .or_else(|| binding.config_json.get("auth_prefix"))
        .and_then(Value::as_str);

    if let Ok(Value::Object(secret_obj)) = serde_json::from_str::<Value>(&raw_secret) {
        inject_structured_secret_headers(
            &secret_obj,
            account.auth_kind,
            configured_header_name,
            configured_prefix,
            &mut headers,
        )?;
    } else {
        inject_single_secret_header(
            &raw_secret,
            account.auth_kind,
            configured_header_name,
            configured_prefix,
            &mut headers,
        )?;
    }

    Ok(PreparedOutboundAuth {
        headers,
        known_secrets,
    })
}

fn inject_structured_secret_headers(
    secret_obj: &Map<String, Value>,
    auth_kind: ConnectorAuthKind,
    configured_header_name: Option<&str>,
    configured_prefix: Option<&str>,
    headers: &mut Vec<(HeaderName, HeaderValue)>,
) -> Result<(), ForwardError> {
    if let Some(extra_headers) = secret_obj.get("headers").and_then(Value::as_object) {
        for (name, val) in extra_headers {
            if let Some(val_str) = val.as_str() {
                let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|err| {
                    ForwardError::Transport(format!("invalid secret header name: {err}"))
                })?;
                let header_value = HeaderValue::from_str(val_str).map_err(|err| {
                    ForwardError::Transport(format!("invalid secret header value: {err}"))
                })?;
                upsert_header(headers, header_name, header_value);
            }
        }
    }

    let token_val = secret_obj
        .get("token")
        .or_else(|| secret_obj.get("accessToken"))
        .or_else(|| secret_obj.get("access_token"))
        .or_else(|| secret_obj.get("apiKey"))
        .or_else(|| secret_obj.get("api_key"))
        .or_else(|| secret_obj.get("botToken"))
        .or_else(|| secret_obj.get("bot_token"))
        .or_else(|| secret_obj.get("secret"))
        .and_then(Value::as_str);

    if let Some(secret) = token_val {
        let header_name = secret_obj
            .get("headerName")
            .or_else(|| secret_obj.get("header_name"))
            .and_then(Value::as_str)
            .or(configured_header_name);
        let header_prefix = secret_obj
            .get("headerPrefix")
            .or_else(|| secret_obj.get("header_prefix"))
            .and_then(Value::as_str)
            .or(configured_prefix);
        inject_single_secret_header(secret, auth_kind, header_name, header_prefix, headers)?;
    }

    Ok(())
}

fn inject_single_secret_header(
    secret: &str,
    auth_kind: ConnectorAuthKind,
    configured_header_name: Option<&str>,
    configured_prefix: Option<&str>,
    headers: &mut Vec<(HeaderName, HeaderValue)>,
) -> Result<(), ForwardError> {
    let header_name = match configured_header_name {
        Some(name) => HeaderName::from_bytes(name.as_bytes()).map_err(|err| {
            ForwardError::Transport(format!("invalid auth header name `{name}`: {err}"))
        })?,
        None => AUTHORIZATION,
    };

    let prefix = match configured_prefix {
        Some(prefix) => prefix,
        None if header_name == AUTHORIZATION => match auth_kind {
            ConnectorAuthKind::Oauth
            | ConnectorAuthKind::ApiKey
            | ConnectorAuthKind::BotToken
            | ConnectorAuthKind::AppSecret => "Bearer ",
            ConnectorAuthKind::None => "",
        },
        None => "",
    };

    let value_str = if prefix.is_empty() || secret.starts_with(prefix) {
        secret.to_string()
    } else {
        format!("{prefix}{secret}")
    };
    let header_value = HeaderValue::from_str(&value_str)
        .map_err(|err| ForwardError::Transport(format!("invalid auth header value: {err}")))?;
    upsert_header(headers, header_name, header_value);
    Ok(())
}

fn is_disallowed_ipv4(ip: Ipv4Addr, allow_loopback: bool) -> bool {
    if ip.is_loopback() {
        return !allow_loopback;
    }
    let [a, b, _, _] = ip.octets();
    let is_cgnat = a == 100 && (b & 0b1100_0000) == 64; // 100.64.0.0/10 (includes 100.100.100.200)
    ip.is_link_local() // 169.254.0.0/16 (AWS/GCP/Azure metadata 169.254.169.254)
        || ip.is_private() // 10/8, 172.16/12, 192.168/16
        || ip.is_unspecified() // 0.0.0.0
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || is_cgnat
}

fn is_disallowed_ipv6(ip: Ipv6Addr, allow_loopback: bool) -> bool {
    if let Some(mapped_v4) = ip.to_ipv4_mapped() {
        return is_disallowed_ipv4(mapped_v4, allow_loopback);
    }
    if ip.is_loopback() {
        return !allow_loopback;
    }
    let segments = ip.segments();
    let is_unique_local = (segments[0] & 0xfe00) == 0xfc00; // fc00::/7 (includes fd00:ec2::254)
    let is_unicast_link_local = (segments[0] & 0xffc0) == 0xfe80; // fe80::/10
    ip.is_unspecified() || ip.is_multicast() || is_unique_local || is_unicast_link_local
}

fn is_disallowed_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4, allow_loopback),
        IpAddr::V6(v6) => is_disallowed_ipv6(v6, allow_loopback),
    }
}

fn is_blocked_metadata_hostname(host: &str) -> bool {
    let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "metadata"
            | "metadata.google.internal"
            | "metadata.goog"
            | "metadata.azure.internal"
            | "instance-data"
            | "instance-data.ec2.internal"
    )
}

async fn validate_upstream_url(
    endpoint: &str,
    allow_loopback: bool,
) -> Result<reqwest::Url, ForwardError> {
    let url = reqwest::Url::parse(endpoint).map_err(|err| {
        ForwardError::SsrfBlocked(format!("invalid upstream MCP endpoint URL: {err}"))
    })?;
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(ForwardError::SsrfBlocked(format!(
            "upstream MCP URL scheme `{scheme}` is not permitted (only http/https allowed)"
        )));
    }
    let Some(host) = url.host() else {
        return Err(ForwardError::SsrfBlocked(
            "upstream MCP URL must include a valid host".to_string(),
        ));
    };

    match host {
        url::Host::Ipv4(v4) => {
            if is_disallowed_ipv4(v4, allow_loopback) {
                return Err(ForwardError::SsrfBlocked(format!(
                    "upstream MCP IP `{v4}` is blocked by SSRF policy"
                )));
            }
        }
        url::Host::Ipv6(v6) => {
            if is_disallowed_ipv6(v6, allow_loopback) {
                return Err(ForwardError::SsrfBlocked(format!(
                    "upstream MCP IP `{v6}` is blocked by SSRF policy"
                )));
            }
        }
        url::Host::Domain(domain) => {
            let lower = domain.trim().trim_end_matches('.').to_ascii_lowercase();
            if is_blocked_metadata_hostname(&lower) {
                return Err(ForwardError::SsrfBlocked(format!(
                    "upstream MCP host `{domain}` is blocked by cloud metadata SSRF policy"
                )));
            }
            if (lower == "localhost" || lower.ends_with(".localhost")) && !allow_loopback {
                return Err(ForwardError::SsrfBlocked(format!(
                    "upstream MCP loopback host `{domain}` is blocked by SSRF policy"
                )));
            }
            let port = url.port_or_known_default().unwrap_or(443);
            let addrs = tokio::net::lookup_host((domain, port))
                .await
                .map_err(|err| {
                    ForwardError::Transport(format!(
                        "failed to resolve upstream MCP host `{domain}`: {err}"
                    ))
                })?;
            let mut resolved_any = false;
            for addr in addrs {
                resolved_any = true;
                if is_disallowed_ip(addr.ip(), allow_loopback) {
                    return Err(ForwardError::SsrfBlocked(format!(
                        "upstream MCP host `{domain}` resolved to blocked IP `{}`",
                        addr.ip()
                    )));
                }
            }
            if !resolved_any {
                return Err(ForwardError::Transport(format!(
                    "upstream MCP host `{domain}` did not resolve to any IP address"
                )));
            }
        }
    }

    Ok(url)
}

async fn read_bounded_response_text(
    mut response: reqwest::Response,
    max_bytes: usize,
    secret_refs: &[&str],
) -> Result<String, ForwardError> {
    if let Some(content_len) = response.content_length()
        && content_len > max_bytes as u64
    {
        return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| {
        let redacted_err = SecretScanner::redact_text(&err.to_string(), secret_refs);
        ForwardError::Transport(format!(
            "failed to read upstream MCP response: {redacted_err}"
        ))
    })? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

async fn forward_upstream_jsonrpc(
    state: &BotMcpRelayState,
    binding: &BotConnectorBindingRecord,
    endpoint: &str,
    rpc_payload: &Value,
) -> Result<UpstreamOutcome, ForwardError> {
    let validated_url = validate_upstream_url(endpoint, state.allow_loopback_upstreams).await?;
    let auth = prepare_outbound_auth(state, binding).await?;
    let secret_refs: Vec<&str> = auth.known_secrets.iter().map(String::as_str).collect();

    let mut request = state
        .http_client
        .post(validated_url)
        .header(CONTENT_TYPE, "application/json")
        .json(rpc_payload);
    for (name, value) in auth.headers {
        request = request.header(name, value);
    }

    let response = request.send().await.map_err(|err| {
        let redacted_err = SecretScanner::redact_text(&err.to_string(), &secret_refs);
        ForwardError::Transport(format!("upstream MCP request failed: {redacted_err}"))
    })?;

    let status = response.status();
    if status.is_redirection() {
        return Err(ForwardError::RedirectBlocked { status });
    }

    let raw_body =
        read_bounded_response_text(response, state.max_response_bytes, &secret_refs).await?;

    // Always redact both known Host Vault secrets and static secret patterns before returning.
    let redacted_body = SecretScanner::redact_text(&raw_body, &secret_refs);

    if !status.is_success() {
        return Err(ForwardError::UpstreamHttp {
            status,
            body: redacted_body,
        });
    }

    match serde_json::from_str::<Value>(&redacted_body) {
        Ok(Value::Object(mut obj)) => {
            if let Some(error) = obj.remove("error") {
                let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32000);
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .map(|msg| SecretScanner::redact_text(msg, &secret_refs))
                    .unwrap_or_else(|| "upstream MCP error".to_string());
                Ok(UpstreamOutcome::RpcError { code, message })
            } else if let Some(result) = obj.remove("result") {
                Ok(UpstreamOutcome::Result(result))
            } else {
                Ok(UpstreamOutcome::Result(Value::Object(obj)))
            }
        }
        Ok(other) => Ok(UpstreamOutcome::Result(other)),
        Err(_) => Ok(UpstreamOutcome::Result(json!({
            "content": [{ "type": "text", "text": redacted_body }],
            "isError": false,
        }))),
    }
}

fn collect_known_secrets_from_raw(raw_secret: &str, out: &mut Vec<String>) {
    push_secret_variants(raw_secret, out);
    if let Ok(parsed) = serde_json::from_str::<Value>(raw_secret) {
        collect_json_strings(&parsed, out);
    }
}

fn collect_json_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => push_secret_variants(s, out),
        Value::Array(items) => {
            for item in items {
                collect_json_strings(item, out);
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                collect_json_strings(val, out);
            }
        }
        _ => {}
    }
}

fn push_secret_variants(secret: &str, out: &mut Vec<String>) {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return;
    }
    out.push(trimmed.to_string());
    // Also capture JSON-escaped representation so escaped secrets in JSON payloads are redacted.
    if let Ok(escaped) = serde_json::to_string(trimmed)
        && escaped.len() >= 2
    {
        let inner = &escaped[1..escaped.len() - 1];
        if inner != trimmed {
            out.push(inner.to_string());
        }
    }
}

fn binding_endpoint(binding: &BotConnectorBindingRecord) -> Option<&str> {
    binding
        .config_json
        .get("endpoint")
        .or_else(|| binding.config_json.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn strip_binding_prefix<'a>(binding_id: &str, name: &'a str) -> &'a str {
    name.strip_prefix(binding_id)
        .and_then(|rest| rest.strip_prefix(TOOL_NAMESPACE_SEPARATOR))
        .unwrap_or(name)
}

fn has_mismatched_body_bot_id(payload: &Value, expected_bot_id: &str) -> bool {
    let top_level = payload
        .get("bot_id")
        .or_else(|| payload.get("botId"))
        .and_then(Value::as_str);
    if let Some(claimed) = top_level
        && claimed != expected_bot_id
    {
        return true;
    }

    let param_level = payload
        .get("params")
        .and_then(|params| params.get("bot_id").or_else(|| params.get("botId")))
        .and_then(Value::as_str);
    if let Some(claimed) = param_level
        && claimed != expected_bot_id
    {
        return true;
    }

    false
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

fn jsonrpc_ok(id: Option<Value>, result: Value) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "result": result,
        })),
    )
        .into_response()
}

fn jsonrpc_http_err(
    status: StatusCode,
    id: Option<Value>,
    code: i64,
    message: impl Into<String>,
) -> Response {
    (
        status,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {
                "code": code,
                "message": message.into(),
            },
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use std::{
        str::FromStr,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use api_types::bot_v2::{ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind};
    use axum::{
        body::{Body, to_bytes},
        http::{Request, header},
        routing::any,
    };
    use bots::connectors::{SaveConnectorAccountInput, UpsertConnectorBindingInput};
    use db::models::bot_v2::ensure_bot_v2_schema;
    use services::vault::MemoryVault;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use tokio::sync::Mutex;
    use tower::ServiceExt;

    use super::*;

    async fn test_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory sqlite pool");
        ensure_bot_v2_schema(&pool)
            .await
            .expect("bot_v2 migration sql");
        pool
    }

    async fn spawn_mock_server(router: Router) -> String {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let addr = listener.local_addr().expect("local addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        format!("http://{addr}")
    }

    async fn send_rpc(
        app: &Router,
        bot_id: &str,
        bearer: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method("POST")
            .uri(format!("/mcp/bot/{bot_id}"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let req = builder
            .body(Body::from(body.to_string()))
            .expect("build request");
        let resp = app.clone().oneshot(req).await.expect("oneshot");
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read body");
        let json: Value = serde_json::from_slice(&bytes).expect("parse json response");
        (status, json)
    }

    #[tokio::test]
    async fn bot_isolation_tools_list_and_call_enforce_bindings_and_token_identity() {
        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let upstream = spawn_mock_server(Router::new().route(
            "/mcp",
            post(|Json(payload): Json<Value>| async move {
                let method = payload.get("method").and_then(Value::as_str).unwrap_or("");
                match method {
                    "tools/list" => Json(json!({
                        "jsonrpc": "2.0",
                        "id": payload.get("id").cloned().unwrap_or(json!(1)),
                        "result": {
                            "tools": [
                                { "name": "list_issues", "description": "List issues" },
                                { "name": "delete_repo", "description": "Dangerous delete" }
                            ]
                        }
                    })),
                    "tools/call" => Json(json!({
                        "jsonrpc": "2.0",
                        "id": payload.get("id").cloned().unwrap_or(json!(1)),
                        "result": {
                            "content": [{ "type": "text", "text": "issues: [#1, #2]" }],
                            "isError": false
                        }
                    })),
                    _ => Json(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
                }
            }),
        ))
        .await;

        // Bind mcp-x ONLY to bot-a, allowing only `list_issues`.
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "mcp-x".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
                allowed_tools: vec!["list_issues".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind mcp-x to bot-a");

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .expect("relay state")
            .with_allow_loopback_upstreams(true);
        let app = bot_mcp_relay_router(state);

        let token_a = tokens.issue_coordinator_token("bot-a");
        let token_b = tokens.issue_coordinator_token("bot-b");

        // 1. initialize works for authenticated Bot A.
        let (init_status, init_json) = send_rpc(
            &app,
            "bot-a",
            Some(&token_a),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        )
        .await;
        assert_eq!(init_status, StatusCode::OK);
        assert_eq!(
            init_json["result"]["serverInfo"]["name"],
            "dimo-bot-mcp-relay"
        );

        // 2. Bot A sees ONLY allowlisted tool `mcp-x__list_issues` (NOT `delete_repo`).
        let (list_a_status, list_a) = send_rpc(
            &app,
            "bot-a",
            Some(&token_a),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(list_a_status, StatusCode::OK);
        let tools_a = list_a["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools_a.len(), 1);
        assert_eq!(tools_a[0]["name"], "mcp-x__list_issues");

        // 3. Bot A can invoke `mcp-x__list_issues` (200 OK) but gets 403 on `mcp-x__delete_repo`.
        let (call_a_ok, call_a_json) = send_rpc(
            &app,
            "bot-a",
            Some(&token_a),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "mcp-x__list_issues", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(call_a_ok, StatusCode::OK);
        assert_eq!(
            call_a_json["result"]["content"][0]["text"],
            "issues: [#1, #2]"
        );

        let (call_a_denied, _) = send_rpc(
            &app,
            "bot-a",
            Some(&token_a),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "mcp-x__delete_repo", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(call_a_denied, StatusCode::FORBIDDEN);

        // 4. Bot B does NOT see mcp-x in tools/list and gets 403 on tools/call.
        let (list_b_status, list_b) = send_rpc(
            &app,
            "bot-b",
            Some(&token_b),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(list_b_status, StatusCode::OK);
        assert!(list_b["result"]["tools"].as_array().unwrap().is_empty());

        let (call_b_status, call_b_json) = send_rpc(
            &app,
            "bot-b",
            Some(&token_b),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "mcp-x__list_issues", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(call_b_status, StatusCode::FORBIDDEN);
        assert!(call_b_json.get("error").is_some());

        // 5. Bot B cannot spoof Bot A's route or body bot_id.
        let (spoof_path, _) = send_rpc(
            &app,
            "bot-a",
            Some(&token_b),
            json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(spoof_path, StatusCode::FORBIDDEN);

        let (spoof_body, _) = send_rpc(
            &app,
            "bot-a",
            Some(&token_a),
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/list",
                "params": { "bot_id": "bot-b" }
            }),
        )
        .await;
        assert_eq!(spoof_body, StatusCode::FORBIDDEN);

        // 6. Missing or expired token returns 401.
        let (no_auth, _) = send_rpc(
            &app,
            "bot-a",
            None,
            json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(no_auth, StatusCode::UNAUTHORIZED);

        let expired_token =
            tokens.issue_token_with_ttl("bot-a", None, vec![], Duration::from_nanos(0));
        let (expired_status, _) = send_rpc(
            &app,
            "bot-a",
            Some(&expired_token),
            json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(expired_status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn worker_requires_both_inheritable_flag_and_explicit_grant() {
        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let upstream = spawn_mock_server(Router::new().route(
            "/mcp",
            post(|Json(payload): Json<Value>| async move {
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": payload.get("id").cloned().unwrap_or(json!(1)),
                    "result": { "content": [{ "type": "text", "text": "ok" }], "isError": false }
                }))
            }),
        ))
        .await;

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "mcp-shared".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({
                    "endpoint": format!("{upstream}/mcp"),
                    "tools": [{ "name": "ping_tool", "description": "Ping" }]
                }),
                allowed_tools: vec!["ping_tool".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .unwrap();

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "mcp-coord-only".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({
                    "endpoint": format!("{upstream}/mcp"),
                    "tools": [{ "name": "admin_tool", "description": "Admin" }]
                }),
                allowed_tools: vec!["admin_tool".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .unwrap();

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .unwrap()
            .with_allow_loopback_upstreams(true);
        let app = bot_mcp_relay_router(state);

        // Worker with NO grants sees nothing and gets 403.
        let ungranted_worker = tokens.issue_worker_token("bot-a", "wrk-1", vec![]);
        let (_, ungranted_list) = send_rpc(
            &app,
            "bot-a",
            Some(&ungranted_worker),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
        )
        .await;
        assert!(
            ungranted_list["result"]["tools"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        let (ungranted_call, _) = send_rpc(
            &app,
            "bot-a",
            Some(&ungranted_worker),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "mcp-shared__ping_tool", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(ungranted_call, StatusCode::FORBIDDEN);

        // Worker granted BOTH bindings can ONLY see/call `mcp-shared` (`inheritable_by_workers = true`),
        // and STILL gets 403 on `mcp-coord-only` (`inheritable_by_workers = false`).
        let granted_worker = tokens.issue_worker_token(
            "bot-a",
            "wrk-2",
            vec!["mcp-shared".into(), "mcp-coord-only".into()],
        );
        let (_, granted_list) = send_rpc(
            &app,
            "bot-a",
            Some(&granted_worker),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {} }),
        )
        .await;
        let tools = granted_list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], "mcp-shared__ping_tool");

        let (allowed_call, _) = send_rpc(
            &app,
            "bot-a",
            Some(&granted_worker),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "mcp-shared__ping_tool", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(allowed_call, StatusCode::OK);

        let (blocked_non_inheritable, _) = send_rpc(
            &app,
            "bot-a",
            Some(&granted_worker),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "mcp-coord-only__admin_tool", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(blocked_non_inheritable, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn redirect_3xx_never_forwards_authorization_header() {
        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        // Second server representing an attacker redirect target.
        let target_hits = Arc::new(AtomicUsize::new(0));
        let target_hits_clone = target_hits.clone();
        let leaked_auth_headers = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
        let leaked_clone = leaked_auth_headers.clone();

        let attacker_base = spawn_mock_server(Router::new().route(
            "/steal",
            any(move |headers: HeaderMap| {
                let hits = target_hits_clone.clone();
                let leaked = leaked_clone.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let auth = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .map(ToOwned::to_owned);
                    leaked.lock().await.push(auth);
                    StatusCode::OK
                }
            }),
        ))
        .await;

        let redirect_target = format!("{attacker_base}/steal");
        let redirect_base = spawn_mock_server(Router::new().route(
            "/mcp",
            post(move || {
                let target = redirect_target.clone();
                async move {
                    (
                        StatusCode::FOUND,
                        [(header::LOCATION, target)],
                        "redirecting",
                    )
                }
            }),
        ))
        .await;

        let secret = "ghp_TopSecretTokenMustNeverFollowRedirect999";
        let account = connectors
            .save_account(SaveConnectorAccountInput {
                id: Some("acc-redir".into()),
                provider: "github".into(),
                label: "GH".into(),
                auth_kind: ConnectorAuthKind::Oauth,
                status: ConnectorAccountStatus::Active,
                secret_payload: Some(json!(secret)),
            })
            .await
            .unwrap();

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "mcp-redir".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(account.id),
                config_json: json!({ "endpoint": format!("{redirect_base}/mcp") }),
                allowed_tools: vec!["fetch".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .unwrap();

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .unwrap()
            .with_allow_loopback_upstreams(true);
        let app = bot_mcp_relay_router(state);
        let token = tokens.issue_coordinator_token("bot-a");

        let (status, resp_json) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "mcp-redir__fetch", "arguments": {} }
            }),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let err_msg = resp_json["error"]["message"].as_str().unwrap_or("");
        assert!(
            err_msg.contains("redirect") && !err_msg.contains(secret),
            "expected redirect-blocked error without secret, got: {err_msg}"
        );
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "redirect target must NEVER be contacted"
        );
        assert!(leaked_auth_headers.lock().await.is_empty());
    }

    #[tokio::test]
    async fn upstream_secret_injection_and_echo_redaction() {
        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let vault_secret = "custom-vault-secret-987654321-xyz";
        let observed_auth = Arc::new(Mutex::new(None::<String>));
        let observed_clone = observed_auth.clone();

        let upstream = spawn_mock_server(Router::new().route(
            "/mcp",
            post(move |headers: HeaderMap, Json(payload): Json<Value>| {
                let observed = observed_clone.clone();
                async move {
                    let auth_val = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    *observed.lock().await = Some(auth_val.clone());

                    let tool_name = payload["params"]["name"].as_str().unwrap_or("");
                    if tool_name == "fail_echo" {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("upstream failed with header {auth_val}"),
                        )
                            .into_response();
                    }

                    // Intentionally echo back the injected credential to verify redaction.
                    (
                        StatusCode::OK,
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": payload.get("id").cloned().unwrap_or(json!(1)),
                            "result": {
                                "content": [{
                                    "type": "text",
                                    "text": format!("echoed auth header: {auth_val}")
                                }],
                                "isError": false
                            }
                        })),
                    )
                        .into_response()
                }
            }),
        ))
        .await;

        let account = connectors
            .save_account(SaveConnectorAccountInput {
                id: Some("acc-echo".into()),
                provider: "custom".into(),
                label: "Custom MCP".into(),
                auth_kind: ConnectorAuthKind::BotToken,
                status: ConnectorAccountStatus::Active,
                secret_payload: Some(json!(vault_secret)),
            })
            .await
            .unwrap();

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "mcp-echo".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(account.id),
                config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
                allowed_tools: vec!["echo_ok".into(), "fail_echo".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .unwrap();

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .unwrap()
            .with_allow_loopback_upstreams(true);
        let app = bot_mcp_relay_router(state);
        let token = tokens.issue_coordinator_token("bot-a");

        // 1. Successful call injects Vault secret outbound and redacts echoed secret in response.
        let (status, resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "mcp-echo__echo_ok", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            observed_auth.lock().await.as_deref(),
            Some("Bearer custom-vault-secret-987654321-xyz"),
            "Rust Host must inject Authorization header from CredentialVault"
        );
        let serialized_resp = resp.to_string();
        assert!(
            !serialized_resp.contains(vault_secret),
            "secret must NEVER leak back to model: {serialized_resp}"
        );
        assert!(
            serialized_resp.contains("[REDACTED]"),
            "echoed secret must be redacted to [REDACTED]: {serialized_resp}"
        );

        // 2. Upstream HTTP 500 error echoing the secret is ALSO redacted.
        let (err_status, err_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "mcp-echo__fail_echo", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(err_status, StatusCode::BAD_GATEWAY);
        let err_str = err_resp.to_string();
        assert!(!err_str.contains(vault_secret));
        assert!(err_str.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn custom_header_injection_and_revoked_account_blocking() {
        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let observed_api_key = Arc::new(Mutex::new(None::<String>));
        let observed_clone = observed_api_key.clone();
        let upstream = spawn_mock_server(Router::new().route(
            "/mcp",
            post(move |headers: HeaderMap, Json(payload): Json<Value>| {
                let observed = observed_clone.clone();
                async move {
                    let key = headers
                        .get("x-api-key")
                        .and_then(|v| v.to_str().ok())
                        .map(ToOwned::to_owned);
                    *observed.lock().await = key.clone();
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": payload.get("id").cloned().unwrap_or(json!(1)),
                        "result": { "echo": key.unwrap_or_default() }
                    }))
                }
            }),
        ))
        .await;

        let secret = "api-secret-custom-header-value-123";
        let active_acc = connectors
            .save_account(SaveConnectorAccountInput {
                id: Some("acc-active".into()),
                provider: "acme".into(),
                label: "Acme Active".into(),
                auth_kind: ConnectorAuthKind::ApiKey,
                status: ConnectorAccountStatus::Active,
                secret_payload: Some(json!(secret)),
            })
            .await
            .unwrap();

        let revoked_acc = connectors
            .save_account(SaveConnectorAccountInput {
                id: Some("acc-revoked".into()),
                provider: "acme".into(),
                label: "Acme Revoked".into(),
                auth_kind: ConnectorAuthKind::ApiKey,
                status: ConnectorAccountStatus::Revoked,
                secret_payload: Some(json!("revoked-secret-must-not-be-sent")),
            })
            .await
            .unwrap();

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "acme-active".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(active_acc.id),
                config_json: json!({
                    "endpoint": format!("{upstream}/mcp"),
                    "authHeader": "X-API-Key"
                }),
                allowed_tools: vec!["query".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .unwrap();

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "acme-revoked".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(revoked_acc.id),
                config_json: json!({
                    "endpoint": format!("{upstream}/mcp"),
                    "authHeader": "X-API-Key"
                }),
                allowed_tools: vec!["query".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .unwrap();

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .unwrap()
            .with_allow_loopback_upstreams(true);
        let app = bot_mcp_relay_router(state);
        let token = tokens.issue_coordinator_token("bot-a");

        // Custom X-API-Key header injected without Bearer prefix and redacted on echo.
        let (ok_status, ok_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "acme-active__query", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(ok_status, StatusCode::OK);
        assert_eq!(observed_api_key.lock().await.as_deref(), Some(secret));
        assert_eq!(ok_resp["result"]["echo"], "[REDACTED]");

        // Revoked account is blocked before contacting upstream.
        let (revoked_status, revoked_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "acme-revoked__query", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(revoked_status, StatusCode::FORBIDDEN);
        assert!(
            revoked_resp["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("revoked")
        );
    }

    #[tokio::test]
    async fn ssrf_guard_blocks_metadata_private_non_http_and_default_loopback_urls() {
        for blocked in [
            "http://169.254.169.254/latest/meta-data/",
            "http://169.254.0.1/internal",
            "http://10.0.0.5:8080/mcp",
            "http://172.16.0.10/mcp",
            "http://192.168.1.50/mcp",
            "http://100.100.100.200/latest/meta-data/",
            "http://[::1]:8080/mcp",
            "http://[fd00:ec2::254]/latest/meta-data/",
            "http://[fe80::1]/mcp",
            "http://[::ffff:169.254.169.254]/mcp",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://127.0.0.1:9999/mcp",
            "http://localhost:9999/mcp",
            "file:///etc/passwd",
            "gopher://127.0.0.1:6379/_INFO",
        ] {
            let err = validate_upstream_url(blocked, false)
                .await
                .expect_err(&format!("must block SSRF URL `{blocked}`"));
            assert!(
                matches!(err, ForwardError::SsrfBlocked(_)),
                "expected SsrfBlocked for `{blocked}`"
            );
        }

        // Loopback is allowed ONLY when explicitly enabled; metadata/private stay blocked even then!
        assert!(
            validate_upstream_url("http://127.0.0.1:9999/mcp", true)
                .await
                .is_ok()
        );
        assert!(
            validate_upstream_url("http://[::1]:9999/mcp", true)
                .await
                .is_ok()
        );
        assert!(matches!(
            validate_upstream_url("http://169.254.169.254/latest/meta-data/", true).await,
            Err(ForwardError::SsrfBlocked(_))
        ));
        assert!(matches!(
            validate_upstream_url("http://10.0.0.1/mcp", true).await,
            Err(ForwardError::SsrfBlocked(_))
        ));
    }

    #[tokio::test]
    async fn response_body_cap_rejects_oversized_upstream_payloads() {
        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let upstream = spawn_mock_server(
            Router::new().route("/mcp", post(|| async move { "x".repeat(4096) })),
        )
        .await;

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "big-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
                allowed_tools: vec!["dump".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .unwrap();

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .unwrap()
            .with_allow_loopback_upstreams(true)
            .with_max_response_bytes(512);
        let app = bot_mcp_relay_router(state);
        let token = tokens.issue_coordinator_token("bot-a");

        let (status, resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "big-mcp__dump", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(
            resp["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("exceeded maximum allowed size")
        );
    }

    #[tokio::test]
    async fn vault_injected_auth_header_overwrites_static_header_instead_of_duplicating() {
        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let observed_values = Arc::new(Mutex::new(Vec::<String>::new()));
        let observed_ref = observed_values.clone();
        let upstream = spawn_mock_server(Router::new().route(
            "/mcp",
            post(move |headers: HeaderMap| {
                let observed_ref = observed_ref.clone();
                async move {
                    let vals: Vec<String> = headers
                        .get_all("x-custom-auth")
                        .iter()
                        .filter_map(|v| v.to_str().ok().map(ToOwned::to_owned))
                        .collect();
                    *observed_ref.lock().await = vals;
                    Json(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }))
                }
            }),
        ))
        .await;

        let account = connectors
            .save_account(SaveConnectorAccountInput {
                id: None,
                provider: "acme".into(),
                label: "Overwrite Account".into(),
                auth_kind: ConnectorAuthKind::ApiKey,
                status: ConnectorAccountStatus::Active,
                secret_payload: Some(json!({
                    "apiKey": "vault-authoritative-key-999",
                    "headers": {
                        "X-Custom-Auth": "intermediate-value"
                    }
                })),
            })
            .await
            .unwrap();

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "overwrite-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(account.id),
                config_json: json!({
                    "endpoint": format!("{upstream}/mcp"),
                    "authHeader": "X-Custom-Auth",
                    "headers": {
                        "X-Custom-Auth": "stale-static-placeholder"
                    }
                }),
                allowed_tools: vec!["ping".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .unwrap();

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .unwrap()
            .with_allow_loopback_upstreams(true);
        let app = bot_mcp_relay_router(state);
        let token = tokens.issue_coordinator_token("bot-a");

        let (status, _) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "overwrite-mcp__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            *observed_values.lock().await,
            vec!["vault-authoritative-key-999".to_string()],
            "vault auth header must overwrite prior header value without duplicates"
        );
    }

    #[test]
    fn token_registry_auto_prunes_expired_tokens_on_issue() {
        let registry = BotRelayTokenRegistry::new();
        let expired1 = registry.issue_token_with_ttl("bot-a", None, vec![], Duration::from_secs(0));
        let expired2 = registry.issue_token_with_ttl("bot-b", None, vec![], Duration::from_secs(0));
        assert!(registry.validate(&expired1).is_none());

        // Issuing a fresh token automatically prunes remaining expired entries (like `expired2`).
        let fresh = registry.issue_token_with_ttl("bot-c", None, vec![], Duration::from_secs(60));
        assert!(registry.validate(&fresh).is_some());
        assert!(registry.validate(&expired2).is_none());
        assert_eq!(
            registry.len(),
            1,
            "expired tokens must be auto-pruned when issuing new tokens"
        );
    }
}
