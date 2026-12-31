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
    let shared_plugin_router = shared_plugin_mcp_relay_router(state.shared_plugin_mcp.clone());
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

mod auth_secrets;
mod handlers;
mod shared_plugin_relay;
pub(crate) use shared_plugin_relay::PLUGIN_ID_HEADER;
mod stdio_pool;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
use auth_secrets::*;
#[allow(unused_imports)]
use handlers::*;
pub use shared_plugin_relay::{
    SharedPluginMcpRelayState, SharedPluginMcpSpec, ensure_global_shared_plugin_mcp_relay_url,
    global_shared_plugin_mcp_relay, is_stateless_plugin_mcp_spec, shared_plugin_mcp_relay_router,
    start_shared_plugin_mcp_relay,
};
#[allow(unused_imports)]
use stdio_pool::*;
