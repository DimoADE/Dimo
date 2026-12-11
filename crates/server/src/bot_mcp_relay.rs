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
    collections::{BTreeMap, HashMap, HashSet},
    ffi::OsString,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path as FsPath, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex as StdMutex, RwLock},
    time::{Duration, Instant},
};

use api_types::bot_v2::{
    BotConnectorBindingRecord, BotStatus, ConnectorAccountStatus, ConnectorAuthKind,
    ConnectorBindingKind, ConnectorOwnerKind,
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
use db::models::bot_v2::{BotDb, ConnectorAccountDb, GroupMembershipV2Db, GroupSpaceV2Db};
use rand::{RngCore, rngs::OsRng};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};
use services::vault::{CredentialVault, validate_vault_key};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex as AsyncMutex,
};
use utils::secret_scanner::SecretScanner;

use crate::connector_providers::{self, BuiltinConnectorProvider};

const DEFAULT_STDIO_IDLE_TTL: Duration = Duration::from_secs(10 * 60);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(30);
const STDIO_STDERR_TAIL_BYTES: usize = 4096;
const TOOL_NAMESPACE_SEPARATOR: &str = "__";
/// Maximum upstream MCP HTTP/stdio response body size (10 MiB) to guard against memory exhaustion.
pub const MAX_UPSTREAM_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

/// Authenticated session claims bound to a Bot or Worker relay bearer token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRelaySessionClaims {
    pub bot_id: String,
    pub worker_run_id: Option<String>,
    pub worker_connector_grants: Vec<String>,
    /// Optional wall-clock expiration. `None` binds the token to the live Bot/Worker lifecycle
    /// (revoked explicitly on Bot pause/archive/delete or Worker cancel/transfer), preventing
    /// long-lived agent sessions from hitting 401 mid-conversation.
    pub expires_at: Option<Instant>,
}

impl BotRelaySessionClaims {
    /// Returns `true` when this token belongs to a dispatched Bot Worker rather than a Coordinator.
    pub fn is_worker(&self) -> bool {
        self.worker_run_id.is_some()
    }
}

#[derive(Debug, Default)]
struct TokenRegistryState {
    tokens: HashMap<String, BotRelaySessionClaims>,
    /// Stable active Coordinator token per `bot_id`, reused across turns and reconnects
    /// (matching Orca's per-owner `RelayGrants` lifecycle) until explicitly revoked.
    coordinator_by_bot_id: HashMap<String, String>,
    by_worker_run_id: HashMap<String, Vec<String>>,
}

impl TokenRegistryState {
    fn prune_expired_locked(&mut self, now: Instant) -> usize {
        let before = self.tokens.len();
        self.tokens
            .retain(|_, claims| claims.expires_at.is_none_or(|exp| exp > now));
        self.coordinator_by_bot_id
            .retain(|_, tok| self.tokens.contains_key(tok));
        self.by_worker_run_id.retain(|_, list| {
            list.retain(|tok| self.tokens.contains_key(tok));
            !list.is_empty()
        });
        before - self.tokens.len()
    }
}

/// In-memory registry of Bot/Worker bearer tokens for `POST /mcp/bot/{bot_id}`.
#[derive(Debug, Clone)]
pub struct BotRelayTokenRegistry {
    state: Arc<RwLock<TokenRegistryState>>,
    default_ttl: Option<Duration>,
}

impl Default for BotRelayTokenRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl BotRelayTokenRegistry {
    /// Creates a token registry whose Coordinator & Worker tokens are lifetime-bound
    /// (`default_ttl = None`), matching Orca's `RelayGrants` so long-running sessions never
    /// expire mid-turn. Connectors and `bot.status == Active` are checked live on every request.
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(TokenRegistryState::default())),
            default_ttl: None,
        }
    }

    /// Creates a token registry with a custom finite default TTL.
    pub fn with_default_ttl(default_ttl: Duration) -> Self {
        Self {
            state: Arc::new(RwLock::new(TokenRegistryState::default())),
            default_ttl: Some(default_ttl),
        }
    }

    /// Returns the active stable Coordinator token scoped strictly to `bot_id`, reusing any
    /// existing unexpired Coordinator token for that Bot so long-lived agent processes never
    /// churn tokens across turns or reconnects.
    pub fn issue_coordinator_token(&self, bot_id: impl Into<String>) -> String {
        let bot_id = bot_id.into();
        let now = Instant::now();
        if let Ok(guard) = self.state.read()
            && let Some(existing) = guard.coordinator_by_bot_id.get(&bot_id)
            && let Some(claims) = guard.tokens.get(existing)
            && claims.expires_at.is_none_or(|exp| exp > now)
        {
            return existing.clone();
        }
        self.issue_token_internal(bot_id, None, Vec::new(), self.default_ttl, true)
    }

    /// Issues a Worker token scoped strictly to `bot_id`, `worker_run_id`,
    /// and explicit `worker_connector_grants`.
    pub fn issue_worker_token(
        &self,
        bot_id: impl Into<String>,
        worker_run_id: impl Into<String>,
        worker_connector_grants: Vec<String>,
    ) -> String {
        self.issue_token_internal(
            bot_id.into(),
            Some(worker_run_id.into()),
            worker_connector_grants,
            self.default_ttl,
            false,
        )
    }

    /// Issues a session token with an explicit finite TTL, automatically pruning
    /// any previously expired tokens so the registry never grows unboundedly.
    pub fn issue_token_with_ttl(
        &self,
        bot_id: impl Into<String>,
        worker_run_id: Option<String>,
        worker_connector_grants: Vec<String>,
        ttl: Duration,
    ) -> String {
        self.issue_token_internal(
            bot_id.into(),
            worker_run_id,
            worker_connector_grants,
            Some(ttl),
            false,
        )
    }

    fn issue_token_internal(
        &self,
        bot_id: String,
        worker_run_id: Option<String>,
        worker_connector_grants: Vec<String>,
        ttl: Option<Duration>,
        reuse_coordinator_slot: bool,
    ) -> String {
        let now = Instant::now();
        if let Ok(mut guard) = self.state.write() {
            guard.prune_expired_locked(now);
            if reuse_coordinator_slot
                && worker_run_id.is_none()
                && let Some(existing) = guard.coordinator_by_bot_id.get(&bot_id)
                && guard.tokens.contains_key(existing)
            {
                return existing.clone();
            }

            let mut raw = [0u8; 32];
            OsRng.fill_bytes(&mut raw);
            let token = format!("dimo_brt_{}", URL_SAFE_NO_PAD.encode(raw));
            let worker_key = worker_run_id.clone();
            let claims = BotRelaySessionClaims {
                bot_id: bot_id.clone(),
                worker_run_id,
                worker_connector_grants,
                expires_at: ttl.map(|d| now + d),
            };
            guard.tokens.insert(token.clone(), claims);
            if reuse_coordinator_slot && worker_key.is_none() {
                guard.coordinator_by_bot_id.insert(bot_id, token.clone());
            }
            if let Some(worker_id) = worker_key {
                guard
                    .by_worker_run_id
                    .entry(worker_id)
                    .or_default()
                    .push(token.clone());
            }
            return token;
        }

        let mut raw = [0u8; 32];
        OsRng.fill_bytes(&mut raw);
        format!("dimo_brt_{}", URL_SAFE_NO_PAD.encode(raw))
    }

    /// Validates `token` and returns its bound [`BotRelaySessionClaims`] if active and unexpired.
    pub fn validate(&self, token: &str) -> Option<BotRelaySessionClaims> {
        let now = Instant::now();
        let entry = self
            .state
            .read()
            .ok()
            .and_then(|guard| guard.tokens.get(token).cloned())?;
        if entry.expires_at.is_some_and(|exp| exp <= now) {
            self.revoke(token);
            return None;
        }
        Some(entry)
    }

    /// Revokes a previously issued token.
    pub fn revoke(&self, token: &str) -> bool {
        let Ok(mut guard) = self.state.write() else {
            return false;
        };
        let Some(removed) = guard.tokens.remove(token) else {
            return false;
        };
        if guard
            .coordinator_by_bot_id
            .get(&removed.bot_id)
            .is_some_and(|tok| tok == token)
        {
            guard.coordinator_by_bot_id.remove(&removed.bot_id);
        }
        if let Some(worker_id) = removed.worker_run_id {
            let remove_entry = if let Some(list) = guard.by_worker_run_id.get_mut(&worker_id) {
                list.retain(|tok| tok != token);
                list.is_empty()
            } else {
                false
            };
            if remove_entry {
                guard.by_worker_run_id.remove(&worker_id);
            }
        }
        true
    }

    /// Immediately revokes every relay token issued for `worker_run_id` and returns
    /// the number of tokens revoked.
    pub fn revoke_by_worker_run_id(&self, worker_run_id: &str) -> usize {
        let trimmed = worker_run_id.trim();
        if trimmed.is_empty() {
            return 0;
        }
        let Ok(mut guard) = self.state.write() else {
            return 0;
        };
        let Some(tokens) = guard.by_worker_run_id.remove(trimmed) else {
            return 0;
        };
        let mut revoked = 0usize;
        for token in tokens {
            if guard.tokens.remove(&token).is_some() {
                revoked += 1;
            }
        }
        revoked
    }

    /// Immediately revokes every relay token (Coordinator and Worker) issued for `bot_id`
    /// and returns the number of tokens revoked.
    pub fn revoke_by_bot_id(&self, bot_id: &str) -> usize {
        let trimmed = bot_id.trim();
        if trimmed.is_empty() {
            return 0;
        }
        let Ok(mut guard) = self.state.write() else {
            return 0;
        };
        let state = &mut *guard;
        let before = state.tokens.len();
        state.tokens.retain(|_, claims| claims.bot_id != trimmed);
        state.coordinator_by_bot_id.remove(trimmed);
        let removed = before - state.tokens.len();
        if removed > 0 {
            state.by_worker_run_id.retain(|_, list| {
                list.retain(|tok| state.tokens.contains_key(tok));
                !list.is_empty()
            });
        }
        removed
    }

    /// Removes all expired tokens and returns the number pruned.
    pub fn prune_expired(&self) -> usize {
        let now = Instant::now();
        let Ok(mut guard) = self.state.write() else {
            return 0;
        };
        guard.prune_expired_locked(now)
    }

    /// Returns the number of currently stored tokens (for diagnostics/tests).
    #[cfg(test)]
    fn len(&self) -> usize {
        self.state
            .read()
            .map(|guard| guard.tokens.len())
            .unwrap_or(0)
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
    stdio_pool: Arc<StdioMcpPool>,
    shared_plugin_mcp: SharedPluginMcpRelayState,
    allow_loopback_upstreams: bool,
    max_response_bytes: usize,
    stdio_timeout: Duration,
    stdio_idle_ttl: Duration,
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
            stdio_pool: Arc::new(StdioMcpPool::default()),
            shared_plugin_mcp: SharedPluginMcpRelayState::new(),
            allow_loopback_upstreams: false,
            max_response_bytes: MAX_UPSTREAM_RESPONSE_BYTES,
            stdio_timeout: UPSTREAM_TIMEOUT,
            stdio_idle_ttl: DEFAULT_STDIO_IDLE_TTL,
        })
    }

    /// Returns the shared stateless plugin HTTP MCP relay registry mounted at
    /// `POST /mcp/plugin/{server_key}`.
    pub fn shared_plugin_mcp(&self) -> &SharedPluginMcpRelayState {
        &self.shared_plugin_mcp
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

    /// Overrides the idle TTL for pooled stdio MCP sessions (defaults to 10 minutes).
    #[cfg(test)]
    pub fn with_stdio_idle_ttl(mut self, ttl: Duration) -> Self {
        self.stdio_idle_ttl = ttl;
        self
    }

    pub fn tokens(&self) -> &Arc<BotRelayTokenRegistry> {
        &self.tokens
    }

    /// Removes and terminates all pooled stdio MCP sessions whose `binding_id` matches
    /// and returns the count evicted.
    pub async fn evict_stdio_sessions_for_binding(&self, binding_id: &str) -> usize {
        let trimmed = binding_id.trim();
        if trimmed.is_empty() {
            return 0;
        }
        let evicted = self.stdio_pool.take_matching(|pool_key, entry| {
            entry.binding_id == trimmed || entry.binding_row_id == trimmed || pool_key == trimmed
        });
        let count = evicted.len();
        for entry in evicted {
            terminate_pooled_stdio_session(&entry);
        }
        count
    }

    /// Removes and terminates all pooled stdio MCP sessions belonging to `bot_id`
    /// and returns the count evicted.
    pub async fn evict_stdio_sessions_for_bot(&self, bot_id: &str) -> usize {
        let trimmed = bot_id.trim();
        if trimmed.is_empty() {
            return 0;
        }
        let bot_prefix = format!("bot:{trimmed}:");
        let evicted = self.stdio_pool.take_matching(|pool_key, entry| {
            entry.bot_id == trimmed
                || (entry.owner_kind == ConnectorOwnerKind::Bot && entry.owner_id == trimmed)
                || entry.associated_bot_ids.contains(trimmed)
                || pool_key.starts_with(&bot_prefix)
        });
        let count = evicted.len();
        for entry in evicted {
            terminate_pooled_stdio_session(&entry);
        }
        count
    }

    /// Removes and terminates all pooled stdio MCP sessions belonging to `group_id`.
    async fn evict_stdio_sessions_for_group(&self, group_id: &str) -> usize {
        let trimmed = group_id.trim();
        if trimmed.is_empty() {
            return 0;
        }
        let group_prefix = format!("group:{trimmed}:");
        let evicted = self.stdio_pool.take_matching(|pool_key, entry| {
            (entry.owner_kind == ConnectorOwnerKind::Group && entry.owner_id == trimmed)
                || pool_key.starts_with(&group_prefix)
        });
        let count = evicted.len();
        for entry in evicted {
            terminate_pooled_stdio_session(&entry);
        }
        count
    }

    /// Removes and terminates all pooled stdio MCP sessions and returns the count evicted.
    pub async fn evict_all_stdio_sessions(&self) -> usize {
        let evicted = self.stdio_pool.take_matching(|_, _| true);
        let count = evicted.len();
        for entry in evicted {
            terminate_pooled_stdio_session(&entry);
        }
        count
    }

    /// Sweeps and terminates all pooled stdio MCP sessions whose idle time has reached
    /// `stdio_idle_ttl`, returning the count evicted.
    pub async fn sweep_idle_stdio_sessions(&self) -> usize {
        let now = Instant::now();
        let ttl = self.stdio_idle_ttl;
        let evicted = self
            .stdio_pool
            .take_matching(|_, entry| now.saturating_duration_since(entry.last_used) >= ttl);
        let count = evicted.len();
        for entry in evicted {
            terminate_pooled_stdio_session(&entry);
        }
        count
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

/// Builds the Axum [`Router`] serving `POST /mcp/bot/{bot_id}` and the shared
/// stateless plugin HTTP MCP endpoint `POST /mcp/plugin/{server_key}`.
pub fn bot_mcp_relay_router(state: BotMcpRelayState) -> Router {
    let shared_plugin_router =
        shared_plugin_mcp_relay_router(state.shared_plugin_mcp.clone());
    Router::new()
        .route("/mcp/bot/{bot_id}", post(handle_bot_mcp_jsonrpc))
        .with_state(state)
        .merge(shared_plugin_router)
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

    // Enforce that the authenticated bot exists and is Active (reject paused/archived/deleted bots).
    match BotDb::get_by_id(&state.pool, &claims.bot_id).await {
        Ok(Some(bot)) if bot.status == BotStatus::Active => {}
        Ok(Some(bot)) => {
            state.evict_stdio_sessions_for_bot(&claims.bot_id).await;
            return jsonrpc_http_err(
                StatusCode::FORBIDDEN,
                id,
                -32003,
                format!(
                    "bot `{}` is `{}` and cannot access the MCP relay",
                    claims.bot_id,
                    bot.status.as_str()
                ),
            );
        }
        Ok(None) => {
            state.evict_stdio_sessions_for_bot(&claims.bot_id).await;
            return jsonrpc_http_err(
                StatusCode::FORBIDDEN,
                id,
                -32003,
                format!(
                    "bot `{}` does not exist or is no longer active",
                    claims.bot_id
                ),
            );
        }
        Err(error) => {
            return jsonrpc_http_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                id,
                -32000,
                format!("failed to verify bot status: {error}"),
            );
        }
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
        let discovered = discover_tools_for_binding(state, &claims.bot_id, &binding).await;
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

    if binding.owner_kind == ConnectorOwnerKind::Group {
        match GroupSpaceV2Db::get_by_id(&state.pool, &binding.owner_id).await {
            Ok(Some(group)) if group.status == BotStatus::Active => {}
            Ok(Some(group)) => {
                state
                    .evict_stdio_sessions_for_group(&binding.owner_id)
                    .await;
                return jsonrpc_http_err(
                    StatusCode::FORBIDDEN,
                    id,
                    -32003,
                    format!(
                        "group `{}` is `{}` and cannot access MCP binding `{}`",
                        binding.owner_id,
                        group.status.as_str(),
                        binding.binding_id
                    ),
                );
            }
            Ok(None) => {
                state
                    .evict_stdio_sessions_for_group(&binding.owner_id)
                    .await;
                return jsonrpc_http_err(
                    StatusCode::FORBIDDEN,
                    id,
                    -32003,
                    format!(
                        "group `{}` does not exist or is no longer active",
                        binding.owner_id
                    ),
                );
            }
            Err(error) => {
                return jsonrpc_http_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    id,
                    -32000,
                    format!("failed to verify group status: {error}"),
                );
            }
        }
    }

    let Some(transport) = resolve_binding_transport(&binding) else {
        return jsonrpc_http_err(
            StatusCode::BAD_GATEWAY,
            id,
            -32004,
            format!(
                "MCP binding `{}` has no configured upstream endpoint or stdio command",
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

    match forward_upstream_jsonrpc(state, &claims.bot_id, &binding, &transport, &upstream_rpc).await
    {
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

fn is_mcp_binding_eligible_for_claims(
    binding: &BotConnectorBindingRecord,
    claims: &BotRelaySessionClaims,
) -> bool {
    binding.connector_kind == ConnectorBindingKind::McpServer
        && binding.enabled
        && (!claims.is_worker()
            || (binding.inheritable_by_workers
                && claims
                    .worker_connector_grants
                    .iter()
                    .any(|grant| grant == &binding.binding_id)))
}

async fn active_group_ids_for_bot(
    pool: &SqlitePool,
    bot_id: &str,
) -> Result<Vec<String>, BotError> {
    let memberships = GroupMembershipV2Db::list_by_bot(pool, bot_id).await?;
    let mut seen = HashSet::with_capacity(memberships.len());
    let mut active_groups = Vec::new();
    for membership in memberships {
        if !seen.insert(membership.group_id.clone()) {
            continue;
        }
        if let Some(group) = GroupSpaceV2Db::get_by_id(pool, &membership.group_id).await?
            && group.status == BotStatus::Active
        {
            active_groups.push(group.id);
        }
    }
    Ok(active_groups)
}

async fn authorized_mcp_bindings(
    state: &BotMcpRelayState,
    claims: &BotRelaySessionClaims,
) -> Result<Vec<BotConnectorBindingRecord>, BotError> {
    let bot_bindings = state
        .connectors
        .list_bindings(ConnectorOwnerKind::Bot, &claims.bot_id)
        .await?;

    let mut claimed_binding_ids = HashSet::new();
    let mut authorized = Vec::new();

    for binding in bot_bindings {
        if binding.owner_kind != ConnectorOwnerKind::Bot
            || binding.owner_id != claims.bot_id
            || binding.connector_kind != ConnectorBindingKind::McpServer
        {
            continue;
        }
        // Bot-level bindings shadow group-level bindings with the same binding_id (even when
        // disabled or non-inheritable) to prevent privilege escalation.
        claimed_binding_ids.insert(binding.binding_id.clone());
        if is_mcp_binding_eligible_for_claims(&binding, claims) {
            authorized.push(binding);
        }
    }

    for group_id in active_group_ids_for_bot(&state.pool, &claims.bot_id).await? {
        let group_bindings = state
            .connectors
            .list_bindings(ConnectorOwnerKind::Group, &group_id)
            .await?;
        for binding in group_bindings {
            if binding.owner_kind != ConnectorOwnerKind::Group
                || binding.owner_id != group_id
                || binding.connector_kind != ConnectorBindingKind::McpServer
                || !binding.enabled
            {
                continue;
            }
            if !claimed_binding_ids.insert(binding.binding_id.clone()) {
                continue;
            }
            if is_mcp_binding_eligible_for_claims(&binding, claims) {
                authorized.push(binding);
            }
        }
    }

    Ok(authorized)
}

async fn discover_tools_for_binding(
    state: &BotMcpRelayState,
    bot_id: &str,
    binding: &BotConnectorBindingRecord,
) -> Vec<Value> {
    if let Some(static_tools) = binding.config_json.get("tools").and_then(Value::as_array) {
        return static_tools.clone();
    }

    if let Some(transport) = resolve_binding_transport(binding) {
        if let BindingTransport::BuiltinProvider(provider) = transport {
            let selected = connector_providers::binding_selected_services(provider, binding);
            return connector_providers::list_tools(provider, &selected);
        }
        let rpc = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {},
        });
        if let Ok(UpstreamOutcome::Result(result)) =
            forward_upstream_jsonrpc(state, bot_id, binding, &transport, &rpc).await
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
        let listed_in_builtin = match resolve_binding_transport(&binding) {
            Some(BindingTransport::BuiltinProvider(provider)) => {
                let selected = connector_providers::binding_selected_services(provider, &binding);
                connector_providers::list_tools(provider, &selected)
                    .iter()
                    .any(|tool| {
                        tool.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|name| name == raw_tool_name)
                    })
            }
            _ => false,
        };
        let listed_in_allowed = binding
            .allowed_tools
            .iter()
            .any(|tool| tool.trim() == raw_tool_name);
        if listed_in_static_tools || listed_in_builtin || listed_in_allowed {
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct StdioServerSpec {
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    static_env: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BindingTransport {
    Http { endpoint: String },
    Stdio(StdioServerSpec),
    BuiltinProvider(BuiltinConnectorProvider),
}

#[derive(Default)]
struct StdioMcpPool {
    sessions: StdMutex<HashMap<String, PooledStdioSession>>,
    spawn_locks: StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

impl StdioMcpPool {
    fn spawn_lock_for(&self, pool_key: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .spawn_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry(pool_key.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn prune_unused_spawn_locks(&self) {
        let mut locks = self
            .spawn_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    }

    fn take_matching<F>(&self, mut predicate: F) -> Vec<PooledStdioSession>
    where
        F: FnMut(&str, &PooledStdioSession) -> bool,
    {
        let removed = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let keys: Vec<String> = sessions
                .iter()
                .filter(|(k, v)| predicate(k, v))
                .map(|(k, _)| k.clone())
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(entry) = sessions.remove(&key) {
                    out.push(entry);
                }
            }
            out
        };
        if !removed.is_empty() {
            self.prune_unused_spawn_locks();
        }
        removed
    }
}

impl Drop for StdioMcpPool {
    fn drop(&mut self) {
        let entries: Vec<PooledStdioSession> = match self.sessions.get_mut() {
            Ok(map) => map.drain().map(|(_, entry)| entry).collect(),
            Err(poisoned) => poisoned
                .into_inner()
                .drain()
                .map(|(_, entry)| entry)
                .collect(),
        };
        for entry in entries {
            terminate_pooled_stdio_session(&entry);
        }
    }
}

struct PooledStdioSession {
    fingerprint: String,
    bot_id: String,
    associated_bot_ids: HashSet<String>,
    owner_kind: ConnectorOwnerKind,
    owner_id: String,
    binding_id: String,
    binding_row_id: String,
    pid: Option<u32>,
    last_used: Instant,
    session: Arc<AsyncMutex<StdioMcpSession>>,
}

struct StdioMcpSession {
    pid: Option<u32>,
    terminated: bool,
    child: Child,
    process_job: Option<utils::process::ProcessTreeJob>,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr_tail: Arc<StdMutex<String>>,
    next_request_id: u64,
}

struct ResolvedVaultSecrets {
    auth_kind: ConnectorAuthKind,
    raw_secret: Option<String>,
    secret_obj: Option<Map<String, Value>>,
    params: HashMap<String, String>,
    extra_headers: Vec<(String, String)>,
    extra_env: BTreeMap<String, String>,
    known_secrets: Vec<String>,
}

impl ResolvedVaultSecrets {
    fn primary_secret(&self) -> Option<&str> {
        if let Some(obj) = &self.secret_obj {
            return primary_secret_from_object(obj);
        }
        self.raw_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn lookup_template_var(&self, raw_key: &str) -> Option<&str> {
        let key = raw_key.trim();
        if key.is_empty() {
            return None;
        }
        if let Some(val) = self.params.get(key) {
            return Some(val.as_str());
        }
        if let Some(stripped) = key
            .strip_prefix("vault.")
            .or_else(|| key.strip_prefix("secret."))
            && let Some(val) = self.params.get(stripped)
        {
            return Some(val.as_str());
        }
        if let Some(stripped) = key.strip_prefix("env.")
            && let Some(val) = self.params.get(stripped)
        {
            return Some(val.as_str());
        }
        if matches!(
            key,
            "token"
                | "accessToken"
                | "access_token"
                | "apiKey"
                | "api_key"
                | "botToken"
                | "bot_token"
                | "secret"
                | "value"
        ) {
            return self.primary_secret();
        }
        None
    }
}

fn primary_secret_from_object(secret_obj: &Map<String, Value>) -> Option<&str> {
    secret_obj
        .get("token")
        .or_else(|| secret_obj.get("accessToken"))
        .or_else(|| secret_obj.get("access_token"))
        .or_else(|| secret_obj.get("apiKey"))
        .or_else(|| secret_obj.get("api_key"))
        .or_else(|| secret_obj.get("botToken"))
        .or_else(|| secret_obj.get("bot_token"))
        .or_else(|| secret_obj.get("secret"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn is_upper_snake_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_uppercase() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
}

fn ingest_secret_object_into_params(
    secret_obj: &Map<String, Value>,
    params: &mut HashMap<String, String>,
) {
    if let Some(env_obj) = secret_obj.get("env").and_then(Value::as_object) {
        for (k, v) in env_obj {
            if let Some(val_str) = v.as_str() {
                params.insert(format!("env.{k}"), val_str.to_string());
                params.entry(k.clone()).or_insert_with(|| val_str.to_string());
            }
        }
    }
    if let Some(headers_obj) = secret_obj.get("headers").and_then(Value::as_object) {
        for (k, v) in headers_obj {
            if let Some(val_str) = v.as_str() {
                params.insert(format!("headers.{k}"), val_str.to_string());
            }
        }
    }
    for (k, v) in secret_obj {
        let Some(val_str) = v.as_str() else {
            continue;
        };
        params.insert(k.clone(), val_str.to_string());
        if let Some(env_key) = k.strip_prefix("env.").map(str::trim).filter(|s| !s.is_empty()) {
            params
                .entry(env_key.to_string())
                .or_insert_with(|| val_str.to_string());
        }
    }
}

async fn read_vault_key_checked(
    state: &BotMcpRelayState,
    vault_key: &str,
) -> Result<Option<String>, ForwardError> {
    if validate_vault_key(vault_key).is_err() {
        return Ok(None);
    }
    if let Some(account) = ConnectorAccountDb::get_by_vault_key(&state.pool, vault_key)
        .await
        .map_err(|err| ForwardError::Transport(format!("failed to read connector account: {err}")))?
        && account.status != ConnectorAccountStatus::Active
    {
        return Err(ForwardError::AccountUnavailable(format!(
            "connector account `{}` is `{}` and cannot be used",
            account.id,
            account.status.as_str()
        )));
    }
    state.vault.get_secret(vault_key).await.map_err(|err| {
        ForwardError::Transport(format!("failed to read Host Vault credential: {err}"))
    })
}

fn route_parameterized_secret(
    target_key: &str,
    value: String,
    params: &mut HashMap<String, String>,
    extra_headers: &mut Vec<(String, String)>,
    extra_env: &mut BTreeMap<String, String>,
) {
    params.insert(target_key.to_string(), value.clone());
    if let Some(header_name) = target_key
        .strip_prefix("headers.")
        .or_else(|| target_key.strip_prefix("header."))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        extra_headers.push((header_name.to_string(), value));
    } else if let Some(env_name) = target_key
        .strip_prefix("env.")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params
            .entry(env_name.to_string())
            .or_insert_with(|| value.clone());
        extra_env.insert(env_name.to_string(), value);
    } else if !target_key.trim().is_empty() {
        extra_env.insert(target_key.trim().to_string(), value);
    }
}

async fn resolve_binding_secrets(
    state: &BotMcpRelayState,
    binding: &BotConnectorBindingRecord,
) -> Result<ResolvedVaultSecrets, ForwardError> {
    let mut auth_kind = ConnectorAuthKind::None;
    let mut raw_secret = None;
    let mut secret_obj = None;
    let mut params = HashMap::new();
    let mut extra_headers = Vec::new();
    let mut extra_env = BTreeMap::new();
    let mut known_secrets = Vec::new();

    if let Some(account_id) = binding
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let account = ConnectorAccountDb::get_by_id(&state.pool, account_id)
            .await
            .map_err(|err| {
                ForwardError::Transport(format!("failed to read connector account: {err}"))
            })?
            .ok_or_else(|| {
                ForwardError::AccountUnavailable(format!(
                    "connector account `{account_id}` not found"
                ))
            })?;

        if account.status != ConnectorAccountStatus::Active {
            return Err(ForwardError::AccountUnavailable(format!(
                "connector account `{account_id}` is `{}` and cannot be used",
                account.status.as_str()
            )));
        }

        auth_kind = account.auth_kind;
        if account.auth_kind == ConnectorAuthKind::Oauth {
            let _ = crate::connector_oauth::resolve_valid_provider_credentials(
                &state.pool,
                &state.vault,
                &state.http_client,
                account_id,
            )
            .await;
        }
        if account.auth_kind != ConnectorAuthKind::None {
            let secret = state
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

            collect_known_secrets_from_raw(&secret, &mut known_secrets);
            if let Ok(Value::Object(parsed_obj)) = serde_json::from_str::<Value>(&secret) {
                ingest_secret_object_into_params(&parsed_obj, &mut params);
                secret_obj = Some(parsed_obj);
            }
            raw_secret = Some(secret);
        }
    }

    // Optional `secret_ref` / `secretRef` in config_json (string vault key or map of target -> source).
    if let Some(secret_ref) = binding
        .config_json
        .get("secret_ref")
        .or_else(|| binding.config_json.get("secretRef"))
    {
        match secret_ref {
            Value::String(vault_key) => {
                if let Some(secret) = read_vault_key_checked(state, vault_key.trim()).await? {
                    collect_known_secrets_from_raw(&secret, &mut known_secrets);
                    if let Ok(Value::Object(parsed_obj)) = serde_json::from_str::<Value>(&secret) {
                        ingest_secret_object_into_params(&parsed_obj, &mut params);
                        for (k, v) in &parsed_obj {
                            if let Some(val_str) = v.as_str()
                                && (k.starts_with("headers.")
                                    || k.starts_with("header.")
                                    || k.starts_with("env."))
                            {
                                route_parameterized_secret(
                                    k,
                                    val_str.to_string(),
                                    &mut params,
                                    &mut extra_headers,
                                    &mut extra_env,
                                );
                            }
                        }
                        if let Some(env_map) = parsed_obj.get("env").and_then(Value::as_object) {
                            for (k, v) in env_map {
                                if let Some(val_str) = v.as_str() {
                                    extra_env.insert(k.clone(), val_str.to_string());
                                }
                            }
                        }
                        if let Some(hdr_map) = parsed_obj.get("headers").and_then(Value::as_object)
                        {
                            for (k, v) in hdr_map {
                                if let Some(val_str) = v.as_str() {
                                    extra_headers.push((k.clone(), val_str.to_string()));
                                }
                            }
                        }
                        if secret_obj.is_none() {
                            secret_obj = Some(parsed_obj);
                        }
                    } else if raw_secret.is_none() {
                        raw_secret = Some(secret);
                    }
                }
            }
            Value::Object(ref_map) => {
                for (target_key, source_val) in ref_map {
                    let Some(source_str) = source_val.as_str().map(str::trim) else {
                        continue;
                    };
                    if source_str.is_empty() {
                        continue;
                    }
                    let resolved = if let Some(val) = params.get(source_str).cloned() {
                        Some(val)
                    } else {
                        read_vault_key_checked(state, source_str).await?
                    };
                    if let Some(secret_val) = resolved {
                        collect_known_secrets_from_raw(&secret_val, &mut known_secrets);
                        route_parameterized_secret(
                            target_key,
                            secret_val,
                            &mut params,
                            &mut extra_headers,
                            &mut extra_env,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    // Optional `secret_keys` / `secretKeys` in config_json (array of keys or object map).
    if let Some(secret_keys) = binding
        .config_json
        .get("secret_keys")
        .or_else(|| binding.config_json.get("secretKeys"))
    {
        match secret_keys {
            Value::Array(items) => {
                let single_item = items.len() == 1;
                for item in items {
                    let Some(key) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let stripped = key
                        .strip_prefix("env.")
                        .or_else(|| key.strip_prefix("headers."))
                        .or_else(|| key.strip_prefix("header."));
                    let resolved = params
                        .get(key)
                        .cloned()
                        .or_else(|| stripped.and_then(|s| params.get(s).cloned()))
                        .or_else(|| {
                            if single_item && secret_obj.is_none() {
                                raw_secret.clone()
                            } else {
                                None
                            }
                        });
                    let resolved = match resolved {
                        Some(val) => Some(val),
                        None => read_vault_key_checked(state, key).await?,
                    };
                    if let Some(secret_val) = resolved {
                        collect_known_secrets_from_raw(&secret_val, &mut known_secrets);
                        route_parameterized_secret(
                            key,
                            secret_val,
                            &mut params,
                            &mut extra_headers,
                            &mut extra_env,
                        );
                    }
                }
            }
            Value::Object(key_map) => {
                for (target_key, source_val) in key_map {
                    let Some(source_str) = source_val.as_str().map(str::trim) else {
                        continue;
                    };
                    if source_str.is_empty() {
                        continue;
                    }
                    let resolved = if let Some(val) = params.get(source_str).cloned() {
                        Some(val)
                    } else {
                        read_vault_key_checked(state, source_str).await?
                    };
                    if let Some(secret_val) = resolved {
                        collect_known_secrets_from_raw(&secret_val, &mut known_secrets);
                        route_parameterized_secret(
                            target_key,
                            secret_val,
                            &mut params,
                            &mut extra_headers,
                            &mut extra_env,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    Ok(ResolvedVaultSecrets {
        auth_kind,
        raw_secret,
        secret_obj,
        params,
        extra_headers,
        extra_env,
        known_secrets,
    })
}

fn expand_secret_templates(input: &str, secrets: &ResolvedVaultSecrets) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        let dollar_pos = rest.find("${");
        let brace_pos = rest.find("{{");
        let next = match (dollar_pos, brace_pos) {
            (Some(a), Some(b)) => {
                if a <= b {
                    Some((a, "${", "}"))
                } else {
                    Some((b, "{{", "}}"))
                }
            }
            (Some(a), None) => Some((a, "${", "}")),
            (None, Some(b)) => Some((b, "{{", "}}")),
            (None, None) => None,
        };
        let Some((start, open, close)) = next else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        let after_open = &rest[start + open.len()..];
        let Some(end) = after_open.find(close) else {
            out.push_str(&rest[start..]);
            break;
        };
        let var_name = &after_open[..end];
        if let Some(resolved) = secrets.lookup_template_var(var_name) {
            out.push_str(resolved);
        } else {
            out.push_str(&rest[start..start + open.len() + end + close.len()]);
        }
        rest = &after_open[end + close.len()..];
    }
    out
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
    let secrets = resolve_binding_secrets(state, binding).await?;

    // Static headers from config_json.headers (supporting ${key} / {{key}} Vault template expansion).
    if let Some(static_headers) = binding
        .config_json
        .get("headers")
        .and_then(Value::as_object)
    {
        for (name, val) in static_headers {
            let Some(val_str) = val.as_str() else {
                continue;
            };
            let expanded = expand_secret_templates(val_str, &secrets);
            if let (Ok(header_name), Ok(header_value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(&expanded),
            ) {
                upsert_header(&mut headers, header_name, header_value);
            }
        }
    }

    // Extra parameterized headers resolved from secret_ref / secret_keys.
    for (name, val_str) in &secrets.extra_headers {
        let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|err| {
            ForwardError::Transport(format!("invalid secret header name `{name}`: {err}"))
        })?;
        let header_value = HeaderValue::from_str(val_str).map_err(|err| {
            ForwardError::Transport(format!("invalid secret header value: {err}"))
        })?;
        upsert_header(&mut headers, header_name, header_value);
    }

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

    if let Some(secret_obj) = &secrets.secret_obj {
        inject_structured_secret_headers(
            secret_obj,
            secrets.auth_kind,
            configured_header_name,
            configured_prefix,
            &mut headers,
        )?;
    } else if let Some(raw_secret) = &secrets.raw_secret {
        inject_single_secret_header(
            raw_secret,
            secrets.auth_kind,
            configured_header_name,
            configured_prefix,
            &mut headers,
        )?;
    }

    Ok(PreparedOutboundAuth {
        headers,
        known_secrets: secrets.known_secrets,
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

    for (raw_key, val) in secret_obj {
        if let Some(header_key) = raw_key
            .strip_prefix("headers.")
            .or_else(|| raw_key.strip_prefix("header."))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            && let Some(val_str) = val.as_str()
        {
            let header_name = HeaderName::from_bytes(header_key.as_bytes()).map_err(|err| {
                ForwardError::Transport(format!("invalid secret header name `{header_key}`: {err}"))
            })?;
            let header_value = HeaderValue::from_str(val_str).map_err(|err| {
                ForwardError::Transport(format!("invalid secret header value: {err}"))
            })?;
            upsert_header(headers, header_name, header_value);
        }
    }

    if let Some(secret) = primary_secret_from_object(secret_obj) {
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

fn prepare_stdio_env_and_args(
    binding: &BotConnectorBindingRecord,
    spec: &StdioServerSpec,
    secrets: &ResolvedVaultSecrets,
) -> (Vec<String>, BTreeMap<String, String>) {
    let args: Vec<String> = spec
        .args
        .iter()
        .map(|arg| expand_secret_templates(arg, secrets))
        .collect();

    let mut env = BTreeMap::new();
    for (k, v) in &spec.static_env {
        env.insert(k.clone(), expand_secret_templates(v, secrets));
    }

    if let Some(secret_obj) = &secrets.secret_obj {
        if let Some(nested_env) = secret_obj.get("env").and_then(Value::as_object) {
            for (k, v) in nested_env {
                if let Some(val_str) = v.as_str() {
                    env.insert(k.clone(), val_str.to_string());
                }
            }
        }
        for (raw_key, v) in secret_obj {
            if let Some(env_key) = raw_key
                .strip_prefix("env.")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && let Some(val_str) = v.as_str()
            {
                env.insert(env_key.to_string(), val_str.to_string());
            }
        }
        for (raw_key, v) in secret_obj {
            if is_upper_snake_env_key(raw_key)
                && let Some(val_str) = v.as_str()
            {
                env.entry(raw_key.clone())
                    .or_insert_with(|| val_str.to_string());
            }
        }
    }

    for (k, v) in &secrets.extra_env {
        env.insert(k.clone(), v.clone());
    }

    let configured_env_var = binding
        .config_json
        .get("authEnv")
        .or_else(|| binding.config_json.get("auth_env"))
        .or_else(|| binding.config_json.get("envVar"))
        .or_else(|| binding.config_json.get("env_var"))
        .or_else(|| binding.config_json.get("secretEnv"))
        .or_else(|| binding.config_json.get("secret_env"))
        .and_then(Value::as_str)
        .or_else(|| {
            secrets.secret_obj.as_ref().and_then(|obj| {
                obj.get("envVar")
                    .or_else(|| obj.get("env_var"))
                    .and_then(Value::as_str)
            })
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let (Some(env_var), Some(primary)) = (configured_env_var, secrets.primary_secret()) {
        env.insert(env_var.to_string(), primary.to_string());
    }

    (args, env)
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

fn parse_redacted_jsonrpc_outcome(redacted_body: &str, secret_refs: &[&str]) -> UpstreamOutcome {
    match serde_json::from_str::<Value>(redacted_body) {
        Ok(Value::Object(mut obj)) => {
            if let Some(error) = obj.remove("error") {
                let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32000);
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .map(|msg| SecretScanner::redact_text(msg, secret_refs))
                    .unwrap_or_else(|| "upstream MCP error".to_string());
                UpstreamOutcome::RpcError { code, message }
            } else if let Some(result) = obj.remove("result") {
                UpstreamOutcome::Result(result)
            } else {
                UpstreamOutcome::Result(Value::Object(obj))
            }
        }
        Ok(other) => UpstreamOutcome::Result(other),
        Err(_) => UpstreamOutcome::Result(json!({
            "content": [{ "type": "text", "text": redacted_body }],
            "isError": false,
        })),
    }
}

async fn forward_upstream_jsonrpc(
    state: &BotMcpRelayState,
    bot_id: &str,
    binding: &BotConnectorBindingRecord,
    transport: &BindingTransport,
    rpc_payload: &Value,
) -> Result<UpstreamOutcome, ForwardError> {
    match transport {
        BindingTransport::Http { endpoint } => {
            forward_http_jsonrpc(state, binding, endpoint, rpc_payload).await
        }
        BindingTransport::Stdio(spec) => {
            forward_stdio_jsonrpc(state, bot_id, binding, spec, rpc_payload).await
        }
        BindingTransport::BuiltinProvider(provider) => {
            let method = rpc_payload
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match method {
                "tools/list" => {
                    let selected =
                        connector_providers::binding_selected_services(*provider, binding);
                    let tools = connector_providers::list_tools(*provider, &selected);
                    Ok(UpstreamOutcome::Result(json!({ "tools": tools })))
                }
                "tools/call" => {
                    let params = rpc_payload
                        .get("params")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let tool_name = params
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default();
                    let arguments = params
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    match connector_providers::call_tool(
                        &state.pool,
                        &state.vault,
                        &state.http_client,
                        *provider,
                        binding,
                        tool_name,
                        &arguments,
                    )
                    .await
                    {
                        Ok(result) => Ok(UpstreamOutcome::Result(result)),
                        Err(err) => Ok(UpstreamOutcome::Result(json!({
                            "content": [{ "type": "text", "text": err }],
                            "isError": true,
                        }))),
                    }
                }
                other => Ok(UpstreamOutcome::RpcError {
                    code: -32601,
                    message: format!("builtin provider does not implement method `{other}`"),
                }),
            }
        }
    }
}

async fn forward_http_jsonrpc(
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

    Ok(parse_redacted_jsonrpc_outcome(&redacted_body, &secret_refs))
}

fn resolve_stdio_program(
    command: &str,
    cwd: Option<&str>,
    env: &BTreeMap<String, String>,
) -> String {
    let command_path = FsPath::new(command);
    // Keep existing direct-path behavior intact when `command` already includes a path separator.
    if command_path.components().count() > 1 || command.contains('/') || command.contains('\\') {
        return command.to_string();
    }

    let injected_path = env
        .iter()
        .find(|(key, _)| {
            #[cfg(windows)]
            {
                key.eq_ignore_ascii_case("PATH")
            }
            #[cfg(not(windows))]
            {
                key.as_str() == "PATH"
            }
        })
        .map(|(_, value)| OsString::from(value));
    let effective_path = injected_path.or_else(|| std::env::var_os("PATH"));
    let search_cwd = cwd
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    which::which_in(command, effective_path, &search_cwd)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| command.to_string())
}

fn terminate_stdio_pid(pid: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        utils::parent_watch::terminate_owned_pid(pid);
    }
}

fn terminate_stdio_child_process(pid: Option<u32>, child: &mut Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let effective_pid = child.id().or(pid);
    #[cfg(windows)]
    {
        if let Some(pid) = effective_pid {
            terminate_stdio_pid(pid);
        }
        let _ = child.start_kill();
    }
    #[cfg(not(windows))]
    {
        let _ = child.start_kill();
        if let Some(pid) = effective_pid {
            terminate_stdio_pid(pid);
        }
    }
}

fn terminate_pooled_stdio_session(entry: &PooledStdioSession) {
    if let Ok(mut guard) = entry.session.try_lock() {
        guard.terminate();
    } else if let Some(pid) = entry.pid {
        terminate_stdio_pid(pid);
    }
}

fn compute_stdio_fingerprint(
    command: &str,
    args: &[String],
    cwd: Option<&str>,
    env: &BTreeMap<String, String>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(command.as_bytes());
    hasher.update(b"\0");
    for arg in args {
        hasher.update(arg.as_bytes());
        hasher.update(b"\0");
    }
    hasher.update(b"\x1f");
    if let Some(dir) = cwd {
        hasher.update(dir.as_bytes());
    }
    hasher.update(b"\x1f");
    for (k, v) in env {
        hasher.update(k.as_bytes());
        hasher.update(b"=");
        hasher.update(v.as_bytes());
        hasher.update(b"\0");
    }
    format!("{:x}", hasher.finalize())
}

async fn read_bounded_line(
    reader: &mut BufReader<ChildStdout>,
    max_bytes: usize,
) -> Result<Option<String>, ForwardError> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await.map_err(|err| {
            ForwardError::Transport(format!("failed to read stdio MCP stdout: {err}"))
        })?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            let take_len = newline_pos + 1;
            if buf.len().saturating_add(take_len) > max_bytes {
                return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
            }
            buf.extend_from_slice(&available[..take_len]);
            reader.consume(take_len);
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        let avail_len = available.len();
        if buf.len().saturating_add(avail_len) > max_bytes {
            return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
        }
        buf.extend_from_slice(available);
        reader.consume(avail_len);
    }
}

/// Reads one JSON-RPC message from a stdio MCP child process, supporting both standard
/// newline-delimited JSON and `Content-Length` framed payloads while skipping non-JSON noise.
async fn read_stdio_jsonrpc_message(
    reader: &mut BufReader<ChildStdout>,
    max_bytes: usize,
) -> Result<Option<String>, ForwardError> {
    while let Some(line) = read_bounded_line(reader, max_bytes).await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed
            .get(..15)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("content-length:"))
        {
            let len_str = trimmed[15..].trim();
            let content_len = len_str.parse::<usize>().map_err(|err| {
                ForwardError::Transport(format!("invalid Content-Length header `{len_str}`: {err}"))
            })?;
            if content_len > max_bytes {
                return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
            }
            // Drain remaining header lines until the blank separator line.
            while let Some(hdr_line) = read_bounded_line(reader, max_bytes).await? {
                if hdr_line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0u8; content_len];
            reader.read_exact(&mut body).await.map_err(|err| {
                ForwardError::Transport(format!(
                    "failed to read Content-Length framed stdio MCP payload: {err}"
                ))
            })?;
            return Ok(Some(String::from_utf8_lossy(&body).into_owned()));
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            return Ok(Some(trimmed.to_string()));
        }
    }
    Ok(None)
}

fn jsonrpc_id_matches(msg: &Value, expected_id: u64) -> bool {
    let Some(id) = msg.get("id") else {
        return false;
    };
    if id.as_u64() == Some(expected_id) || id.as_i64() == Some(expected_id as i64) {
        return true;
    }
    id.as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|parsed| parsed == expected_id)
}

impl Drop for StdioMcpSession {
    fn drop(&mut self) {
        self.terminate();
    }
}

impl StdioMcpSession {
    fn is_alive(&mut self) -> bool {
        !self.terminated && matches!(self.child.try_wait(), Ok(None))
    }

    fn terminate(&mut self) {
        if self.terminated {
            return;
        }
        self.terminated = true;
        if let Some(job) = self.process_job.take() {
            let _ = job.terminate();
        }
        terminate_stdio_child_process(self.pid, &mut self.child);
    }

    fn redacted_stderr_suffix(&self, secret_refs: &[&str]) -> String {
        let tail = self
            .stderr_tail
            .lock()
            .map(|guard| guard.trim().to_string())
            .unwrap_or_default();
        if tail.is_empty() {
            String::new()
        } else {
            let redacted = SecretScanner::redact_text(&tail, secret_refs);
            format!(" (stderr: {redacted})")
        }
    }

    async fn write_message(
        &mut self,
        payload: &Value,
        secret_refs: &[&str],
    ) -> Result<(), ForwardError> {
        let serialized = serde_json::to_string(payload).map_err(|err| {
            ForwardError::Transport(format!("failed to serialize stdio MCP request: {err}"))
        })?;
        self.stdin
            .write_all(serialized.as_bytes())
            .await
            .map_err(|err| {
                let redacted_err = SecretScanner::redact_text(&err.to_string(), secret_refs);
                ForwardError::Transport(format!(
                    "failed to write to stdio MCP stdin: {redacted_err}{}",
                    self.redacted_stderr_suffix(secret_refs)
                ))
            })?;
        self.stdin
            .write_all(b"\n")
            .await
            .map_err(|err| {
                let redacted_err = SecretScanner::redact_text(&err.to_string(), secret_refs);
                ForwardError::Transport(format!(
                    "failed to write newline to stdio MCP stdin: {redacted_err}{}",
                    self.redacted_stderr_suffix(secret_refs)
                ))
            })?;
        self.stdin.flush().await.map_err(|err| {
            let redacted_err = SecretScanner::redact_text(&err.to_string(), secret_refs);
            ForwardError::Transport(format!(
                "failed to flush stdio MCP stdin: {redacted_err}{}",
                self.redacted_stderr_suffix(secret_refs)
            ))
        })
    }

    async fn read_response_for_id(
        &mut self,
        expected_id: u64,
        secret_refs: &[&str],
        max_response_bytes: usize,
    ) -> Result<String, ForwardError> {
        loop {
            let raw = match read_stdio_jsonrpc_message(&mut self.stdout, max_response_bytes).await {
                Ok(Some(msg)) => msg,
                Ok(None) => {
                    return Err(ForwardError::Transport(format!(
                        "stdio MCP server closed stdout before responding{}",
                        self.redacted_stderr_suffix(secret_refs)
                    )));
                }
                Err(ForwardError::ResponseTooLarge { limit }) => {
                    return Err(ForwardError::ResponseTooLarge { limit });
                }
                Err(ForwardError::Transport(msg)) => {
                    let redacted = SecretScanner::redact_text(&msg, secret_refs);
                    return Err(ForwardError::Transport(format!(
                        "{redacted}{}",
                        self.redacted_stderr_suffix(secret_refs)
                    )));
                }
                Err(other) => return Err(other),
            };
            let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            if jsonrpc_id_matches(&parsed, expected_id) {
                return Ok(raw);
            }
        }
    }

    async fn spawn(
        command: &str,
        args: &[String],
        cwd: Option<&str>,
        env: &BTreeMap<String, String>,
        secret_refs: &[&str],
        max_response_bytes: usize,
        timeout: Duration,
    ) -> Result<Self, ForwardError> {
        let resolved_program = resolve_stdio_program(command, cwd, env);

        let mut cmd = Command::new(&resolved_program);
        cmd.args(args);
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        cmd.envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let (mut child, process_job) = utils::process::spawn_tokio_in_managed_job(&mut cmd)
            .map_err(|err| {
                let redacted = SecretScanner::redact_text(&err.to_string(), secret_refs);
                ForwardError::Transport(format!("failed to spawn stdio MCP command: {redacted}"))
            })?;

        let pid = child.id();

        let Some(stdin) = child.stdin.take() else {
            let _ = process_job.terminate();
            terminate_stdio_child_process(pid, &mut child);
            return Err(ForwardError::Transport(
                "stdio MCP child stdin pipe unavailable".to_string(),
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = process_job.terminate();
            terminate_stdio_child_process(pid, &mut child);
            return Err(ForwardError::Transport(
                "stdio MCP child stdout pipe unavailable".to_string(),
            ));
        };
        let stderr_tail = Arc::new(StdMutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail_ref = stderr_tail.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    if let Ok(mut guard) = tail_ref.lock() {
                        guard.push_str(&chunk);
                        if guard.len() > STDIO_STDERR_TAIL_BYTES {
                            let mut trim_at = guard.len() - STDIO_STDERR_TAIL_BYTES;
                            while !guard.is_char_boundary(trim_at) && trim_at < guard.len() {
                                trim_at += 1;
                            }
                            guard.drain(..trim_at);
                        }
                    }
                }
            });
        }

        let mut session = Self {
            pid,
            terminated: false,
            child,
            process_job: Some(process_job),
            stdin,
            stdout: BufReader::new(stdout),
            stderr_tail,
            next_request_id: 2,
        };

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {
                    "name": "dimo-bot-mcp-relay",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            },
        });
        let init_notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
        });

        let handshake = async {
            session.write_message(&init_req, secret_refs).await?;
            let raw_init = session
                .read_response_for_id(1, secret_refs, max_response_bytes)
                .await?;
            let redacted_init = SecretScanner::redact_text(&raw_init, secret_refs);
            if let UpstreamOutcome::RpcError { code, message } =
                parse_redacted_jsonrpc_outcome(&redacted_init, secret_refs)
            {
                return Err(ForwardError::Transport(format!(
                    "stdio MCP initialize failed ({code}): {message}"
                )));
            }
            session.write_message(&init_notif, secret_refs).await?;
            Ok(())
        };

        tokio::time::timeout(timeout, handshake)
            .await
            .map_err(|_| {
                ForwardError::Transport(format!(
                    "stdio MCP initialize handshake timed out after {}s{}",
                    timeout.as_secs(),
                    session.redacted_stderr_suffix(secret_refs)
                ))
            })??;

        Ok(session)
    }

    async fn call(
        &mut self,
        rpc_payload: &Value,
        secret_refs: &[&str],
        max_response_bytes: usize,
        timeout: Duration,
    ) -> Result<UpstreamOutcome, ForwardError> {
        let req_id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);

        let mut outbound = rpc_payload.clone();
        if let Some(obj) = outbound.as_object_mut() {
            obj.insert("jsonrpc".to_string(), json!("2.0"));
            obj.insert("id".to_string(), json!(req_id));
        }

        let exchange = async {
            self.write_message(&outbound, secret_refs).await?;
            self.read_response_for_id(req_id, secret_refs, max_response_bytes)
                .await
        };

        let raw_response = tokio::time::timeout(timeout, exchange)
            .await
            .map_err(|_| {
                ForwardError::Transport(format!(
                    "stdio MCP request timed out after {}s{}",
                    timeout.as_secs(),
                    self.redacted_stderr_suffix(secret_refs)
                ))
            })??;

        let redacted = SecretScanner::redact_text(&raw_response, secret_refs);
        Ok(parse_redacted_jsonrpc_outcome(&redacted, secret_refs))
    }
}

fn evict_stdio_session_if_fingerprint(
    state: &BotMcpRelayState,
    pool_key: &str,
    fingerprint: Option<&str>,
) {
    let evicted = state.stdio_pool.take_matching(|key, entry| {
        if key != pool_key {
            return false;
        }
        match fingerprint {
            Some(expected) => entry.fingerprint == expected,
            None => true,
        }
    });
    for entry in evicted {
        terminate_pooled_stdio_session(&entry);
    }
}

fn lookup_pooled_stdio_session(
    state: &BotMcpRelayState,
    pool_key: &str,
    bot_id: &str,
    fingerprint: &str,
) -> Option<Arc<AsyncMutex<StdioMcpSession>>> {
    let now = Instant::now();
    let mut sessions = state
        .stdio_pool
        .sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = sessions.get_mut(pool_key)?;
    if entry.fingerprint != fingerprint {
        return None;
    }
    if now.saturating_duration_since(entry.last_used) >= state.stdio_idle_ttl {
        return None;
    }
    entry.last_used = now;
    entry.associated_bot_ids.insert(bot_id.to_string());
    Some(entry.session.clone())
}

fn touch_pooled_stdio_session(state: &BotMcpRelayState, pool_key: &str, fingerprint: &str) {
    let mut sessions = state
        .stdio_pool
        .sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = sessions.get_mut(pool_key)
        && entry.fingerprint == fingerprint
    {
        entry.last_used = Instant::now();
    }
}

#[allow(clippy::too_many_arguments)]
async fn get_or_spawn_stdio_session(
    state: &BotMcpRelayState,
    pool_key: &str,
    bot_id: &str,
    binding: &BotConnectorBindingRecord,
    spec: &StdioServerSpec,
    effective_args: &[String],
    effective_env: &BTreeMap<String, String>,
    fingerprint: &str,
    secret_refs: &[&str],
) -> Result<Arc<AsyncMutex<StdioMcpSession>>, ForwardError> {
    // 1. Always sweep expired idle sessions on every pool lookup.
    state.sweep_idle_stdio_sessions().await;

    // 2. Fast-path cache hit.
    if let Some(session_arc) = lookup_pooled_stdio_session(state, pool_key, bot_id, fingerprint) {
        let mut guard = session_arc.lock().await;
        if guard.is_alive() {
            drop(guard);
            return Ok(session_arc);
        }
        guard.terminate();
        drop(guard);
        evict_stdio_session_if_fingerprint(state, pool_key, Some(fingerprint));
    }

    // 3. Cold-start path: serialize concurrent cold starts per pool_key with double-checked locking.
    let spawn_lock = state.stdio_pool.spawn_lock_for(pool_key);
    let _spawn_guard = spawn_lock.lock().await;

    if let Some(session_arc) = lookup_pooled_stdio_session(state, pool_key, bot_id, fingerprint) {
        let mut guard = session_arc.lock().await;
        if guard.is_alive() {
            drop(guard);
            return Ok(session_arc);
        }
        guard.terminate();
        drop(guard);
        evict_stdio_session_if_fingerprint(state, pool_key, Some(fingerprint));
    }

    // Terminate any stale or superseded entry for `pool_key` before spawning its replacement.
    evict_stdio_session_if_fingerprint(state, pool_key, None);

    let fresh_session = StdioMcpSession::spawn(
        &spec.command,
        effective_args,
        spec.cwd.as_deref(),
        effective_env,
        secret_refs,
        state.max_response_bytes,
        state.stdio_timeout,
    )
    .await?;

    let pid = fresh_session.pid;
    let session_arc = Arc::new(AsyncMutex::new(fresh_session));
    let mut associated_bot_ids = HashSet::new();
    associated_bot_ids.insert(bot_id.to_string());
    let replaced = {
        let mut sessions = state
            .stdio_pool
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        sessions.insert(
            pool_key.to_string(),
            PooledStdioSession {
                fingerprint: fingerprint.to_string(),
                bot_id: bot_id.to_string(),
                associated_bot_ids,
                owner_kind: binding.owner_kind,
                owner_id: binding.owner_id.clone(),
                binding_id: binding.binding_id.clone(),
                binding_row_id: binding.id.clone(),
                pid,
                last_used: Instant::now(),
                session: session_arc.clone(),
            },
        )
    };
    if let Some(old_entry) = replaced {
        terminate_pooled_stdio_session(&old_entry);
    }

    Ok(session_arc)
}

async fn forward_stdio_jsonrpc(
    state: &BotMcpRelayState,
    bot_id: &str,
    binding: &BotConnectorBindingRecord,
    spec: &StdioServerSpec,
    rpc_payload: &Value,
) -> Result<UpstreamOutcome, ForwardError> {
    let pool_key = format!(
        "{}:{}:{}",
        binding.owner_kind.as_str(),
        binding.owner_id,
        binding.binding_id
    );

    let secrets = match resolve_binding_secrets(state, binding).await {
        Ok(secrets) => secrets,
        Err(err) => {
            // Immediately drop/kill any pooled child process if its account became unavailable/revoked.
            evict_stdio_session_if_fingerprint(state, &pool_key, None);
            return Err(err);
        }
    };
    let secret_refs: Vec<&str> = secrets.known_secrets.iter().map(String::as_str).collect();
    let (effective_args, effective_env) = prepare_stdio_env_and_args(binding, spec, &secrets);
    let fingerprint = compute_stdio_fingerprint(
        &spec.command,
        &effective_args,
        spec.cwd.as_deref(),
        &effective_env,
    );

    // Converge uncredentialed, workspace-independent stateless plugin MCP servers
    // (such as `computer-use.mjs` or `config_json.stateless == true`) onto a single
    // shared fingerprint key while keeping stateful / credentialed per-bot or
    // per-workspace MCP servers strictly isolated.
    let explicit_stateless = binding
        .config_json
        .get("stateless")
        .or_else(|| binding.config_json.get("shared"))
        .and_then(Value::as_bool);
    let candidate_spec = SharedPluginMcpSpec {
        command: spec.command.clone(),
        args: effective_args.clone(),
        cwd: spec.cwd.clone(),
        env: effective_env.clone(),
        stateless: explicit_stateless,
    };
    let pool_key = if binding.account_id.is_none()
        && secrets.known_secrets.is_empty()
        && is_stateless_plugin_mcp_spec(&candidate_spec)
    {
        format!("shared:stateless:{fingerprint}")
    } else {
        pool_key
    };

    let session_arc = get_or_spawn_stdio_session(
        state,
        &pool_key,
        bot_id,
        binding,
        spec,
        &effective_args,
        &effective_env,
        &fingerprint,
        &secret_refs,
    )
    .await?;

    let mut session = session_arc.lock().await;
    match session
        .call(
            rpc_payload,
            &secret_refs,
            state.max_response_bytes,
            state.stdio_timeout,
        )
        .await
    {
        Ok(outcome) => {
            drop(session);
            touch_pooled_stdio_session(state, &pool_key, &fingerprint);
            Ok(outcome)
        }
        Err(err) => {
            session.terminate();
            drop(session);
            evict_stdio_session_if_fingerprint(state, &pool_key, Some(&fingerprint));
            Err(err)
        }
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

fn extract_stdio_spec_from_value(source: &Value) -> Option<StdioServerSpec> {
    let command = source
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();

    let args = source
        .get("args")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let cwd = source
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let static_env = source
        .get("env")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();

    Some(StdioServerSpec {
        command,
        args,
        cwd,
        static_env,
    })
}

fn binding_endpoint(binding: &BotConnectorBindingRecord) -> Option<&str> {
    ["endpoint", "endpointUrl", "endpoint_url", "url"]
        .iter()
        .find_map(|key| {
            binding
                .config_json
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

fn resolve_binding_transport(binding: &BotConnectorBindingRecord) -> Option<BindingTransport> {
    let transport_kind = binding
        .config_json
        .get("transport")
        .or_else(|| binding.config_json.get("type"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());

    let extract_stdio = || {
        extract_stdio_spec_from_value(&binding.config_json).or_else(|| {
            binding
                .config_json
                .get("stdio")
                .and_then(extract_stdio_spec_from_value)
        })
    };

    match transport_kind.as_deref() {
        Some("builtin_provider" | "native_provider" | "builtin") => binding
            .config_json
            .get("provider")
            .and_then(Value::as_str)
            .and_then(BuiltinConnectorProvider::parse)
            .or_else(|| BuiltinConnectorProvider::parse(&binding.binding_id))
            .map(BindingTransport::BuiltinProvider),
        Some("stdio") => extract_stdio().map(BindingTransport::Stdio),
        Some("http" | "https" | "sse" | "streamable-http" | "streamable_http") => {
            binding_endpoint(binding).map(|endpoint| BindingTransport::Http {
                endpoint: endpoint.to_string(),
            })
        }
        _ => {
            if let Some(endpoint) = binding_endpoint(binding) {
                Some(BindingTransport::Http {
                    endpoint: endpoint.to_string(),
                })
            } else {
                extract_stdio().map(BindingTransport::Stdio)
            }
        }
    }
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

// ---------------------------------------------------------------------------
// Shared Stateless Plugin HTTP MCP Relay (`POST /mcp/plugin/{server_key}`)
// ---------------------------------------------------------------------------

/// Specification for a stateless plugin stdio MCP server (such as `computer-use.mjs`)
/// that can be converged behind a single shared loopback HTTP MCP relay endpoint
/// instead of spawning one Node.js subprocess per active agent session or bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedPluginMcpSpec {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    /// Explicit override (`Some(true)` = stateless, `Some(false)` = stateful).
    pub stateless: Option<bool>,
}

const WORKSPACE_BOUND_MCP_ENV_KEYS: &[&str] = &[
    "WORKSPACE_ROOT",
    "WORKSPACE_DIR",
    "PROJECT_ROOT",
    "DIMO_WORKSPACE_ID",
    "DIMO_SESSION_ID",
    "DIMO_BOT_ID",
];

/// Classifies whether `spec` is safe to converge into the shared stateless plugin
/// HTTP MCP relay.
///
/// Strictly preserves stateful per-workspace / per-session MCP servers untouched:
/// - Any spec with `stateless == Some(false)` returns `false`.
/// - Any spec with a non-empty `cwd` returns `false` (workspace-scoped).
/// - Any spec containing workspace/session-scoped environment keys returns `false`.
/// - Explicitly marked `stateless == Some(true)` or known stateless plugin MCP
///   entrypoints (e.g. `computer-use.mjs`) return `true`.
pub fn is_stateless_plugin_mcp_spec(spec: &SharedPluginMcpSpec) -> bool {
    if spec.stateless == Some(false) {
        return false;
    }
    if spec.cwd.as_deref().is_some_and(|dir| !dir.trim().is_empty()) {
        return false;
    }
    if spec.env.keys().any(|k| {
        WORKSPACE_BOUND_MCP_ENV_KEYS
            .iter()
            .any(|bound| k.eq_ignore_ascii_case(bound))
    }) {
        return false;
    }
    if spec.stateless == Some(true) {
        return true;
    }
    spec.args.iter().any(|arg| {
        let normalized = arg.replace('\\', "/").to_ascii_lowercase();
        normalized.ends_with("/computer-use.mjs")
            || normalized == "computer-use.mjs"
            || (normalized.contains("/dist/mcp/") && spec.env.contains_key("DIMO_PLUGIN_MCP_TOKEN"))
    })
}

fn constant_time_token_eq(a: &str, b: &str) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    if a_bytes.len() != b_bytes.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a_bytes.iter().zip(b_bytes.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn generate_per_process_plugin_mcp_token() -> String {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    format!("dimo_pmcp_{}", URL_SAFE_NO_PAD.encode(raw))
}

struct SharedMultiplexedStdioBackend {
    fingerprint: String,
    pid: Option<u32>,
    transport: Arc<utils::jsonrpc_stdio::JsonRpcStdioTransport>,
    init_result: Value,
    child: Arc<AsyncMutex<Option<Child>>>,
    process_job: Arc<StdMutex<Option<utils::process::ProcessTreeJob>>>,
    stderr_tail: Arc<StdMutex<String>>,
    last_used: StdMutex<Instant>,
}

impl Drop for SharedMultiplexedStdioBackend {
    fn drop(&mut self) {
        self.terminate_sync();
    }
}

impl SharedMultiplexedStdioBackend {
    fn is_alive(&self) -> bool {
        self.transport.is_alive()
    }

    fn touch(&self) {
        if let Ok(mut guard) = self.last_used.lock() {
            *guard = Instant::now();
        }
    }

    fn terminate_sync(&self) {
        self.transport.close("shared stateless plugin MCP backend terminated");
        if let Ok(mut guard) = self.process_job.lock()
            && let Some(job) = guard.take()
        {
            let _ = job.terminate();
        }
        if let Ok(mut child_guard) = self.child.try_lock()
            && let Some(mut child) = child_guard.take()
        {
            terminate_stdio_child_process(self.pid, &mut child);
        }
    }

    fn stderr_suffix(&self) -> String {
        let tail = self
            .stderr_tail
            .lock()
            .map(|guard| guard.trim().to_string())
            .unwrap_or_default();
        if tail.is_empty() {
            String::new()
        } else {
            let redacted = SecretScanner::redact_text(&tail, &[]);
            format!(" (stderr: {redacted})")
        }
    }

    async fn spawn(
        spec: &SharedPluginMcpSpec,
        fingerprint: String,
        timeout: Duration,
    ) -> Result<Arc<Self>, ForwardError> {
        let resolved_program = resolve_stdio_program(&spec.command, None, &spec.env);
        let mut cmd = Command::new(&resolved_program);
        cmd.args(&spec.args)
            .envs(&spec.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        utils::process::scrub_host_secret_env_tokio(&mut cmd);

        let (mut child, process_job) =
            utils::process::spawn_tokio_in_managed_job(&mut cmd).map_err(|err| {
                ForwardError::Transport(format!(
                    "failed to spawn shared stateless plugin MCP command: {err}"
                ))
            })?;
        let pid = child.id();

        let Some(stdin) = child.stdin.take() else {
            let _ = process_job.terminate();
            terminate_stdio_child_process(pid, &mut child);
            return Err(ForwardError::Transport(
                "shared stateless plugin MCP stdin pipe unavailable".to_string(),
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = process_job.terminate();
            terminate_stdio_child_process(pid, &mut child);
            return Err(ForwardError::Transport(
                "shared stateless plugin MCP stdout pipe unavailable".to_string(),
            ));
        };

        let stderr_tail = Arc::new(StdMutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail_ref = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    if let Ok(mut guard) = tail_ref.lock() {
                        guard.push_str(&chunk);
                        if guard.len() > STDIO_STDERR_TAIL_BYTES {
                            let mut trim_at = guard.len() - STDIO_STDERR_TAIL_BYTES;
                            while !guard.is_char_boundary(trim_at) && trim_at < guard.len() {
                                trim_at += 1;
                            }
                            guard.drain(..trim_at);
                        }
                    }
                }
            });
        }

        let (transport, mut incoming_rx) = utils::jsonrpc_stdio::JsonRpcStdioTransport::spawn(
            stdout,
            stdin,
            utils::jsonrpc_stdio::JsonRpcStdioConfig::default()
                .with_label(format!("shared-plugin-mcp:{}", spec.command)),
        );
        let child_arc = Arc::new(AsyncMutex::new(Some(child)));
        let job_arc = Arc::new(StdMutex::new(Some(process_job)));

        // Drain incoming notifications/events and clean up child/job on transport close.
        let child_for_drain = Arc::clone(&child_arc);
        let job_for_drain = Arc::clone(&job_arc);
        tokio::spawn(async move {
            while let Some(ev) = incoming_rx.recv().await {
                if matches!(ev, utils::jsonrpc_stdio::JsonRpcIncoming::Closed { .. }) {
                    break;
                }
            }
            if let Ok(mut guard) = job_for_drain.lock()
                && let Some(job) = guard.take()
            {
                let _ = job.terminate();
            }
            if let Some(mut c) = child_for_drain.lock().await.take() {
                let _ = c.kill().await;
            }
        });

        let init_result = transport
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "dimo-shared-plugin-mcp-relay",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                }),
                timeout,
            )
            .await
            .map_err(|err| {
                transport.close(err.to_string());
                ForwardError::Transport(format!(
                    "shared stateless plugin MCP initialize failed: {err}"
                ))
            })?;

        transport
            .notify("notifications/initialized", Value::Null, timeout)
            .await
            .map_err(|err| {
                transport.close(err.to_string());
                ForwardError::Transport(format!(
                    "shared stateless plugin MCP notifications/initialized failed: {err}"
                ))
            })?;

        Ok(Arc::new(Self {
            fingerprint,
            pid,
            transport,
            init_result,
            child: child_arc,
            process_job: job_arc,
            stderr_tail,
            last_used: StdMutex::new(Instant::now()),
        }))
    }
}

struct SharedPluginMcpRelayInner {
    bearer_token: String,
    specs: StdMutex<HashMap<String, (SharedPluginMcpSpec, String)>>,
    backends: StdMutex<HashMap<String, Arc<SharedMultiplexedStdioBackend>>>,
    spawn_locks: StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    spawn_count: std::sync::atomic::AtomicUsize,
    request_timeout: Duration,
}

impl Drop for SharedPluginMcpRelayInner {
    fn drop(&mut self) {
        let backends: Vec<Arc<SharedMultiplexedStdioBackend>> = match self.backends.get_mut() {
            Ok(map) => map.drain().map(|(_, b)| b).collect(),
            Err(poisoned) => poisoned.into_inner().drain().map(|(_, b)| b).collect(),
        };
        for backend in backends {
            backend.terminate_sync();
        }
    }
}

/// Shared loopback HTTP MCP relay for stateless plugin MCP servers
/// (e.g. `computer-use.mjs`).
///
/// Authenticated with a per-process bearer token, multiplexing concurrent
/// agent sessions onto 1 shared backend subprocess per unique stateless server
/// fingerprint via `JsonRpcStdioTransport`.
#[derive(Clone)]
pub struct SharedPluginMcpRelayState {
    inner: Arc<SharedPluginMcpRelayInner>,
}

impl Default for SharedPluginMcpRelayState {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedPluginMcpRelayState {
    pub fn new() -> Self {
        Self::with_timeout(UPSTREAM_TIMEOUT)
    }

    pub fn with_timeout(request_timeout: Duration) -> Self {
        Self {
            inner: Arc::new(SharedPluginMcpRelayInner {
                bearer_token: generate_per_process_plugin_mcp_token(),
                specs: StdMutex::new(HashMap::new()),
                backends: StdMutex::new(HashMap::new()),
                spawn_locks: StdMutex::new(HashMap::new()),
                spawn_count: std::sync::atomic::AtomicUsize::new(0),
                request_timeout,
            }),
        }
    }

    /// Returns the per-process bearer token required on `Authorization: Bearer <token>`.
    pub fn bearer_token(&self) -> &str {
        &self.inner.bearer_token
    }

    /// Registers a stateless plugin MCP server under `server_key`.
    /// Rejects stateful per-workspace MCP specs (`is_stateless_plugin_mcp_spec == false`)
    /// so workspace-bound MCP servers remain strictly isolated.
    pub fn register_stateless_server(
        &self,
        server_key: impl Into<String>,
        spec: SharedPluginMcpSpec,
    ) -> Result<String, &'static str> {
        if !is_stateless_plugin_mcp_spec(&spec) {
            return Err("stateful or workspace-bound MCP server cannot be registered in shared stateless relay");
        }
        let server_key = server_key.into();
        let fingerprint = compute_stdio_fingerprint(&spec.command, &spec.args, None, &spec.env);
        let replaced_fingerprint = {
            let mut specs = self
                .inner
                .specs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let old = specs
                .insert(server_key, (spec, fingerprint.clone()))
                .map(|(_, old_fp)| old_fp);
            old.filter(|old_fp| {
                old_fp != &fingerprint && !specs.values().any(|(_, fp)| fp == old_fp)
            })
        };
        if let Some(old_fp) = replaced_fingerprint {
            self.evict_backend_by_fingerprint(&old_fp);
        }
        Ok(fingerprint)
    }

    /// Unregisters `server_key` and terminates its shared backend process if no
    /// other registered server key references the same backend fingerprint.
    pub fn unregister_stateless_server(&self, server_key: &str) -> bool {
        let (removed, orphaned_fingerprint) = {
            let mut specs = self
                .inner
                .specs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some((_, fp)) = specs.remove(server_key) else {
                return false;
            };
            let still_referenced = specs.values().any(|(_, other_fp)| other_fp == &fp);
            (true, (!still_referenced).then_some(fp))
        };
        if let Some(fp) = orphaned_fingerprint {
            self.evict_backend_by_fingerprint(&fp);
        }
        removed
    }

    /// Returns `true` if `server_key` is currently registered in this relay.
    pub fn is_registered(&self, server_key: &str) -> bool {
        self.inner
            .specs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(server_key)
    }

    fn evict_backend_by_fingerprint(&self, fingerprint: &str) {
        let removed = {
            let mut backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.remove(fingerprint)
        };
        if let Some(old) = removed {
            old.terminate_sync();
        }
        let mut locks = self
            .inner
            .spawn_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.remove(fingerprint);
    }

    /// Builds a standard Streamable HTTP MCP client config pointing at this relay's
    /// loopback endpoint with per-process bearer token authentication.
    pub fn http_mcp_client_config(&self, base_url: &str, server_key: &str) -> Value {
        let base = base_url.trim_end_matches('/');
        json!({
            "type": "http",
            "url": format!("{base}/mcp/plugin/{server_key}"),
            "headers": {
                "Authorization": format!("Bearer {}", self.inner.bearer_token),
            }
        })
    }

    /// Total number of backend subprocess spawns performed by this relay (for diagnostics/tests).
    pub fn spawn_count(&self) -> usize {
        self.inner
            .spawn_count
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Terminates and evicts all active shared plugin MCP backends.
    pub fn evict_all(&self) -> usize {
        let drained: Vec<Arc<SharedMultiplexedStdioBackend>> = {
            let mut backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.drain().map(|(_, b)| b).collect()
        };
        let count = drained.len();
        for backend in drained {
            backend.terminate_sync();
        }
        count
    }

    fn spawn_lock_for(&self, fingerprint: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .inner
            .spawn_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry(fingerprint.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    async fn get_or_spawn_backend(
        &self,
        server_key: &str,
    ) -> Result<Arc<SharedMultiplexedStdioBackend>, (StatusCode, i64, String)> {
        let (spec, fingerprint) = {
            let specs = self
                .inner
                .specs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            specs.get(server_key).cloned().ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    -32004,
                    format!("shared stateless plugin MCP server `{server_key}` is not registered"),
                )
            })?
        };

        // Fast-path hit without acquiring spawn lock.
        if let Some(existing) = {
            let backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.get(&fingerprint).cloned()
        } && existing.is_alive()
        {
            existing.touch();
            return Ok(existing);
        }

        // Cold-start path: serialize concurrent cold starts per fingerprint.
        let lock = self.spawn_lock_for(&fingerprint);
        let _guard = lock.lock().await;

        if let Some(existing) = {
            let backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.get(&fingerprint).cloned()
        } && existing.is_alive()
        {
            existing.touch();
            return Ok(existing);
        }

        let spawned = SharedMultiplexedStdioBackend::spawn(
            &spec,
            fingerprint.clone(),
            self.inner.request_timeout,
        )
        .await
        .map_err(|err| {
            let detail = match err {
                ForwardError::AccountUnavailable(msg)
                | ForwardError::SsrfBlocked(msg)
                | ForwardError::Transport(msg) => msg,
                ForwardError::RedirectBlocked { status } => {
                    format!("upstream redirect ({status}) blocked")
                }
                ForwardError::ResponseTooLarge { limit } => {
                    format!("upstream response exceeded {limit} bytes")
                }
                ForwardError::UpstreamHttp { status, body } => {
                    format!("upstream returned HTTP {status}: {body}")
                }
            };
            (StatusCode::BAD_GATEWAY, -32004, detail)
        })?;

        self.inner
            .spawn_count
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);

        let replaced = {
            let mut backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.insert(fingerprint, Arc::clone(&spawned))
        };
        if let Some(old) = replaced {
            old.terminate_sync();
        }
        Ok(spawned)
    }

    fn evict_backend_if_same(&self, backend: &Arc<SharedMultiplexedStdioBackend>) {
        let removed = {
            let mut backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if backends
                .get(&backend.fingerprint)
                .is_some_and(|current| Arc::ptr_eq(current, backend))
            {
                backends.remove(&backend.fingerprint)
            } else {
                None
            }
        };
        if let Some(old) = removed {
            old.terminate_sync();
        }
    }
}

/// Builds the Axum [`Router`] serving `POST /mcp/plugin/{server_key}` for
/// shared stateless plugin MCP servers.
pub fn shared_plugin_mcp_relay_router(state: SharedPluginMcpRelayState) -> Router {
    Router::new()
        .route("/mcp/plugin/{server_key}", post(handle_shared_plugin_mcp_jsonrpc))
        .with_state(state)
}

/// Binds an ephemeral loopback listener on `127.0.0.1:0` serving
/// [`shared_plugin_mcp_relay_router`] and returns its base URL.
pub async fn start_shared_plugin_mcp_relay(
    state: SharedPluginMcpRelayState,
) -> Result<String, std::io::Error> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let base_url = format!("http://{addr}");
    let app = shared_plugin_mcp_relay_router(state);
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            tracing::warn!("shared stateless plugin MCP relay stopped: {error}");
        }
    });
    Ok(base_url)
}

/// Process-wide [`SharedPluginMcpRelayState`] singleton used by plugin MCP
/// projection to converge stateless plugin MCP servers behind a single loopback
/// HTTP endpoint instead of per-session Node stdio spawns.
pub fn global_shared_plugin_mcp_relay() -> &'static SharedPluginMcpRelayState {
    static RELAY: std::sync::OnceLock<SharedPluginMcpRelayState> = std::sync::OnceLock::new();
    RELAY.get_or_init(SharedPluginMcpRelayState::new)
}

/// Lazily binds and starts the process-wide shared stateless plugin HTTP MCP
/// relay once on `127.0.0.1:0`, returning its base URL.
pub async fn ensure_global_shared_plugin_mcp_relay_url() -> Result<String, std::io::Error> {
    static BASE_URL: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    BASE_URL
        .get_or_try_init(|| async {
            start_shared_plugin_mcp_relay(global_shared_plugin_mcp_relay().clone()).await
        })
        .await
        .cloned()
}

async fn handle_shared_plugin_mcp_jsonrpc(
    State(state): State<SharedPluginMcpRelayState>,
    Path(server_key): Path<String>,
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
    if !constant_time_token_eq(bearer, state.bearer_token()) {
        return jsonrpc_http_err(
            StatusCode::UNAUTHORIZED,
            id,
            -32001,
            "invalid shared plugin MCP bearer token",
        );
    }

    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    if method == "notifications/initialized" {
        return StatusCode::ACCEPTED.into_response();
    }
    if method == "ping" {
        return jsonrpc_ok(id, json!({}));
    }

    let backend = match state.get_or_spawn_backend(&server_key).await {
        Ok(backend) => backend,
        Err((status, code, msg)) => return jsonrpc_http_err(status, id, code, msg),
    };

    if method == "initialize" {
        backend.touch();
        return jsonrpc_ok(id, backend.init_result.clone());
    }

    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    match backend
        .transport
        .request(method, params, state.inner.request_timeout)
        .await
    {
        Ok(result) => {
            backend.touch();
            let serialized = serde_json::to_string(&result).unwrap_or_default();
            let redacted = SecretScanner::redact_text(&serialized, &[]);
            let parsed = serde_json::from_str::<Value>(&redacted).unwrap_or(result);
            jsonrpc_ok(id, parsed)
        }
        Err(utils::jsonrpc_stdio::JsonRpcStdioError::Rpc { code, message, .. }) => {
            backend.touch();
            let redacted = SecretScanner::redact_text(&message, &[]);
            jsonrpc_http_err(StatusCode::OK, id, code, redacted)
        }
        Err(err) => {
            let detail = format!(
                "shared stateless plugin MCP `{server_key}` failed: {err}{}",
                backend.stderr_suffix()
            );
            state.evict_backend_if_same(&backend);
            let redacted = SecretScanner::redact_text(&detail, &[]);
            jsonrpc_http_err(StatusCode::BAD_GATEWAY, id, -32004, redacted)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        str::FromStr,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use api_types::bot_v2::{
        ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind, GroupGovernanceMode,
        GroupMemberRole,
    };
    use axum::{
        body::{Body, to_bytes},
        http::{Request, header},
        routing::any,
    };
    use bots::connectors::{SaveConnectorAccountInput, UpsertConnectorBindingInput};
    use db::models::bot_v2::{
        NewBotRow, NewGroupSpaceV2Row, UpdateBotRow, UpdateGroupSpaceV2Row,
        UpsertGroupMembershipV2Row, ensure_bot_v2_schema,
    };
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

    async fn seed_test_bot(pool: &SqlitePool, bot_id: &str, status: BotStatus) {
        BotDb::insert(
            pool,
            NewBotRow {
                id: bot_id.to_string(),
                slug: bot_id.to_string(),
                name: format!("Test Bot {bot_id}"),
                home_path: format!("/tmp/bots/{bot_id}"),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status,
            },
        )
        .await
        .expect("seed test bot");
    }

    async fn seed_test_group(pool: &SqlitePool, group_id: &str, status: BotStatus) {
        GroupSpaceV2Db::insert(
            pool,
            NewGroupSpaceV2Row {
                id: group_id.to_string(),
                slug: group_id.to_string(),
                name: format!("Test Group {group_id}"),
                home_path: format!("/tmp/groups/{group_id}"),
                governance_mode: GroupGovernanceMode::LeadCoordinated,
                tag_hue: None,
                status,
            },
        )
        .await
        .expect("seed test group");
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
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
        seed_test_bot(&pool, "bot-b", BotStatus::Active).await;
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
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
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
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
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
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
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
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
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
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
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
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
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

    #[tokio::test]
    async fn stdio_mcp_relay_injects_vault_env_reuses_pool_redacts_output_and_stderr_and_evicts_on_revoke()
    {
        let pool = test_pool().await;
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let demo_token = "dimo_stdio_vault_token_alpha_9911";
        let extra_secret = "dimo_stdio_extra_vault_secret_7733";
        vault
            .set_secret(
                "custom/stdio/extra",
                &json!({ "env.EXTRA_SECRET": extra_secret }).to_string(),
            )
            .await
            .expect("seed extra vault secret");

        let account = connectors
            .save_account(SaveConnectorAccountInput {
                id: None,
                provider: "demo-stdio".into(),
                label: "Demo Stdio MCP".into(),
                auth_kind: ConnectorAuthKind::ApiKey,
                status: ConnectorAccountStatus::Active,
                secret_payload: Some(json!({
                    "env.DEMO_API_TOKEN": demo_token
                })),
            })
            .await
            .expect("save stdio account");

        let node_script = r#"
const rl = require('readline').createInterface({ input: process.stdin, crlfDelay: Infinity });
let initialized = false;
let calls = 0;
function send(msg) { process.stdout.write(JSON.stringify(msg) + '\n'); }
rl.on('line', (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const req = JSON.parse(trimmed);
  if (req.method === 'initialize') {
    send({
      jsonrpc: '2.0',
      id: req.id,
      result: { protocolVersion: '2025-03-26', capabilities: { tools: {} }, serverInfo: { name: 'mock-stdio-mcp', version: '1.0.0' } }
    });
    return;
  }
  if (req.method === 'notifications/initialized') {
    initialized = true;
    return;
  }
  if (!initialized) {
    send({ jsonrpc: '2.0', id: req.id, error: { code: -32002, message: 'not initialized' } });
    return;
  }
  if (req.method === 'tools/list') {
    send({
      jsonrpc: '2.0',
      id: req.id,
      result: {
        tools: [
          { name: 'inspect_env', description: 'Inspect injected secrets' },
          { name: 'fail_loudly', description: 'Fail with secret on stderr' },
          { name: 'blocked_tool', description: 'Not allowlisted' }
        ]
      }
    });
    return;
  }
  if (req.method === 'tools/call') {
    calls += 1;
    const name = req.params && req.params.name;
    if (name === 'inspect_env') {
      const tok = process.env.DEMO_API_TOKEN || '';
      const extra = process.env.EXTRA_SECRET || '';
      const tmpl = process.env.TEMPLATE_HEADER || '';
      const argEcho = process.argv[process.argv.length - 1] || '';
      send({
        jsonrpc: '2.0',
        id: req.id,
        result: {
          pid: process.pid,
          calls,
          tokenMatched: tok === 'dimo_stdio_vault_token_alpha_9911',
          extraMatched: extra === 'dimo_stdio_extra_vault_secret_7733',
          templateMatched: tmpl === 'Token dimo_stdio_vault_token_alpha_9911',
          argMatched: argEcho === 'arg-dimo_stdio_vault_token_alpha_9911',
          leakedEcho: `tok=${tok}; extra=${extra}`
        }
      });
      return;
    }
    if (name === 'fail_loudly') {
      process.stderr.write(`boom with leaked secret ${process.env.DEMO_API_TOKEN}\n`);
      process.exit(1);
    }
  }
});
"#;

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "stdio-demo".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(account.id.clone()),
                config_json: json!({
                    "transport": "stdio",
                    "command": "node",
                    "args": ["-e", node_script, "arg-${env.DEMO_API_TOKEN}"],
                    "env": {
                        "TEMPLATE_HEADER": "Token ${env.DEMO_API_TOKEN}"
                    },
                    "secret_ref": "custom/stdio/extra",
                    "secret_keys": ["env.DEMO_API_TOKEN"]
                }),
                allowed_tools: vec!["inspect_env".into(), "fail_loudly".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind stdio-demo");

        let state = BotMcpRelayState::new(connectors.clone(), pool, vault, tokens.clone())
            .expect("relay state");
        let app = bot_mcp_relay_router(state);
        let token = tokens.issue_coordinator_token("bot-a");

        // 1. tools/list spawns stdio MCP child, performs initialize handshake, and filters allowlist.
        let (list_status, list_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(list_status, StatusCode::OK, "list resp: {list_resp}");
        let listed_names: Vec<&str> = list_resp["result"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(
            listed_names,
            vec!["stdio-demo__inspect_env", "stdio-demo__fail_loudly"]
        );

        // 2. tools/call verifies Vault env + secret_keys + template injection AND redacts echoed secrets.
        let (call1_status, call1_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "stdio-demo__inspect_env", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(call1_status, StatusCode::OK, "call1 resp: {call1_resp}");
        assert_eq!(call1_resp["result"]["tokenMatched"], true);
        assert_eq!(call1_resp["result"]["extraMatched"], true);
        assert_eq!(call1_resp["result"]["templateMatched"], true);
        assert_eq!(call1_resp["result"]["argMatched"], true);
        let leaked_echo = call1_resp["result"]["leakedEcho"]
            .as_str()
            .expect("leakedEcho string");
        assert!(
            !leaked_echo.contains(demo_token) && !leaked_echo.contains(extra_secret),
            "echoed vault secrets MUST be redacted: {leaked_echo}"
        );
        assert!(
            leaked_echo.contains("[REDACTED]"),
            "expected [REDACTED] placeholder in {leaked_echo}"
        );
        let first_pid = call1_resp["result"]["pid"].as_i64().expect("pid");
        assert_eq!(call1_resp["result"]["calls"], 1);

        // 3. Second call reuses the exact same pooled stdio child process.
        let (call2_status, call2_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "stdio-demo__inspect_env", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(call2_status, StatusCode::OK);
        assert_eq!(call2_resp["result"]["pid"].as_i64(), Some(first_pid));
        assert_eq!(call2_resp["result"]["calls"], 2);

        // 4. Child crash with secret on stderr returns 502 and redacts stderr secret.
        let (fail_status, fail_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "stdio-demo__fail_loudly", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(fail_status, StatusCode::BAD_GATEWAY);
        let err_msg = fail_resp["error"]["message"].as_str().unwrap_or("");
        assert!(
            !err_msg.contains(demo_token),
            "stderr secret MUST never leak into error message: {err_msg}"
        );

        // 5. Revoking account blocks calls with 403 and evicts any pooled session.
        connectors
            .save_account(SaveConnectorAccountInput {
                id: Some(account.id),
                provider: "demo-stdio".into(),
                label: "Demo Stdio MCP".into(),
                auth_kind: ConnectorAuthKind::ApiKey,
                status: ConnectorAccountStatus::Revoked,
                secret_payload: None,
            })
            .await
            .expect("revoke stdio account");

        let (revoked_status, revoked_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "stdio-demo__inspect_env", "arguments": {} }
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
    async fn stdio_mcp_relay_supports_content_length_framed_responses() {
        let pool = test_pool().await;
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let framed_script = r#"
const rl = require('readline').createInterface({ input: process.stdin, crlfDelay: Infinity });
function sendFramed(msg) {
  const body = JSON.stringify(msg);
  const len = Buffer.byteLength(body, 'utf8');
  process.stdout.write(`Content-Length: ${len}\r\n\r\n${body}`);
}
rl.on('line', (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const req = JSON.parse(trimmed);
  if (req.method === 'initialize') {
    sendFramed({ jsonrpc: '2.0', id: req.id, result: { protocolVersion: '2025-03-26', capabilities: {} } });
  } else if (req.method === 'tools/list') {
    sendFramed({ jsonrpc: '2.0', id: req.id, result: { tools: [{ name: 'ping', description: 'Framed ping' }] } });
  } else if (req.method === 'tools/call') {
    sendFramed({ jsonrpc: '2.0', id: req.id, result: { pong: true, framed: true } });
  }
});
"#;

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "framed-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({
                    "command": "node",
                    "args": ["-e", framed_script]
                }),
                allowed_tools: vec!["ping".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind framed-mcp");

        let state =
            BotMcpRelayState::new(connectors, pool, vault, tokens.clone()).expect("relay state");
        let app = bot_mcp_relay_router(state);
        let token = tokens.issue_coordinator_token("bot-a");

        let (list_status, list_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(list_status, StatusCode::OK, "list resp: {list_resp}");
        assert_eq!(list_resp["result"]["tools"][0]["name"], "framed-mcp__ping");

        let (call_status, call_resp) = send_rpc(
            &app,
            "bot-a",
            Some(&token),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "framed-mcp__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(call_status, StatusCode::OK, "call resp: {call_resp}");
        assert_eq!(call_resp["result"]["pong"], true);
        assert_eq!(call_resp["result"]["framed"], true);
    }

    #[tokio::test]
    async fn http_parameterized_vault_headers_and_templates_inject_and_redact_cleanly() {
        let pool = test_pool().await;
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let primary_key = "dimo_hdr_primary_secret_111";
        let tenant_secret = "dimo_env_tenant_secret_222";
        let ref_secret = "dimo_vault_ref_secret_333";
        vault
            .set_secret("vault/custom-header-token", ref_secret)
            .await
            .expect("seed ref vault secret");

        let captured = Arc::new(Mutex::new(BTreeMap::<String, String>::new()));
        let captured_ref = captured.clone();
        let upstream = spawn_mock_server(Router::new().route(
            "/mcp",
            post(move |headers: HeaderMap| {
                let captured_ref = captured_ref.clone();
                async move {
                    let mut out = BTreeMap::new();
                    for name in ["x-primary-key", "x-vault-ref", "x-templated", "x-static"] {
                        if let Some(val) = headers.get(name).and_then(|v| v.to_str().ok()) {
                            out.insert(name.to_string(), val.to_string());
                        }
                    }
                    *captured_ref.lock().await = out.clone();
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "echoPrimary": out.get("x-primary-key").cloned().unwrap_or_default(),
                            "echoRef": out.get("x-vault-ref").cloned().unwrap_or_default(),
                            "echoTemplated": out.get("x-templated").cloned().unwrap_or_default(),
                        }
                    }))
                }
            }),
        ))
        .await;

        let account = connectors
            .save_account(SaveConnectorAccountInput {
                id: None,
                provider: "param-http".into(),
                label: "Parameterized HTTP".into(),
                auth_kind: ConnectorAuthKind::ApiKey,
                status: ConnectorAccountStatus::Active,
                secret_payload: Some(json!({
                    "headers.X-Primary-Key": primary_key,
                    "env.TENANT_SECRET": tenant_secret
                })),
            })
            .await
            .expect("save parameterized account");

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "param-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(account.id),
                config_json: json!({
                    "endpoint": format!("{upstream}/mcp"),
                    "headers": {
                        "X-Templated": "Bearer ${env.TENANT_SECRET}",
                        "X-Static": "hello-static"
                    },
                    "secret_keys": {
                        "headers.X-Vault-Ref": "vault/custom-header-token"
                    }
                }),
                allowed_tools: vec!["probe".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind param-mcp");

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .expect("relay state")
            .with_allow_loopback_upstreams(true);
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
                "params": { "name": "param-mcp__probe", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "resp: {resp}");

        let observed = captured.lock().await.clone();
        assert_eq!(
            observed.get("x-primary-key").map(String::as_str),
            Some(primary_key)
        );
        assert_eq!(
            observed.get("x-vault-ref").map(String::as_str),
            Some(ref_secret)
        );
        assert_eq!(
            observed.get("x-templated").map(String::as_str),
            Some(format!("Bearer {tenant_secret}").as_str())
        );
        assert_eq!(
            observed.get("x-static").map(String::as_str),
            Some("hello-static")
        );

        let serialized = resp.to_string();
        assert!(!serialized.contains(primary_key));
        assert!(!serialized.contains(tenant_secret));
        assert!(!serialized.contains(ref_secret));
        assert_eq!(resp["result"]["echoPrimary"], "[REDACTED]");
        assert_eq!(resp["result"]["echoRef"], "[REDACTED]");
        assert_eq!(resp["result"]["echoTemplated"], "Bearer [REDACTED]");
    }

    #[tokio::test]
    async fn group_owned_mcp_bindings_authorize_active_members_and_enforce_worker_and_shadow_rules()
    {
        use api_types::bot_v2::{BotStatus, GroupGovernanceMode, GroupMemberRole};
        use db::models::bot_v2::{
            BotDb, NewBotRow, NewGroupSpaceV2Row, UpsertGroupMembershipV2Row,
        };
        use uuid::Uuid;

        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        for (id, slug) in [("bot-member", "member"), ("bot-outsider", "outsider")] {
            BotDb::insert(
                &pool,
                NewBotRow {
                    id: id.into(),
                    slug: slug.into(),
                    name: format!("Bot {slug}"),
                    home_path: format!("/tmp/bots/{slug}"),
                    default_agent_id: None,
                    default_model: None,
                    avatar_json: None,
                    is_supervisor: false,
                    status: BotStatus::Active,
                },
            )
            .await
            .expect("insert bot");
        }
        for (id, slug, status) in [
            ("grp-active", "active", BotStatus::Active),
            ("grp-archived", "archived", BotStatus::Archived),
        ] {
            GroupSpaceV2Db::insert(
                &pool,
                NewGroupSpaceV2Row {
                    id: id.into(),
                    slug: slug.into(),
                    name: format!("Group {slug}"),
                    home_path: format!("/tmp/groups/{slug}"),
                    governance_mode: GroupGovernanceMode::LeadCoordinated,
                    tag_hue: None,
                    status,
                },
            )
            .await
            .expect("insert group");
            GroupMembershipV2Db::upsert(
                &pool,
                UpsertGroupMembershipV2Row {
                    id: Uuid::new_v4().to_string(),
                    group_id: id.into(),
                    bot_id: "bot-member".into(),
                    role: GroupMemberRole::Member,
                },
            )
            .await
            .expect("add bot-member to group");
        }

        let upstream = spawn_mock_server(Router::new().route(
            "/mcp",
            post(|Json(payload): Json<Value>| async move {
                match payload.get("method").and_then(Value::as_str).unwrap_or("") {
                    "tools/list" => Json(json!({
                        "jsonrpc": "2.0",
                        "id": payload.get("id").cloned().unwrap_or(json!(1)),
                        "result": {
                            "tools": [
                                { "name": "search", "description": "Search" },
                                { "name": "admin", "description": "Admin" }
                            ]
                        }
                    })),
                    "tools/call" => Json(json!({
                        "jsonrpc": "2.0",
                        "id": payload.get("id").cloned().unwrap_or(json!(1)),
                        "result": {
                            "called": payload["params"]["name"]
                        }
                    })),
                    _ => Json(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
                }
            }),
        ))
        .await;

        // Active group binding (inheritable by workers).
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-active".into(),
                binding_id: "grp-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
                allowed_tools: vec!["search".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind grp-mcp");

        // Archived group binding (must never be authorized).
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-archived".into(),
                binding_id: "archived-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
                allowed_tools: vec!["*".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind archived-mcp");

        // Shadowing test: group grants wildcard on `shared-mcp`, bot restricts to `search` only.
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-active".into(),
                binding_id: "shared-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
                allowed_tools: vec!["*".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind group shared-mcp");
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-member".into(),
                binding_id: "shared-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
                allowed_tools: vec!["search".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind bot shared-mcp");

        // Verify DefaultBotConnectorService::list_authorized_mcp_bindings directly as well.
        let mut svc_member_ids: Vec<String> = connectors
            .list_authorized_mcp_bindings("bot-member", false, &[])
            .await
            .expect("list authorized for member")
            .into_iter()
            .map(|b| format!("{}:{}", b.owner_kind.as_str(), b.binding_id))
            .collect();
        svc_member_ids.sort();
        assert_eq!(
            svc_member_ids,
            vec!["bot:shared-mcp".to_string(), "group:grp-mcp".to_string()]
        );
        assert!(
            connectors
                .list_authorized_mcp_bindings("bot-outsider", false, &[])
                .await
                .expect("list authorized for outsider")
                .is_empty()
        );
        let svc_worker_ids: Vec<String> = connectors
            .list_authorized_mcp_bindings("bot-member", true, &["grp-mcp".to_string()])
            .await
            .expect("list authorized for worker")
            .into_iter()
            .map(|b| b.binding_id)
            .collect();
        assert_eq!(svc_worker_ids, vec!["grp-mcp".to_string()]);

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .expect("relay state")
            .with_allow_loopback_upstreams(true);
        let app = bot_mcp_relay_router(state);

        let member_tok = tokens.issue_coordinator_token("bot-member");
        let outsider_tok = tokens.issue_coordinator_token("bot-outsider");
        let worker_granted =
            tokens.issue_worker_token("bot-member", "w-1", vec!["grp-mcp".into()]);
        let worker_ungranted = tokens.issue_worker_token("bot-member", "w-2", vec![]);

        // Active member sees `grp-mcp__search` and shadowed `shared-mcp__search` (NOT `shared-mcp__admin`, NOT `archived-mcp__*`).
        let (list_status, list_resp) = send_rpc(
            &app,
            "bot-member",
            Some(&member_tok),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(list_status, StatusCode::OK);
        let mut member_tools: Vec<String> = list_resp["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str).map(ToOwned::to_owned))
            .collect();
        member_tools.sort();
        assert_eq!(
            member_tools,
            vec!["grp-mcp__search".to_string(), "shared-mcp__search".to_string()]
        );

        // Member can call `grp-mcp__search`, denied on `shared-mcp__admin` (shadowed) and `archived-mcp__search`.
        let (ok_status, ok_resp) = send_rpc(
            &app,
            "bot-member",
            Some(&member_tok),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "grp-mcp__search", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(ok_status, StatusCode::OK);
        assert_eq!(ok_resp["result"]["called"], "search");

        let (shadow_deny, _) = send_rpc(
            &app,
            "bot-member",
            Some(&member_tok),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "shared-mcp__admin", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(shadow_deny, StatusCode::FORBIDDEN);

        let (archived_deny, _) = send_rpc(
            &app,
            "bot-member",
            Some(&member_tok),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "archived-mcp__search", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(archived_deny, StatusCode::FORBIDDEN);

        // Non-member sees zero tools and gets 403 on `grp-mcp__search`.
        let (out_list_status, out_list) = send_rpc(
            &app,
            "bot-outsider",
            Some(&outsider_tok),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(out_list_status, StatusCode::OK);
        assert_eq!(out_list["result"]["tools"].as_array().unwrap().len(), 0);

        let (out_call_status, _) = send_rpc(
            &app,
            "bot-outsider",
            Some(&outsider_tok),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "grp-mcp__search", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(out_call_status, StatusCode::FORBIDDEN);

        // Worker with grant can call inheritable group MCP; worker without grant gets 403.
        let (worker_ok, _) = send_rpc(
            &app,
            "bot-member",
            Some(&worker_granted),
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": { "name": "grp-mcp__search", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(worker_ok, StatusCode::OK);

        let (worker_deny, _) = send_rpc(
            &app,
            "bot-member",
            Some(&worker_ungranted),
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": { "name": "grp-mcp__search", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(worker_deny, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn revoke_by_worker_run_id_immediately_returns_401_on_relay_endpoint() {
        let pool = test_pool().await;
        seed_test_bot(&pool, "bot-rev", BotStatus::Active).await;

        let vault: Arc<dyn CredentialVault> = Arc::new(MemoryVault::new());
        let connectors: Arc<dyn BotConnectorService> =
            Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());
        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .expect("relay state")
            .with_allow_loopback_upstreams(true);
        let app = bot_mcp_relay_router(state);

        let coord_tok = tokens.issue_coordinator_token("bot-rev");
        let worker_a_tok1 = tokens.issue_worker_token("bot-rev", "worker-a", vec![]);
        let worker_a_tok2 = tokens.issue_worker_token("bot-rev", "worker-a", vec![]);
        let worker_b_tok = tokens.issue_worker_token("bot-rev", "worker-b", vec![]);

        // Before revocation, worker-a token is authorized (200 on tools/list).
        let (before_status, _) = send_rpc(
            &app,
            "bot-rev",
            Some(&worker_a_tok1),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(before_status, StatusCode::OK);

        // Revoke all tokens belonging to `worker-a`.
        assert_eq!(tokens.revoke_by_worker_run_id("worker-a"), 2);
        assert_eq!(tokens.revoke_by_worker_run_id("worker-a"), 0);

        // Both tokens for `worker-a` MUST immediately return 401 Unauthorized.
        for (idx, tok) in [worker_a_tok1, worker_a_tok2].into_iter().enumerate() {
            let (status, _) = send_rpc(
                &app,
                "bot-rev",
                Some(&tok),
                json!({ "jsonrpc": "2.0", "id": idx + 2, "method": "tools/list", "params": {} }),
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }

        // Unrelated worker-b and Coordinator tokens remain valid.
        let (worker_b_status, _) = send_rpc(
            &app,
            "bot-rev",
            Some(&worker_b_tok),
            json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(worker_b_status, StatusCode::OK);

        let (coord_status, _) = send_rpc(
            &app,
            "bot-rev",
            Some(&coord_tok),
            json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(coord_status, StatusCode::OK);
    }

    #[test]
    fn binding_endpoint_supports_endpoint_url_aliases() {
        let make_binding = |config_json: Value| BotConnectorBindingRecord {
            id: "bind-1".to_string(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-1".to_string(),
            binding_id: "github".to_string(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json,
            allowed_tools: vec![],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
            created_at: "2026-12-01T00:00:00Z".to_string(),
            updated_at: "2026-12-01T00:00:00Z".to_string(),
        };

        for (key, expected) in [
            ("endpoint", "https://mcp.example/endpoint"),
            ("endpointUrl", "https://mcp.example/camel"),
            ("endpoint_url", "https://mcp.example/snake"),
            ("url", "https://mcp.example/url"),
        ] {
            let binding = make_binding(json!({ key: expected }));
            assert_eq!(binding_endpoint(&binding), Some(expected), "key={key}");
            assert!(matches!(
                resolve_binding_transport(&binding),
                Some(BindingTransport::Http { ref endpoint }) if endpoint == expected
            ));
        }
    }

    const MOCK_STDIO_PING_SCRIPT: &str = r#"
const rl = require('readline').createInterface({ input: process.stdin, crlfDelay: Infinity });
let calls = 0;
function send(msg) { process.stdout.write(JSON.stringify(msg) + '\n'); }
rl.on('line', (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const req = JSON.parse(trimmed);
  if (req.method === 'initialize') {
    send({ jsonrpc: '2.0', id: req.id, result: { protocolVersion: '2025-03-26', capabilities: { tools: {} } } });
  } else if (req.method === 'tools/list') {
    send({ jsonrpc: '2.0', id: req.id, result: { tools: [{ name: 'ping', description: 'Ping' }] } });
  } else if (req.method === 'tools/call') {
    calls += 1;
    send({ jsonrpc: '2.0', id: req.id, result: { pid: process.pid, calls } });
  }
});
"#;

    #[tokio::test]
    async fn stdio_idle_ttl_eviction_and_explicit_evict_helpers_terminate_pooled_sessions() {
        let pool = test_pool().await;
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
        seed_test_bot(&pool, "bot-b", BotStatus::Active).await;

        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        for (owner_id, binding_id) in [
            ("bot-a", "bind-1"),
            ("bot-a", "bind-2"),
            ("bot-b", "bind-3"),
        ] {
            connectors
                .upsert_binding(UpsertConnectorBindingInput {
                    owner_kind: ConnectorOwnerKind::Bot,
                    owner_id: owner_id.into(),
                    binding_id: binding_id.into(),
                    connector_kind: ConnectorBindingKind::McpServer,
                    account_id: None,
                    config_json: json!({
                        "transport": "stdio",
                        "command": "node",
                        "args": ["-e", MOCK_STDIO_PING_SCRIPT]
                    }),
                    allowed_tools: vec!["ping".into()],
                    inheritable_by_workers: false,
                    who_can_ask: None,
                    enabled: true,
                })
                .await
                .expect("bind stdio server");
        }

        let state = BotMcpRelayState::new(connectors, pool, vault, tokens.clone())
            .expect("relay state")
            .with_stdio_idle_ttl(Duration::from_millis(150));
        let app = bot_mcp_relay_router(state.clone());

        let tok_a = tokens.issue_coordinator_token("bot-a");
        let tok_b = tokens.issue_coordinator_token("bot-b");

        // 1. Cold start bind-1, then immediate reuse keeps same PID.
        let (s1, r1) = send_rpc(
            &app,
            "bot-a",
            Some(&tok_a),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "bind-1__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(s1, StatusCode::OK, "r1={r1}");
        let pid_1 = r1["result"]["pid"].as_i64().expect("pid_1");

        let (s2, r2) = send_rpc(
            &app,
            "bot-a",
            Some(&tok_a),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "bind-1__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(s2, StatusCode::OK);
        assert_eq!(r2["result"]["pid"].as_i64(), Some(pid_1));
        assert_eq!(r2["result"]["calls"], 2);

        // 2. Wait past idle TTL, sweep_idle_stdio_sessions evicts bind-1, next call spawns fresh PID.
        tokio::time::sleep(Duration::from_millis(220)).await;
        assert_eq!(state.sweep_idle_stdio_sessions().await, 1);
        assert_eq!(state.sweep_idle_stdio_sessions().await, 0);

        // Use a longer TTL clone for the explicit eviction checks so idle sweep doesn't race.
        let long_state = state.clone().with_stdio_idle_ttl(Duration::from_secs(60));
        let long_app = bot_mcp_relay_router(long_state.clone());

        let (s3, r3) = send_rpc(
            &long_app,
            "bot-a",
            Some(&tok_a),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "bind-1__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(s3, StatusCode::OK);
        let pid_1_fresh = r3["result"]["pid"].as_i64().expect("pid_1_fresh");
        assert_ne!(pid_1_fresh, pid_1, "idle-evicted session must spawn a new PID");

        // Warm bind-2 (bot-a) and bind-3 (bot-b).
        let (s4, r4) = send_rpc(
            &long_app,
            "bot-a",
            Some(&tok_a),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "bind-2__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(s4, StatusCode::OK);
        let pid_2 = r4["result"]["pid"].as_i64().expect("pid_2");

        let (s5, r5) = send_rpc(
            &long_app,
            "bot-b",
            Some(&tok_b),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "bind-3__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(s5, StatusCode::OK);
        let pid_3 = r5["result"]["pid"].as_i64().expect("pid_3");

        // 3. evict_stdio_sessions_for_binding evicts only bind-2.
        assert_eq!(long_state.evict_stdio_sessions_for_binding("bind-2").await, 1);
        assert_eq!(long_state.evict_stdio_sessions_for_binding("bind-2").await, 0);

        let (s6, r6) = send_rpc(
            &long_app,
            "bot-a",
            Some(&tok_a),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "bind-2__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(s6, StatusCode::OK);
        assert_ne!(r6["result"]["pid"].as_i64(), Some(pid_2));

        // 4. evict_stdio_sessions_for_bot("bot-a") evicts bind-1 and bind-2, leaving bot-b intact.
        assert_eq!(long_state.evict_stdio_sessions_for_bot("bot-a").await, 2);
        assert_eq!(long_state.evict_stdio_sessions_for_bot("bot-a").await, 0);

        let (s7, r7) = send_rpc(
            &long_app,
            "bot-b",
            Some(&tok_b),
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": { "name": "bind-3__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(s7, StatusCode::OK);
        assert_eq!(
            r7["result"]["pid"].as_i64(),
            Some(pid_3),
            "evicting bot-a must not disturb bot-b's pooled session"
        );

        // 5. evict_all_stdio_sessions clears the remaining bot-b session.
        assert_eq!(long_state.evict_all_stdio_sessions().await, 1);
        assert_eq!(long_state.evict_all_stdio_sessions().await, 0);
    }

    #[tokio::test]
    async fn stdio_concurrent_cold_start_deduplicates_to_single_child_process() {
        let pool = test_pool().await;
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;

        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let marker_path = std::env::temp_dir().join(format!(
            "dimo_stdio_dedup_{}.log",
            uuid::Uuid::new_v4()
        ));
        let marker_str = marker_path.to_string_lossy().into_owned();

        let slow_init_script = r#"
const fs = require('fs');
const rl = require('readline').createInterface({ input: process.stdin, crlfDelay: Infinity });
fs.appendFileSync(process.env.SPAWN_MARKER_FILE, String(process.pid) + '\n');
let calls = 0;
function send(msg) { process.stdout.write(JSON.stringify(msg) + '\n'); }
rl.on('line', (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const req = JSON.parse(trimmed);
  if (req.method === 'initialize') {
    setTimeout(() => {
      send({ jsonrpc: '2.0', id: req.id, result: { protocolVersion: '2025-03-26', capabilities: { tools: {} } } });
    }, 100);
  } else if (req.method === 'tools/call') {
    calls += 1;
    send({ jsonrpc: '2.0', id: req.id, result: { pid: process.pid, calls } });
  }
});
"#;

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "dedup-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({
                    "transport": "stdio",
                    "command": "node",
                    "args": ["-e", slow_init_script],
                    "env": {
                        "SPAWN_MARKER_FILE": marker_str
                    }
                }),
                allowed_tools: vec!["ping".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind dedup-mcp");

        let state =
            BotMcpRelayState::new(connectors, pool, vault, tokens.clone()).expect("relay state");
        let app = bot_mcp_relay_router(state.clone());
        let tok = tokens.issue_coordinator_token("bot-a");

        let req1 = send_rpc(
            &app,
            "bot-a",
            Some(&tok),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "dedup-mcp__ping", "arguments": {} }
            }),
        );
        let req2 = send_rpc(
            &app,
            "bot-a",
            Some(&tok),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "dedup-mcp__ping", "arguments": {} }
            }),
        );
        let ((s1, r1), (s2, r2)) = tokio::join!(req1, req2);

        assert_eq!(s1, StatusCode::OK, "r1={r1}");
        assert_eq!(s2, StatusCode::OK, "r2={r2}");
        let pid1 = r1["result"]["pid"].as_i64().expect("pid1");
        let pid2 = r2["result"]["pid"].as_i64().expect("pid2");
        assert_eq!(
            pid1, pid2,
            "concurrent cold starts for the same pool_key MUST share one child PID"
        );

        let marker_contents = std::fs::read_to_string(&marker_path).unwrap_or_default();
        let _ = std::fs::remove_file(&marker_path);
        let spawned_pids: Vec<&str> = marker_contents
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(
            spawned_pids.len(),
            1,
            "expected exactly 1 spawned child process, saw: {spawned_pids:?}"
        );

        state.evict_all_stdio_sessions().await;
    }

    #[tokio::test]
    async fn resolve_stdio_program_uses_injected_path_and_executes_command_from_env_path() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dimo_stdio_path_test_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).expect("create temp dir");

        let server_js = temp_dir.join("server.js");
        std::fs::write(&server_js, MOCK_STDIO_PING_SCRIPT).expect("write server.js");

        let cmd_name = "dimo_custom_injected_mcp";
        #[cfg(windows)]
        let shim_path = {
            let p = temp_dir.join(format!("{cmd_name}.cmd"));
            let node_exe = which::which("node")
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| "node".to_string());
            std::fs::write(&p, format!("@\"{node_exe}\" \"%~dp0server.js\"\r\n"))
                .expect("write .cmd shim");
            p
        };
        #[cfg(not(windows))]
        let shim_path = {
            use std::os::unix::fs::PermissionsExt;
            let p = temp_dir.join(cmd_name);
            let node_exe = which::which("node")
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| "node".to_string());
            std::fs::write(&p, format!("#!/bin/sh\nexec \"{node_exe}\" \"$(dirname \"$0\")/server.js\"\n"))
                .expect("write shell shim");
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
                .expect("chmod +x shim");
            p
        };

        let dir_str = temp_dir.to_string_lossy().into_owned();

        // 1. `resolve_stdio_program` prefers injected `PATH`.
        let mut env_upper = BTreeMap::new();
        env_upper.insert("PATH".to_string(), dir_str.clone());
        let resolved_upper = resolve_stdio_program(cmd_name, None, &env_upper);
        assert_eq!(
            FsPath::new(&resolved_upper)
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase()),
            shim_path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase()),
            "resolved={resolved_upper}"
        );

        // 2. On Windows, case-insensitive `Path` key in injected env also works.
        #[cfg(windows)]
        {
            let mut env_mixed = BTreeMap::new();
            env_mixed.insert("Path".to_string(), dir_str.clone());
            let resolved_mixed = resolve_stdio_program(cmd_name, None, &env_mixed);
            assert_eq!(
                FsPath::new(&resolved_mixed)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase()),
                shim_path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase()),
                "resolved_mixed={resolved_mixed}"
            );
        }

        // 3. Direct path containing a path separator is preserved verbatim.
        let direct_cmd = format!("./nested/{cmd_name}");
        assert_eq!(
            resolve_stdio_program(&direct_cmd, None, &env_upper),
            direct_cmd
        );

        // 4. End-to-end relay call spawns `dimo_custom_injected_mcp` using ONLY injected `env.PATH`.
        let pool = test_pool().await;
        seed_test_bot(&pool, "bot-a", BotStatus::Active).await;
        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let system_path = std::env::var("PATH").unwrap_or_default();
        let path_sep = if cfg!(windows) { ";" } else { ":" };
        let combined_path = if system_path.is_empty() {
            dir_str.clone()
        } else {
            format!("{dir_str}{path_sep}{system_path}")
        };

        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "path-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({
                    "transport": "stdio",
                    "command": cmd_name,
                    "args": [],
                    "env": {
                        "PATH": combined_path
                    }
                }),
                allowed_tools: vec!["ping".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind path-mcp");

        let state =
            BotMcpRelayState::new(connectors, pool, vault, tokens.clone()).expect("relay state");
        let app = bot_mcp_relay_router(state.clone());
        let tok = tokens.issue_coordinator_token("bot-a");

        let (status, resp) = send_rpc(
            &app,
            "bot-a",
            Some(&tok),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "path-mcp__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "resp={resp}");
        assert_eq!(resp["result"]["calls"], 1);

        state.evict_all_stdio_sessions().await;
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn active_status_guard_rejects_paused_archived_bots_and_groups_and_revoke_by_bot_id() {
        let pool = test_pool().await;
        seed_test_bot(&pool, "bot-live", BotStatus::Active).await;
        seed_test_bot(&pool, "bot-paused", BotStatus::Paused).await;
        seed_test_bot(&pool, "bot-archived", BotStatus::Archived).await;
        seed_test_bot(&pool, "bot-other", BotStatus::Active).await;
        seed_test_group(&pool, "grp-live", BotStatus::Active).await;

        GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: uuid::Uuid::new_v4().to_string(),
                group_id: "grp-live".into(),
                bot_id: "bot-live".into(),
                role: GroupMemberRole::Member,
            },
        )
        .await
        .expect("add bot-live to grp-live");

        let vault = Arc::new(MemoryVault::new());
        let connectors = Arc::new(DefaultBotConnectorService::new(pool.clone(), vault.clone()));
        let tokens = Arc::new(BotRelayTokenRegistry::new());

        let upstream = spawn_mock_server(Router::new().route(
            "/mcp",
            post(|Json(payload): Json<Value>| async move {
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": payload.get("id").cloned().unwrap_or(json!(1)),
                    "result": { "ok": true }
                }))
            }),
        ))
        .await;

        // Bot-owned stdio binding on bot-live.
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-live".into(),
                binding_id: "live-stdio".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({
                    "transport": "stdio",
                    "command": "node",
                    "args": ["-e", MOCK_STDIO_PING_SCRIPT]
                }),
                allowed_tools: vec!["ping".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind live-stdio");

        // Group-owned HTTP binding on grp-live.
        connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-live".into(),
                binding_id: "grp-http".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": format!("{upstream}/mcp") }),
                allowed_tools: vec!["check".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind grp-http");

        let state = BotMcpRelayState::new(connectors, pool.clone(), vault, tokens.clone())
            .expect("relay state")
            .with_allow_loopback_upstreams(true);
        let app = bot_mcp_relay_router(state.clone());

        let live_tok = tokens.issue_coordinator_token("bot-live");
        let paused_tok = tokens.issue_coordinator_token("bot-paused");
        let archived_tok = tokens.issue_coordinator_token("bot-archived");
        let missing_tok = tokens.issue_coordinator_token("bot-missing");

        // 1. Paused, archived, and missing bots are immediately rejected with 403 even with valid tokens.
        for (bot_id, tok, expected_fragment) in [
            ("bot-paused", &paused_tok, "paused"),
            ("bot-archived", &archived_tok, "archived"),
            ("bot-missing", &missing_tok, "not"),
        ] {
            let (status, body) = send_rpc(
                &app,
                bot_id,
                Some(tok),
                json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "bot_id={bot_id} body={body}");
            let msg = body["error"]["message"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase();
            assert!(
                msg.contains(expected_fragment),
                "expected `{expected_fragment}` in error message for {bot_id}, got: {msg}"
            );
        }

        // 2. Active bot spawns a pooled stdio session and can call both bot + active group bindings.
        let (ok_stdio, _) = send_rpc(
            &app,
            "bot-live",
            Some(&live_tok),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "live-stdio__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(ok_stdio, StatusCode::OK);

        let (ok_grp, _) = send_rpc(
            &app,
            "bot-live",
            Some(&live_tok),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "grp-http__check", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(ok_grp, StatusCode::OK);

        // 3. Transitioning bot-live to Paused rejects its existing token with 403 and evicts its stdio session.
        BotDb::update(
            &pool,
            "bot-live",
            UpdateBotRow {
                status: Some(BotStatus::Paused),
                ..Default::default()
            },
        )
        .await
        .expect("pause bot-live");

        let (paused_now, paused_body) = send_rpc(
            &app,
            "bot-live",
            Some(&live_tok),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "live-stdio__ping", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(paused_now, StatusCode::FORBIDDEN, "body={paused_body}");
        assert_eq!(
            state.evict_stdio_sessions_for_bot("bot-live").await,
            0,
            "403 status guard must have already evicted bot-live's pooled stdio session"
        );

        // 4. Re-activate bot-live, then archive grp-live -> group tool call must return 403.
        BotDb::update(
            &pool,
            "bot-live",
            UpdateBotRow {
                status: Some(BotStatus::Active),
                ..Default::default()
            },
        )
        .await
        .expect("reactivate bot-live");

        GroupSpaceV2Db::update(
            &pool,
            "grp-live",
            UpdateGroupSpaceV2Row {
                status: Some(BotStatus::Archived),
                ..Default::default()
            },
        )
        .await
        .expect("archive grp-live");

        let (archived_grp_status, _) = send_rpc(
            &app,
            "bot-live",
            Some(&live_tok),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "grp-http__check", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(archived_grp_status, StatusCode::FORBIDDEN);

        // 5. BotRelayTokenRegistry::revoke_by_bot_id revokes coordinator + worker tokens for that bot only.
        let live_worker_1 = tokens.issue_worker_token("bot-live", "wrk-live-1", vec![]);
        let live_worker_2 = tokens.issue_worker_token("bot-live", "wrk-live-2", vec![]);
        let other_tok = tokens.issue_coordinator_token("bot-other");

        assert_eq!(tokens.revoke_by_bot_id("bot-live"), 3);
        assert_eq!(tokens.revoke_by_bot_id("bot-live"), 0);
        assert_eq!(tokens.revoke_by_worker_run_id("wrk-live-1"), 0);

        for tok in [&live_tok, &live_worker_1, &live_worker_2] {
            let (status, _) = send_rpc(
                &app,
                "bot-live",
                Some(tok),
                json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list", "params": {} }),
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }

        let (other_status, _) = send_rpc(
            &app,
            "bot-other",
            Some(&other_tok),
            json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": {} }),
        )
        .await;
        assert_eq!(other_status, StatusCode::OK);
    }

    #[tokio::test]
    async fn shared_plugin_http_mcp_relay_serves_multiple_concurrent_sessions_on_single_backend() {
        // Verify stateful per-workspace specs are NEVER classified as stateless.
        let workspace_stateful = SharedPluginMcpSpec {
            command: "node".to_string(),
            args: vec!["dist/mcp/computer-use.mjs".to_string()],
            cwd: Some("/workspace/repo-a".to_string()),
            env: BTreeMap::new(),
            stateless: None,
        };
        assert!(!is_stateless_plugin_mcp_spec(&workspace_stateful));

        let explicit_stateful = SharedPluginMcpSpec {
            command: "node".to_string(),
            args: vec!["dist/mcp/computer-use.mjs".to_string()],
            cwd: None,
            env: BTreeMap::new(),
            stateless: Some(false),
        };
        assert!(!is_stateless_plugin_mcp_spec(&explicit_stateful));

        let env_workspace_bound = SharedPluginMcpSpec {
            command: "node".to_string(),
            args: vec!["dist/mcp/computer-use.mjs".to_string()],
            cwd: None,
            env: BTreeMap::from([("DIMO_WORKSPACE_ID".to_string(), "ws-1".to_string())]),
            stateless: Some(true),
        };
        assert!(!is_stateless_plugin_mcp_spec(&env_workspace_bound));

        let relay = SharedPluginMcpRelayState::with_timeout(Duration::from_secs(10));
        assert!(
            relay
                .register_stateless_server("workspace-mcp", workspace_stateful)
                .is_err(),
            "stateful per-workspace MCP must be rejected from shared stateless relay"
        );

        // Create a mock stateless computer-use.mjs MCP server that reports its own OS PID
        // and supports concurrent async tool calls (delayed + immediate).
        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("computer-use.mjs");
        std::fs::write(
            &script,
            r#"
import { createInterface } from "node:readline";
const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
const send = (obj) => process.stdout.write(`${JSON.stringify(obj)}\n`);
rl.on("line", (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {
    send({
      jsonrpc: "2.0",
      id: msg.id,
      result: {
        protocolVersion: "2025-03-26",
        capabilities: { tools: {} },
        serverInfo: { name: "mock-computer-use", version: "1.0.0", pid: process.pid }
      }
    });
  } else if (msg.method === "tools/list") {
    send({
      jsonrpc: "2.0",
      id: msg.id,
      result: { tools: [{ name: "computer_ping", description: "Ping" }] }
    });
  } else if (msg.method === "tools/call") {
    const args = msg.params?.arguments ?? {};
    const delayMs = Number(args.delayMs ?? 0);
    setTimeout(() => {
      send({
        jsonrpc: "2.0",
        id: msg.id,
        result: {
          content: [{ type: "text", text: JSON.stringify({ pid: process.pid, session: args.session }) }]
        }
      });
    }, delayMs);
  }
});
"#,
        )
        .expect("write mock computer-use.mjs");

        let stateless_spec = SharedPluginMcpSpec {
            command: "node".to_string(),
            args: vec![script.to_string_lossy().into_owned()],
            cwd: None,
            env: BTreeMap::new(),
            stateless: None, // Auto-detected via `computer-use.mjs` entrypoint!
        };
        assert!(is_stateless_plugin_mcp_spec(&stateless_spec));
        relay
            .register_stateless_server("computer-use", stateless_spec)
            .expect("register stateless computer-use server");

        let base_url = start_shared_plugin_mcp_relay(relay.clone())
            .await
            .expect("bind loopback shared plugin MCP relay");
        let client_cfg = relay.http_mcp_client_config(&base_url, "computer-use");
        let endpoint = client_cfg["url"].as_str().expect("relay url").to_string();
        let auth_header = client_cfg["headers"]["Authorization"]
            .as_str()
            .expect("bearer header")
            .to_string();

        let http = crate::http_client::shared_loopback_http_client().clone();

        // 1. Unauthorized and wrong bearer token must be rejected with 401.
        let unauth = http
            .post(&endpoint)
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
            .send()
            .await
            .expect("unauth request");
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let wrong_tok = http
            .post(&endpoint)
            .header(AUTHORIZATION, "Bearer wrong-token")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
            .send()
            .await
            .expect("wrong token request");
        assert_eq!(wrong_tok.status(), StatusCode::UNAUTHORIZED);

        // 2. Four concurrent sessions initialize and invoke tools simultaneously.
        // Session 0 stalls 250ms while sessions 1..3 complete immediately concurrently,
        // and ALL 4 sessions must observe the EXACT SAME single backend OS PID!
        let mut tasks = Vec::new();
        for idx in 0..4usize {
            let http = http.clone();
            let endpoint = endpoint.clone();
            let auth_header = auth_header.clone();
            tasks.push(tokio::spawn(async move {
                let init_resp: Value = http
                    .post(&endpoint)
                    .header(AUTHORIZATION, &auth_header)
                    .json(&json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "initialize",
                        "params": { "protocolVersion": "2025-03-26" }
                    }))
                    .send()
                    .await
                    .expect("init send")
                    .json()
                    .await
                    .expect("init json");
                let init_pid = init_resp["result"]["serverInfo"]["pid"]
                    .as_u64()
                    .expect("backend pid in initialize");

                let delay_ms = if idx == 0 { 250 } else { 0 };
                let call_resp: Value = http
                    .post(&endpoint)
                    .header(AUTHORIZATION, &auth_header)
                    .json(&json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/call",
                        "params": {
                            "name": "computer_ping",
                            "arguments": { "session": format!("s-{idx}"), "delayMs": delay_ms }
                        }
                    }))
                    .send()
                    .await
                    .expect("call send")
                    .json()
                    .await
                    .expect("call json");
                let text = call_resp["result"]["content"][0]["text"]
                    .as_str()
                    .expect("tool call text");
                let parsed: Value = serde_json::from_str(text).expect("parse tool call json");
                let call_pid = parsed["pid"].as_u64().expect("call pid");
                assert_eq!(parsed["session"], json!(format!("s-{idx}")));
                assert_eq!(init_pid, call_pid);
                call_pid
            }));
        }

        let mut observed_pids = HashSet::new();
        for task in tasks {
            observed_pids.insert(task.await.expect("session task join"));
        }
        assert_eq!(
            observed_pids.len(),
            1,
            "all 4 concurrent sessions must share 1 single backend PID, got {observed_pids:?}"
        );
        assert_eq!(
            relay.spawn_count(),
            1,
            "relay must spawn exactly 1 shared backend subprocess across all concurrent sessions"
        );

        let backend_pid = *observed_pids.iter().next().unwrap() as u32;
        assert_eq!(relay.evict_all(), 1);
        for _ in 0..40 {
            if !utils::process::is_pid_alive(backend_pid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            !utils::process::is_pid_alive(backend_pid),
            "evict_all must terminate the shared backend subprocess cleanly"
        );
    }

    #[test]
    fn coordinator_tokens_are_stable_and_lifetime_bound_until_revoked() {
        let registry = BotRelayTokenRegistry::new();

        let tok_1 = registry.issue_coordinator_token("bot-stable");
        let tok_2 = registry.issue_coordinator_token("bot-stable");
        assert_eq!(
            tok_1, tok_2,
            "coordinator token must be reused per active bot across turns"
        );
        assert_eq!(registry.len(), 1);

        let coord_claims = registry
            .validate(&tok_1)
            .expect("coordinator token must validate");
        assert_eq!(coord_claims.expires_at, None);

        let worker_tok = registry.issue_worker_token("bot-stable", "wrk-long", vec![]);
        let worker_claims = registry
            .validate(&worker_tok)
            .expect("worker token must validate");
        assert_eq!(worker_claims.expires_at, None);

        assert_eq!(registry.prune_expired(), 0);
        assert!(registry.validate(&tok_1).is_some());
        assert!(registry.validate(&worker_tok).is_some());

        // Explicit bot revocation invalidates both and causes a fresh token on next issue.
        assert_eq!(registry.revoke_by_bot_id("bot-stable"), 2);
        assert!(registry.validate(&tok_1).is_none());
        assert!(registry.validate(&worker_tok).is_none());

        let tok_after = registry.issue_coordinator_token("bot-stable");
        assert_ne!(tok_1, tok_after);
        assert!(registry.validate(&tok_after).is_some());
    }
}
