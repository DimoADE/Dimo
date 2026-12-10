//! Local OAuth 2.0 loopback flow, direct token verification, and automatic token refresh
//! for built-in guided Bot connectors (`google`, `slack`, `linear`, `github`).
//!
//! All credentials (`client_secret`, `access_token`, `refresh_token`, API tokens) are persisted
//! strictly inside Host [`CredentialVault`] — never in plaintext SQLite rows, `connectors.json`,
//! or chat transcripts.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use api_types::bot_v2::{
    BotConnectorBindingRecord, ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind,
    ConnectorOAuthSessionStatus, ConnectorOAuthStartRequest, ConnectorOAuthStartResponse,
    ConnectorOAuthStatusResponse, ConnectorOwnerKind, ConnectorTokenConnectRequest,
    ConnectorTokenConnectResponse, GoogleServiceReadiness, GoogleServiceReadinessState,
};
use axum::{
    Router,
    extract::{Query, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use bots::{
    BotConnectorService, BotError, BotResult,
    connectors::{DefaultBotConnectorService, SaveConnectorAccountInput, UpsertConnectorBindingInput},
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use db::models::bot_v2::ConnectorAccountDb;
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use services::vault::CredentialVault;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::{
    net::TcpListener,
    sync::{Mutex as AsyncMutex, RwLock as AsyncRwLock},
};
use url::Url;
use uuid::Uuid;

use crate::{
    connector_providers::BuiltinConnectorProvider,
    google_setup_run::{
        ParsedGoogleClientKey, build_enable_apis_url, google_api_id_for_service,
    },
};

/// Preferred loopback port for deterministic OAuth Redirect URI (`http://127.0.0.1:43821/oauth/callback`).
/// Falls back to an ephemeral loopback port (`127.0.0.1:0`) if already occupied.
pub const PREFERRED_OAUTH_LOOPBACK_PORT: u16 = 43821;
/// Vault key storing the Host-level Google OAuth Desktop/Web App client credentials (`client_secret_*.json`).
pub const HOST_GOOGLE_CLIENT_VAULT_KEY: &str = "bot_v2.host_google_oauth_client";
const OAUTH_CALLBACK_PATH: &str = "/oauth/callback";
const OAUTH_SESSION_TTL_SECS: i64 = 15 * 60;
const OAUTH_IDLE_TTL: Duration = Duration::from_secs(OAUTH_SESSION_TTL_SECS as u64);
const OAUTH_POST_CALLBACK_GRACE: Duration = Duration::from_secs(2);
const MAX_OAUTH_SESSIONS: usize = 256;
const OAUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const TOKEN_REFRESH_SKEW_SECS: i64 = 60;
const DIMO_USER_AGENT: &str = "Dimo-Connector-Runtime/1.0";

static SHARED_OAUTH_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    crate::http_client::configured_client_builder()
        .timeout(OAUTH_HTTP_TIMEOUT)
        .user_agent(DIMO_USER_AGENT)
        .build()
        .unwrap_or_else(|_| crate::http_client::shared_http_client().clone())
});

struct LoopbackOAuthServer {
    redirect_uri: String,
    generation: u64,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
    last_activity: tokio::time::Instant,
}

/// Stored JSON schema inside Host [`CredentialVault`] for built-in provider accounts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredProviderCredentials {
    pub provider: String,
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
}

/// Optional async callback invoked once an OAuth flow accepts an offer so `BotRuntime`
/// can clear persisted pending offers cleanly without tight coupling.
pub type OfferCleanupHook =
    Arc<dyn Fn(String, String) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync>;

/// Optional async callback invoked when a Google OAuth loopback callback settles (ok or err),
/// allowing `BotRuntime` to run live Google readiness checks and update the active `GoogleSetupRun`.
pub type GoogleOAuthCompleteHook = Arc<
    dyn Fn(
            String,
            Result<(String, Vec<String>), String>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

#[derive(Debug, Clone)]
struct PendingOAuthSession {
    session_id: String,
    bot_id: String,
    offer_id: Option<String>,
    provider: BuiltinConnectorProvider,
    client_id: String,
    client_secret: Option<String>,
    redirect_uri: String,
    custom_token_url: Option<String>,
    custom_streamable_http_url: Option<String>,
    code_verifier: String,
    state_token: String,
    selected_services: Vec<String>,
    scopes: Vec<String>,
    inheritable_by_workers: bool,
    expires_at: DateTime<Utc>,
    status: ConnectorOAuthSessionStatus,
    account_label: Option<String>,
    binding: Option<BotConnectorBindingRecord>,
    error: Option<String>,
}

/// Manages local loopback OAuth 2.0 callback sessions and direct token verification for Bot connectors.
#[derive(Clone)]
pub struct ConnectorOAuthManager {
    connectors: Arc<DefaultBotConnectorService>,
    http_client: reqwest::Client,
    sessions: Arc<AsyncRwLock<HashMap<String, PendingOAuthSession>>>,
    state_to_session: Arc<AsyncRwLock<HashMap<String, String>>>,
    loopback_server: Arc<AsyncMutex<Option<LoopbackOAuthServer>>>,
    loopback_generation: Arc<AtomicU64>,
    idle_ttl: Duration,
    post_callback_grace: Duration,
    offer_cleanup: Arc<std::sync::RwLock<Option<OfferCleanupHook>>>,
    google_oauth_complete: Arc<std::sync::RwLock<Option<GoogleOAuthCompleteHook>>>,
}

impl ConnectorOAuthManager {
    pub fn new(connectors: Arc<DefaultBotConnectorService>) -> Self {
        Self {
            connectors,
            http_client: SHARED_OAUTH_HTTP_CLIENT.clone(),
            sessions: Arc::new(AsyncRwLock::new(HashMap::new())),
            state_to_session: Arc::new(AsyncRwLock::new(HashMap::new())),
            loopback_server: Arc::new(AsyncMutex::new(None)),
            loopback_generation: Arc::new(AtomicU64::new(0)),
            idle_ttl: OAUTH_IDLE_TTL,
            post_callback_grace: OAUTH_POST_CALLBACK_GRACE,
            offer_cleanup: Arc::new(std::sync::RwLock::new(None)),
            google_oauth_complete: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    #[cfg(test)]
    fn with_timeouts_for_tests(mut self, idle_ttl: Duration, post_callback_grace: Duration) -> Self {
        self.idle_ttl = idle_ttl;
        self.post_callback_grace = post_callback_grace;
        self
    }

    pub async fn is_loopback_server_running(&self) -> bool {
        self.loopback_server.lock().await.is_some()
    }

    pub async fn shutdown_loopback_server(&self) {
        let existing = self.loopback_server.lock().await.take();
        if let Some(mut server) = existing
            && let Some(tx) = server.shutdown_tx.take()
        {
            let _ = tx.send(());
        }
    }

    pub fn http_client(&self) -> &reqwest::Client {
        &self.http_client
    }

    pub(crate) fn connectors(&self) -> &Arc<DefaultBotConnectorService> {
        &self.connectors
    }

    pub fn set_offer_cleanup_hook(&self, hook: OfferCleanupHook) {
        if let Ok(mut guard) = self.offer_cleanup.write() {
            *guard = Some(hook);
        }
    }

    pub fn set_google_oauth_complete_hook(&self, hook: GoogleOAuthCompleteHook) {
        if let Ok(mut guard) = self.google_oauth_complete.write() {
            *guard = Some(hook);
        }
    }

    /// Ensures the on-demand loopback OAuth callback server is running and returns its `redirect_uri`.
    /// The listener automatically shuts down once all active OAuth flows finish or expire.
    pub async fn ensure_redirect_uri(&self) -> BotResult<String> {
        let mut guard = self.loopback_server.lock().await;
        if let Some(ref mut running) = *guard {
            running.last_activity = tokio::time::Instant::now();
            return Ok(running.redirect_uri.clone());
        }

        let listener = match TcpListener::bind(("127.0.0.1", PREFERRED_OAUTH_LOOPBACK_PORT)).await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind(("127.0.0.1", 0)).await.map_err(|err| {
                BotError::Internal(anyhow::anyhow!(
                    "failed to bind local OAuth loopback listener: {err}"
                ))
            })?,
        };
        let addr = listener.local_addr().map_err(|err| {
            BotError::Internal(anyhow::anyhow!("failed to inspect OAuth loopback port: {err}"))
        })?;
        let redirect_uri = format!("http://127.0.0.1:{}{OAUTH_CALLBACK_PATH}", addr.port());
        let generation = self.loopback_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();

        let router = Router::new()
            .route(OAUTH_CALLBACK_PATH, get(handle_oauth_callback))
            .with_state(self.clone());
        let server_slot = Arc::clone(&self.loopback_server);
        tokio::spawn(async move {
            let serve_result = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
            if let Err(err) = serve_result {
                tracing::warn!(%err, "connector OAuth loopback listener stopped");
            }
            let mut slot = server_slot.lock().await;
            if slot.as_ref().is_some_and(|s| s.generation == generation) {
                *slot = None;
            }
        });

        *guard = Some(LoopbackOAuthServer {
            redirect_uri: redirect_uri.clone(),
            generation,
            shutdown_tx: Some(shutdown_tx),
            last_activity: tokio::time::Instant::now(),
        });
        drop(guard);

        self.spawn_idle_watchdog(generation);
        Ok(redirect_uri)
    }

    fn spawn_idle_watchdog(&self, generation: u64) {
        let manager = self.clone();
        let idle_ttl = self.idle_ttl;
        tokio::spawn(async move {
            let poll_interval = (idle_ttl / 4)
                .max(Duration::from_millis(25))
                .min(Duration::from_secs(30));
            loop {
                tokio::time::sleep(poll_interval).await;
                manager.expire_stale_pending_states().await;
                let has_pending_loopback = !manager.state_to_session.read().await.is_empty();
                let mut guard = manager.loopback_server.lock().await;
                let Some(ref mut running) = *guard else {
                    break;
                };
                if running.generation != generation {
                    break;
                }
                if !has_pending_loopback && running.last_activity.elapsed() >= idle_ttl {
                    if let Some(tx) = running.shutdown_tx.take() {
                        let _ = tx.send(());
                    }
                    *guard = None;
                    tracing::debug!(generation, "shut down idle connector OAuth loopback listener");
                    break;
                }
            }
        });
    }

    async fn expire_stale_pending_states(&self) {
        let now = Utc::now();
        let expired_states: Vec<String> = {
            let mut sessions = self.sessions.write().await;
            let mut states = Vec::new();
            for session in sessions.values_mut() {
                if session.status == ConnectorOAuthSessionStatus::Pending && now > session.expires_at
                {
                    session.status = ConnectorOAuthSessionStatus::Expired;
                    session.error =
                        Some("Authorization timed out. Please try again.".to_string());
                    states.push(session.state_token.clone());
                }
            }
            states
        };
        if !expired_states.is_empty() {
            let mut map = self.state_to_session.write().await;
            for state in expired_states {
                map.remove(&state);
            }
        }
    }

    async fn touch_loopback_activity(&self) {
        if let Some(ref mut running) = *self.loopback_server.lock().await {
            running.last_activity = tokio::time::Instant::now();
        }
    }

    fn schedule_post_callback_shutdown_check(&self) {
        let manager = self.clone();
        let grace = self.post_callback_grace;
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            manager.expire_stale_pending_states().await;
            if !manager.state_to_session.read().await.is_empty() {
                return;
            }
            let mut guard = manager.loopback_server.lock().await;
            if let Some(ref mut running) = *guard
                && running.last_activity.elapsed() >= grace
            {
                if let Some(tx) = running.shutdown_tx.take() {
                    let _ = tx.send(());
                }
                *guard = None;
                tracing::debug!("shut down connector OAuth loopback listener after flow completion");
            }
        });
    }

    /// Starts an OAuth 2.0 Authorization Code + PKCE (`S256`) session for a built-in provider.
    pub async fn start_oauth(
        &self,
        request: ConnectorOAuthStartRequest,
    ) -> BotResult<ConnectorOAuthStartResponse> {
        self.start_oauth_with_hint(request, None).await
    }

    /// Starts an OAuth 2.0 Authorization Code + PKCE (`S256`) session with an optional `login_hint`
    /// (used by Google setup to steer sign-in toward the selected Google account).
    pub async fn start_oauth_with_hint(
        &self,
        request: ConnectorOAuthStartRequest,
        login_hint: Option<&str>,
    ) -> BotResult<ConnectorOAuthStartResponse> {
        let provider = BuiltinConnectorProvider::parse(&request.provider).ok_or_else(|| {
            BotError::InvalidInput(format!(
                "unsupported guided connector provider `{}` (supported: google, slack, linear, github)",
                request.provider
            ))
        })?;

        let client_id = request.client_id.trim().to_string();
        if client_id.is_empty() {
            return Err(BotError::InvalidInput("clientId is required".to_string()));
        }
        let client_secret = request
            .client_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let selected_services = normalize_selected_services(provider, &request.selected_services);
        let redirect_uri = match request
            .custom_redirect_uri
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(custom) => custom.to_string(),
            None => self.ensure_redirect_uri().await?,
        };

        let code_verifier = generate_random_token(48);
        let code_challenge = compute_pkce_s256(&code_verifier);
        let state_token = generate_random_token(32);
        let session_id = Uuid::new_v4().to_string();
        let expires_at = Utc::now() + ChronoDuration::seconds(OAUTH_SESSION_TTL_SECS);

        let (mut authorize_url, scopes) = build_authorize_url(
            provider,
            &client_id,
            &redirect_uri,
            &state_token,
            &code_challenge,
            &selected_services,
        )?;
        if provider == BuiltinConnectorProvider::Google
            && let Some(hint) = login_hint.map(str::trim).filter(|s| !s.is_empty())
            && let Ok(mut parsed) = Url::parse(&authorize_url)
        {
            parsed.query_pairs_mut().append_pair("login_hint", hint);
            authorize_url = parsed.to_string();
        }

        let session = PendingOAuthSession {
            session_id: session_id.clone(),
            bot_id: request.bot_id.trim().to_string(),
            offer_id: request
                .offer_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            provider,
            client_id,
            client_secret,
            redirect_uri: redirect_uri.clone(),
            custom_token_url: None,
            custom_streamable_http_url: None,
            code_verifier,
            state_token: state_token.clone(),
            selected_services,
            scopes,
            inheritable_by_workers: request.inheritable_by_workers.unwrap_or(false),
            expires_at,
            status: ConnectorOAuthSessionStatus::Pending,
            account_label: None,
            binding: None,
            error: None,
        };

        self.prune_expired_sessions().await;
        self.touch_loopback_activity().await;
        self.sessions
            .write()
            .await
            .insert(session_id.clone(), session);
        self.state_to_session
            .write()
            .await
            .insert(state_token, session_id.clone());

        Ok(ConnectorOAuthStartResponse {
            session_id,
            provider: provider.as_str().to_string(),
            authorize_url,
            redirect_uri,
            expires_at: expires_at.to_rfc3339(),
        })
    }

    /// Starts an OAuth 2.1 Authorization Code + PKCE (`S256`) session against custom
    /// authorize/token endpoints (used by Linear Dynamic Client Registration via `mcp.linear.app`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn start_custom_oauth(
        &self,
        bot_id: &str,
        offer_id: Option<String>,
        provider: BuiltinConnectorProvider,
        client_id: String,
        client_secret: Option<String>,
        authorize_base_url: &str,
        token_url: String,
        streamable_http_url: Option<String>,
        redirect_uri: String,
        selected_services: Vec<String>,
        inheritable_by_workers: bool,
    ) -> BotResult<ConnectorOAuthStartResponse> {
        let normalized_services = normalize_selected_services(provider, &selected_services);
        let scopes = scopes_for_services(provider, &normalized_services);
        let code_verifier = generate_random_token(48);
        let code_challenge = compute_pkce_s256(&code_verifier);
        let state_token = generate_random_token(32);
        let session_id = Uuid::new_v4().to_string();
        let expires_at = Utc::now() + ChronoDuration::seconds(OAUTH_SESSION_TTL_SECS);

        let mut url = Url::parse(authorize_base_url).map_err(|err| {
            BotError::Internal(anyhow::anyhow!("invalid custom authorize url: {err}"))
        })?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("client_id", client_id.trim());
            q.append_pair("redirect_uri", redirect_uri.trim());
            q.append_pair("response_type", "code");
            q.append_pair("state", &state_token);
            q.append_pair("scope", &scopes.join(" "));
            q.append_pair("code_challenge", &code_challenge);
            q.append_pair("code_challenge_method", "S256");
        }
        let authorize_url = url.to_string();

        let session = PendingOAuthSession {
            session_id: session_id.clone(),
            bot_id: bot_id.trim().to_string(),
            offer_id: offer_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            provider,
            client_id: client_id.trim().to_string(),
            client_secret: client_secret
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            redirect_uri: redirect_uri.clone(),
            custom_token_url: Some(token_url),
            custom_streamable_http_url: streamable_http_url,
            code_verifier,
            state_token: state_token.clone(),
            selected_services: normalized_services,
            scopes,
            inheritable_by_workers,
            expires_at,
            status: ConnectorOAuthSessionStatus::Pending,
            account_label: None,
            binding: None,
            error: None,
        };

        self.prune_expired_sessions().await;
        self.touch_loopback_activity().await;
        self.sessions
            .write()
            .await
            .insert(session_id.clone(), session);
        self.state_to_session
            .write()
            .await
            .insert(state_token, session_id.clone());

        Ok(ConnectorOAuthStartResponse {
            session_id,
            provider: provider.as_str().to_string(),
            authorize_url,
            redirect_uri,
            expires_at: expires_at.to_rfc3339(),
        })
    }

    /// Registers an externally-driven async connection session (e.g. GitHub `gh auth login --web`
    /// device flow) so the UI can poll its completion via `bot_v2.connector_oauth_status`.
    pub(crate) async fn register_external_session(
        &self,
        bot_id: &str,
        offer_id: Option<String>,
        provider: BuiltinConnectorProvider,
        selected_services: Vec<String>,
        inheritable_by_workers: bool,
    ) -> String {
        let session_id = Uuid::new_v4().to_string();
        let expires_at = Utc::now() + ChronoDuration::seconds(OAUTH_SESSION_TTL_SECS);
        let normalized_services = normalize_selected_services(provider, &selected_services);
        let scopes = scopes_for_services(provider, &normalized_services);
        let session = PendingOAuthSession {
            session_id: session_id.clone(),
            bot_id: bot_id.trim().to_string(),
            offer_id: offer_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            provider,
            client_id: String::new(),
            client_secret: None,
            redirect_uri: String::new(),
            custom_token_url: None,
            custom_streamable_http_url: None,
            code_verifier: String::new(),
            state_token: format!("ext-{session_id}"),
            selected_services: normalized_services,
            scopes,
            inheritable_by_workers,
            expires_at,
            status: ConnectorOAuthSessionStatus::Pending,
            account_label: None,
            binding: None,
            error: None,
        };
        self.prune_expired_sessions().await;
        self.sessions
            .write()
            .await
            .insert(session_id.clone(), session);
        session_id
    }

    pub(crate) async fn complete_external_session(
        &self,
        session_id: &str,
        account_label: String,
        binding: BotConnectorBindingRecord,
    ) {
        if let Some(entry) = self.sessions.write().await.get_mut(session_id) {
            entry.status = ConnectorOAuthSessionStatus::Completed;
            entry.account_label = Some(account_label);
            entry.binding = Some(binding);
            entry.error = None;
        }
    }

    pub(crate) async fn fail_external_session(&self, session_id: &str, error: String) {
        self.mark_session_failed(session_id, ConnectorOAuthSessionStatus::Failed, error)
            .await;
    }

    /// Returns the current status of an OAuth session.
    pub async fn oauth_status(&self, session_id: &str) -> BotResult<ConnectorOAuthStatusResponse> {
        let trimmed = session_id.trim();
        let mut sessions = self.sessions.write().await;
        let Some(session) = sessions.get_mut(trimmed) else {
            return Err(BotError::NotFound(format!(
                "OAuth session `{trimmed}` not found"
            )));
        };
        if session.status == ConnectorOAuthSessionStatus::Pending && Utc::now() > session.expires_at
        {
            session.status = ConnectorOAuthSessionStatus::Expired;
            session.error = Some("Authorization timed out. Please try again.".to_string());
        }
        Ok(ConnectorOAuthStatusResponse {
            session_id: session.session_id.clone(),
            provider: session.provider.as_str().to_string(),
            status: session.status,
            account_label: session.account_label.clone(),
            binding: session.binding.clone(),
            error: session.error.clone(),
        })
    }

    /// Verifies a direct API token / Personal Access Token against the provider's real API,
    /// stores it encrypted in Host [`CredentialVault`], and binds the native connector to `bot_id`.
    pub async fn connect_with_token(
        &self,
        request: ConnectorTokenConnectRequest,
    ) -> BotResult<ConnectorTokenConnectResponse> {
        let provider = BuiltinConnectorProvider::parse(&request.provider).ok_or_else(|| {
            BotError::InvalidInput(format!(
                "unsupported guided connector provider `{}`",
                request.provider
            ))
        })?;
        let token = request.token.trim().to_string();
        if token.is_empty() {
            return Err(BotError::InvalidInput("token is required".to_string()));
        }

        let selected_services = normalize_selected_services(provider, &request.selected_services);
        let account_label =
            verify_provider_token(&self.http_client, provider, &token, None).await?;

        let stored = StoredProviderCredentials {
            provider: provider.as_str().to_string(),
            access_token: token,
            user_access_token: None,
            refresh_token: None,
            client_id: None,
            client_secret: None,
            token_uri: Some(provider_token_url(provider).to_string()),
            expires_at: None,
            scopes: scopes_for_services(provider, &selected_services),
            account_label: Some(account_label.clone()),
        };

        let binding = self
            .persist_account_and_binding(
                request.bot_id.trim(),
                provider,
                ConnectorAuthKind::ApiKey,
                &account_label,
                &stored,
                &selected_services,
                request.inheritable_by_workers.unwrap_or(false),
                request.offer_id.as_deref(),
            )
            .await?;

        Ok(ConnectorTokenConnectResponse {
            provider: provider.as_str().to_string(),
            account_label,
            binding,
        })
    }

    async fn complete_callback(
        &self,
        state_param: Option<String>,
        code_param: Option<String>,
        error_param: Option<String>,
        error_description: Option<String>,
    ) -> (StatusCode, String, bool) {
        let Some(state_token) = state_param
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return (
                StatusCode::BAD_REQUEST,
                "Missing OAuth state parameter.".to_string(),
                false,
            );
        };

        let session_id = self.state_to_session.write().await.remove(state_token);
        let Some(session_id) = session_id else {
            return (
                StatusCode::BAD_REQUEST,
                "Unknown or already completed OAuth session.".to_string(),
                false,
            );
        };

        let session = {
            let guard = self.sessions.read().await;
            guard.get(&session_id).cloned()
        };
        let Some(session) = session else {
            return (
                StatusCode::NOT_FOUND,
                "OAuth session expired.".to_string(),
                false,
            );
        };

        if Utc::now() > session.expires_at {
            self.mark_session_failed(
                &session_id,
                ConnectorOAuthSessionStatus::Expired,
                "Authorization session expired.".to_string(),
            )
            .await;
            return (
                StatusCode::GONE,
                "Authorization session expired. Please restart from Dimo.".to_string(),
                false,
            );
        }

        if let Some(err_code) = error_param
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let detail = error_description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|d| format!("{err_code}: {d}"))
                .unwrap_or_else(|| err_code.to_string());
            self.mark_session_failed(&session_id, ConnectorOAuthSessionStatus::Failed, detail.clone())
                .await;
            if session.provider == BuiltinConnectorProvider::Google {
                self.notify_google_oauth_complete(&session.bot_id, Err(detail.clone()))
                    .await;
            }
            return (StatusCode::OK, format!("Authorization declined: {detail}"), false);
        }

        let Some(code) = code_param
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            let msg = "Missing authorization code from provider.".to_string();
            self.mark_session_failed(&session_id, ConnectorOAuthSessionStatus::Failed, msg.clone())
                .await;
            if session.provider == BuiltinConnectorProvider::Google {
                self.notify_google_oauth_complete(&session.bot_id, Err(msg.clone()))
                    .await;
            }
            return (StatusCode::BAD_REQUEST, msg, false);
        };

        match self.exchange_and_bind(&session, code).await {
            Ok((account_label, binding)) => {
                if let Some(entry) = self.sessions.write().await.get_mut(&session_id) {
                    entry.status = ConnectorOAuthSessionStatus::Completed;
                    entry.account_label = Some(account_label.clone());
                    entry.binding = Some(binding);
                    entry.error = None;
                }
                if session.provider == BuiltinConnectorProvider::Google {
                    self.notify_google_oauth_complete(
                        &session.bot_id,
                        Ok((account_label.clone(), session.selected_services.clone())),
                    )
                    .await;
                }
                (
                    StatusCode::OK,
                    format!(
                        "Connected {} ({account_label}). You can close this tab and return to Dimo.",
                        session.provider.display_name()
                    ),
                    true,
                )
            }
            Err(err) => {
                let message = err.to_string();
                self.mark_session_failed(
                    &session_id,
                    ConnectorOAuthSessionStatus::Failed,
                    message.clone(),
                )
                .await;
                if session.provider == BuiltinConnectorProvider::Google {
                    self.notify_google_oauth_complete(&session.bot_id, Err(message.clone()))
                        .await;
                }
                (StatusCode::OK, format!("Connection failed: {message}"), false)
            }
        }
    }

    async fn notify_google_oauth_complete(
        &self,
        bot_id: &str,
        result: Result<(String, Vec<String>), String>,
    ) {
        let maybe_hook = self
            .google_oauth_complete
            .read()
            .ok()
            .and_then(|guard| guard.clone());
        if let Some(hook) = maybe_hook {
            hook(bot_id.to_string(), result).await;
        }
    }

    async fn exchange_and_bind(
        &self,
        session: &PendingOAuthSession,
        code: &str,
    ) -> BotResult<(String, BotConnectorBindingRecord)> {
        let token_url = session
            .custom_token_url
            .as_deref()
            .unwrap_or_else(|| provider_token_url(session.provider));
        let token_response = exchange_authorization_code(&self.http_client, session, code).await?;

        let mut use_streamable_http_url: Option<&str> = None;
        let account_label = match verify_provider_token(
            &self.http_client,
            session.provider,
            &token_response.access_token,
            token_response.account_hint.as_deref(),
        )
        .await
        {
            Ok(label) => label,
            Err(_) => {
                if let Some(mcp_url) = session.custom_streamable_http_url.as_deref() {
                    // Token is scoped for the official MCP Streamable HTTP endpoint (e.g. mcp.linear.app/mcp).
                    let _ = verify_mcp_streamable_http_token(
                        &self.http_client,
                        mcp_url,
                        &token_response.access_token,
                    )
                    .await;
                    use_streamable_http_url = Some(mcp_url);
                }
                token_response
                    .account_hint
                    .clone()
                    .unwrap_or_else(|| session.provider.display_name().to_string())
            }
        };

        let expires_at = token_response
            .expires_in
            .map(|secs| (Utc::now() + ChronoDuration::seconds(secs.max(0))).to_rfc3339());

        let stored = StoredProviderCredentials {
            provider: session.provider.as_str().to_string(),
            access_token: token_response.access_token,
            user_access_token: token_response.user_access_token,
            refresh_token: token_response.refresh_token,
            client_id: Some(session.client_id.clone()),
            client_secret: session.client_secret.clone(),
            token_uri: Some(token_url.to_string()),
            expires_at,
            scopes: if token_response.scopes.is_empty() {
                session.scopes.clone()
            } else {
                token_response.scopes
            },
            account_label: Some(account_label.clone()),
        };

        let binding = self
            .persist_account_and_binding_with_config(
                &session.bot_id,
                session.provider,
                ConnectorAuthKind::Oauth,
                &account_label,
                &stored,
                &session.selected_services,
                session.inheritable_by_workers,
                session.offer_id.as_deref(),
                use_streamable_http_url,
            )
            .await?;

        Ok((account_label, binding))
    }

    #[allow(clippy::too_many_arguments)]
    async fn persist_account_and_binding(
        &self,
        bot_id: &str,
        provider: BuiltinConnectorProvider,
        auth_kind: ConnectorAuthKind,
        account_label: &str,
        stored: &StoredProviderCredentials,
        selected_services: &[String],
        inheritable_by_workers: bool,
        offer_id: Option<&str>,
    ) -> BotResult<BotConnectorBindingRecord> {
        self.persist_account_and_binding_with_config(
            bot_id,
            provider,
            auth_kind,
            account_label,
            stored,
            selected_services,
            inheritable_by_workers,
            offer_id,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn persist_account_and_binding_with_config(
        &self,
        bot_id: &str,
        provider: BuiltinConnectorProvider,
        auth_kind: ConnectorAuthKind,
        account_label: &str,
        stored: &StoredProviderCredentials,
        selected_services: &[String],
        inheritable_by_workers: bool,
        offer_id: Option<&str>,
        streamable_http_url: Option<&str>,
    ) -> BotResult<BotConnectorBindingRecord> {
        let secret_payload = serde_json::to_value(stored)
            .map_err(|err| BotError::Internal(anyhow::anyhow!("serialize credentials: {err}")))?;

        let account_id = format!("bot-{}-{}-acct", bot_id, provider.as_str());
        let account = self
            .connectors
            .save_account(SaveConnectorAccountInput {
                id: Some(account_id),
                provider: provider.as_str().to_string(),
                label: format!("{} ({account_label})", provider.display_name()),
                auth_kind,
                secret_payload: Some(secret_payload),
                status: ConnectorAccountStatus::Active,
            })
            .await?;

        let config_json = if let Some(url) = streamable_http_url {
            json!({
                "transport": "streamable_http",
                "url": url,
                "provider": provider.as_str(),
                "selectedServices": selected_services,
                "accountLabel": account_label,
            })
        } else {
            json!({
                "transport": "builtin_provider",
                "provider": provider.as_str(),
                "selectedServices": selected_services,
                "accountLabel": account_label,
            })
        };

        let binding = self
            .connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: bot_id.to_string(),
                binding_id: provider.as_str().to_string(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(account.id),
                config_json,
                allowed_tools: vec!["*".to_string()],
                inheritable_by_workers,
                who_can_ask: None,
                enabled: true,
            })
            .await?;

        self.cleanup_offer_if_present(bot_id, offer_id).await;
        Ok(binding)
    }

    /// Reuses an existing active Host Vault connector account for `bot_id` without re-entering credentials.
    pub(crate) async fn bind_existing_account(
        &self,
        bot_id: &str,
        provider: BuiltinConnectorProvider,
        account_id: &str,
        selected_services: &[String],
        inheritable_by_workers: bool,
        offer_id: Option<&str>,
    ) -> BotResult<(String, BotConnectorBindingRecord)> {
        let accounts = self
            .connectors
            .list_accounts(Some(provider.as_str()))
            .await?;
        let account = accounts
            .into_iter()
            .find(|a| {
                a.id == account_id
                    && a.provider.eq_ignore_ascii_case(provider.as_str())
                    && a.status == ConnectorAccountStatus::Active
            })
            .ok_or_else(|| {
                BotError::NotFound(format!(
                    "active {} connector account `{account_id}` not found",
                    provider.display_name()
                ))
            })?;

        let account_label = extract_short_account_label(&account.label, provider);
        let normalized_services = normalize_selected_services(provider, selected_services);
        let config_json = json!({
            "transport": "builtin_provider",
            "provider": provider.as_str(),
            "selectedServices": normalized_services,
            "accountLabel": account_label,
        });

        let binding = self
            .connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: bot_id.to_string(),
                binding_id: provider.as_str().to_string(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(account.id),
                config_json,
                allowed_tools: vec!["*".to_string()],
                inheritable_by_workers,
                who_can_ask: None,
                enabled: true,
            })
            .await?;

        self.cleanup_offer_if_present(bot_id, offer_id).await;
        Ok((account_label, binding))
    }

    async fn cleanup_offer_if_present(&self, bot_id: &str, offer_id: Option<&str>) {
        if let Some(offer_id) = offer_id.map(str::trim).filter(|s| !s.is_empty()) {
            let maybe_hook = self
                .offer_cleanup
                .read()
                .ok()
                .and_then(|guard| guard.clone());
            if let Some(hook) = maybe_hook {
                hook(bot_id.to_string(), offer_id.to_string()).await;
            }
        }
    }

    async fn mark_session_failed(
        &self,
        session_id: &str,
        status: ConnectorOAuthSessionStatus,
        error: String,
    ) {
        if let Some(entry) = self.sessions.write().await.get_mut(session_id) {
            entry.status = status;
            entry.error = Some(error);
        }
    }

    async fn prune_expired_sessions(&self) {
        let cutoff = Utc::now() - ChronoDuration::minutes(30);
        let mut sessions = self.sessions.write().await;
        let mut removed_states: Vec<String> = sessions
            .values()
            .filter(|s| s.expires_at < cutoff)
            .map(|s| s.state_token.clone())
            .collect();
        sessions.retain(|_, s| s.expires_at >= cutoff);
        if sessions.len() >= MAX_OAUTH_SESSIONS {
            let mut candidates: Vec<(String, String, bool, DateTime<Utc>)> = sessions
                .iter()
                .map(|(id, s)| {
                    (
                        id.clone(),
                        s.state_token.clone(),
                        s.status == ConnectorOAuthSessionStatus::Pending,
                        s.expires_at,
                    )
                })
                .collect();
            // Evict completed/failed/expired sessions before pending ones, oldest first.
            candidates.sort_by_key(|(_, _, is_pending, expires_at)| (*is_pending, *expires_at));
            let remove_count = sessions
                .len()
                .saturating_sub(MAX_OAUTH_SESSIONS.saturating_sub(1));
            for (id, state_token, _, _) in candidates.into_iter().take(remove_count) {
                sessions.remove(&id);
                removed_states.push(state_token);
            }
        }
        let live_session_ids: BTreeSet<String> = sessions.keys().cloned().collect();
        drop(sessions);
        let mut map = self.state_to_session.write().await;
        for st in removed_states {
            map.remove(&st);
        }
        map.retain(|_, session_id| live_session_ids.contains(session_id));
    }
}

#[derive(Debug, Deserialize)]
struct CallbackQuery {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

async fn handle_oauth_callback(
    State(manager): State<ConnectorOAuthManager>,
    Query(query): Query<CallbackQuery>,
) -> impl IntoResponse {
    manager.touch_loopback_activity().await;
    let (status, message, ok) = manager
        .complete_callback(query.state, query.code, query.error, query.error_description)
        .await;
    manager.schedule_post_callback_shutdown_check();
    (status, Html(render_callback_html(&message, ok)))
}

fn render_callback_html(message: &str, ok: bool) -> String {
    let title = if ok {
        "已连接 · Connected — Dimo"
    } else {
        "授权未完成 · Authorization Incomplete — Dimo"
    };
    let badge_bg = if ok { "#16a34a" } else { "#dc2626" };
    let badge_symbol = if ok { "✓" } else { "!" };
    let escaped = html_escape(message);
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <title>{title}</title>
  <style>
    body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; background: #f4f4f4; color: #171717; margin: 0; display: grid; place-items: center; min-height: 100vh; }}
    .card {{ background: #fff; border: 1px solid rgba(0,0,0,0.08); border-radius: 16px; padding: 32px; max-width: 440px; width: calc(100% - 32px); box-shadow: 0 8px 24px rgba(0,0,0,0.06); text-align: center; }}
    .badge {{ width: 48px; height: 48px; border-radius: 999px; background: {badge_bg}; color: #fff; display: inline-grid; place-items: center; font-size: 24px; font-weight: 700; margin-bottom: 16px; }}
    h1 {{ font-size: 18px; margin: 0 0 10px; }}
    p {{ font-size: 14px; line-height: 1.6; color: #525252; margin: 0; word-break: break-word; }}
  </style>
</head>
<body>
  <div class="card">
    <div class="badge">{badge_symbol}</div>
    <h1>{title}</h1>
    <p>{escaped}</p>
  </div>
</body>
</html>"#
    )
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Resolves and (if needed) transparently refreshes the OAuth credentials stored in Host
/// [`CredentialVault`] for `account_id`.
pub async fn resolve_valid_provider_credentials(
    pool: &SqlitePool,
    vault: &Arc<dyn CredentialVault>,
    http_client: &reqwest::Client,
    account_id: &str,
) -> Result<StoredProviderCredentials, String> {
    let account = ConnectorAccountDb::get_by_id(pool, account_id)
        .await
        .map_err(|err| format!("failed to load connector account `{account_id}`: {err}"))?
        .ok_or_else(|| format!("connector account `{account_id}` not found"))?;

    if account.status != ConnectorAccountStatus::Active {
        return Err(format!(
            "connector account `{account_id}` is `{}` and cannot be used",
            account.status.as_str()
        ));
    }

    let raw = vault
        .get_secret(&account.vault_key)
        .await
        .map_err(|err| format!("failed to read credential vault: {err}"))?
        .ok_or_else(|| format!("missing stored credentials for account `{account_id}`"))?;

    let mut creds: StoredProviderCredentials = match serde_json::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(_) => StoredProviderCredentials {
            provider: account.provider.clone(),
            access_token: raw.trim().to_string(),
            user_access_token: None,
            refresh_token: None,
            client_id: None,
            client_secret: None,
            token_uri: BuiltinConnectorProvider::parse(&account.provider)
                .map(|p| provider_token_url(p).to_string()),
            expires_at: None,
            scopes: Vec::new(),
            account_label: Some(account.label.clone()),
        },
    };

    if needs_token_refresh(&creds)
        && let (Some(refresh_token), Some(client_id)) =
            (creds.refresh_token.clone(), creds.client_id.clone())
    {
        let token_uri = creds
            .token_uri
            .clone()
            .or_else(|| {
                BuiltinConnectorProvider::parse(&creds.provider)
                    .map(|p| provider_token_url(p).to_string())
            })
            .unwrap_or_else(|| "https://oauth2.googleapis.com/token".to_string());

        let mut form: Vec<(&str, String)> = vec![
            ("grant_type", "refresh_token".to_string()),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
        ];
        if let Some(secret) = creds.client_secret.clone().filter(|s| !s.is_empty()) {
            form.push(("client_secret", secret));
        }

        let response = http_client
            .post(&token_uri)
            .header("Accept", "application/json")
            .form(&form)
            .send()
            .await
            .map_err(|err| format!("failed to refresh OAuth access token: {err}"))?;
        let status = response.status();
        let body: Value = response
            .json()
            .await
            .map_err(|err| format!("invalid OAuth refresh response: {err}"))?;
        if !status.is_success() || body.get("error").is_some() {
            let err_msg = body
                .get("error_description")
                .or_else(|| body.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("token refresh rejected");
            return Err(format!(
                "OAuth token refresh failed ({status}): {err_msg}. Please reconnect the connector."
            ));
        }

        if let Some(new_token) = body
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            creds.access_token = new_token.to_string();
        }
        if let Some(rotated) = body
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            creds.refresh_token = Some(rotated.to_string());
        }
        if let Some(expires_in) = body.get("expires_in").and_then(Value::as_i64) {
            creds.expires_at =
                Some((Utc::now() + ChronoDuration::seconds(expires_in.max(0))).to_rfc3339());
        }

        if let Ok(serialized) = serde_json::to_string(&creds) {
            let _ = vault.set_secret(&account.vault_key, &serialized).await;
        }
    }

    Ok(creds)
}

fn needs_token_refresh(creds: &StoredProviderCredentials) -> bool {
    let Some(raw) = creds.expires_at.as_deref() else {
        return false;
    };
    let Ok(parsed) = DateTime::parse_from_rfc3339(raw) else {
        return false;
    };
    parsed.with_timezone(&Utc) <= Utc::now() + ChronoDuration::seconds(TOKEN_REFRESH_SKEW_SECS)
}

pub fn normalize_selected_services(
    provider: BuiltinConnectorProvider,
    raw: &[String],
) -> Vec<String> {
    let allowed = provider.supported_services();
    let mut out = BTreeSet::new();
    for item in raw {
        let normalized = item.trim().to_ascii_lowercase();
        if allowed.contains(&normalized.as_str()) {
            out.insert(normalized);
        }
    }
    if out.is_empty() {
        for default_service in provider.default_services() {
            out.insert((*default_service).to_string());
        }
    }
    out.into_iter().collect()
}

pub fn scopes_for_services(
    provider: BuiltinConnectorProvider,
    selected_services: &[String],
) -> Vec<String> {
    let mut scopes = BTreeSet::new();
    match provider {
        BuiltinConnectorProvider::Google => {
            // Contacts + user email are always requested so name lookup works regardless of service selection.
            scopes.insert("https://www.googleapis.com/auth/userinfo.email".to_string());
            scopes.insert("https://www.googleapis.com/auth/contacts.readonly".to_string());
            scopes.insert("https://www.googleapis.com/auth/contacts.other.readonly".to_string());
            for svc in selected_services {
                match svc.as_str() {
                    "gmail" => {
                        scopes.insert("https://www.googleapis.com/auth/gmail.readonly".to_string());
                        scopes.insert("https://www.googleapis.com/auth/gmail.compose".to_string());
                        scopes.insert("https://www.googleapis.com/auth/gmail.send".to_string());
                    }
                    "calendar" => {
                        scopes.insert("https://www.googleapis.com/auth/calendar".to_string());
                    }
                    "drive" => {
                        scopes.insert("https://www.googleapis.com/auth/drive".to_string());
                        scopes.insert("https://www.googleapis.com/auth/documents".to_string());
                        scopes.insert("https://www.googleapis.com/auth/spreadsheets".to_string());
                    }
                    _ => {}
                }
            }
        }
        BuiltinConnectorProvider::Slack => {
            scopes.insert("users:read".to_string());
            for svc in selected_services {
                match svc.as_str() {
                    "channels_read" => {
                        scopes.insert("channels:read".to_string());
                        scopes.insert("groups:read".to_string());
                        scopes.insert("channels:history".to_string());
                        scopes.insert("groups:history".to_string());
                    }
                    "chat_write" => {
                        scopes.insert("chat:write".to_string());
                    }
                    _ => {}
                }
            }
        }
        BuiltinConnectorProvider::Linear => {
            scopes.insert("read".to_string());
            if selected_services.iter().any(|s| s == "write") {
                scopes.insert("write".to_string());
            }
        }
        BuiltinConnectorProvider::GitHub => {
            scopes.insert("read:user".to_string());
            if selected_services
                .iter()
                .any(|s| s == "repo_read" || s == "issues_prs")
            {
                scopes.insert("repo".to_string());
            }
            if selected_services.iter().any(|s| s == "actions") {
                scopes.insert("workflow".to_string());
            }
        }
    }
    scopes.into_iter().collect()
}

pub fn provider_token_url(provider: BuiltinConnectorProvider) -> &'static str {
    match provider {
        BuiltinConnectorProvider::Google => "https://oauth2.googleapis.com/token",
        BuiltinConnectorProvider::Slack => "https://slack.com/api/oauth.v2.access",
        BuiltinConnectorProvider::Linear => "https://api.linear.app/oauth/token",
        BuiltinConnectorProvider::GitHub => "https://github.com/login/oauth/access_token",
    }
}

pub fn build_authorize_url(
    provider: BuiltinConnectorProvider,
    client_id: &str,
    redirect_uri: &str,
    state_token: &str,
    code_challenge: &str,
    selected_services: &[String],
) -> BotResult<(String, Vec<String>)> {
    let scopes = scopes_for_services(provider, selected_services);
    let base = match provider {
        BuiltinConnectorProvider::Google => "https://accounts.google.com/o/oauth2/v2/auth",
        BuiltinConnectorProvider::Slack => "https://slack.com/oauth/v2/authorize",
        BuiltinConnectorProvider::Linear => "https://linear.app/oauth/authorize",
        BuiltinConnectorProvider::GitHub => "https://github.com/login/oauth/authorize",
    };

    let mut url = Url::parse(base)
        .map_err(|err| BotError::Internal(anyhow::anyhow!("invalid authorize url: {err}")))?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_id", client_id);
        q.append_pair("redirect_uri", redirect_uri);
        q.append_pair("response_type", "code");
        q.append_pair("state", state_token);

        match provider {
            BuiltinConnectorProvider::Google => {
                q.append_pair("scope", &scopes.join(" "));
                q.append_pair("access_type", "offline");
                q.append_pair("prompt", "consent");
                q.append_pair("include_granted_scopes", "true");
                q.append_pair("code_challenge", code_challenge);
                q.append_pair("code_challenge_method", "S256");
            }
            BuiltinConnectorProvider::Slack => {
                q.append_pair("scope", &scopes.join(","));
                if selected_services.iter().any(|s| s == "search") {
                    q.append_pair("user_scope", "search:read");
                }
            }
            BuiltinConnectorProvider::Linear => {
                q.append_pair("scope", &scopes.join(","));
                q.append_pair("code_challenge", code_challenge);
                q.append_pair("code_challenge_method", "S256");
            }
            BuiltinConnectorProvider::GitHub => {
                q.append_pair("scope", &scopes.join(" "));
            }
        }
    }

    Ok((url.to_string(), scopes))
}

struct ExchangedToken {
    access_token: String,
    user_access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    scopes: Vec<String>,
    account_hint: Option<String>,
}

async fn exchange_authorization_code(
    http_client: &reqwest::Client,
    session: &PendingOAuthSession,
    code: &str,
) -> BotResult<ExchangedToken> {
    let token_url = session
        .custom_token_url
        .as_deref()
        .unwrap_or_else(|| provider_token_url(session.provider));
    let mut form: Vec<(&str, String)> = vec![
        ("client_id", session.client_id.clone()),
        ("code", code.to_string()),
        ("redirect_uri", session.redirect_uri.clone()),
    ];
    if let Some(secret) = session.client_secret.clone().filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }
    match session.provider {
        BuiltinConnectorProvider::Google | BuiltinConnectorProvider::Linear => {
            form.push(("grant_type", "authorization_code".to_string()));
            form.push(("code_verifier", session.code_verifier.clone()));
        }
        BuiltinConnectorProvider::Slack | BuiltinConnectorProvider::GitHub => {}
    }

    let response = http_client
        .post(token_url)
        .header("Accept", "application/json")
        .form(&form)
        .send()
        .await
        .map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "OAuth token exchange network error: {err}"
            ))
        })?;
    let status = response.status();
    let body: Value = response.json().await.map_err(|err| {
        BotError::Internal(anyhow::anyhow!("invalid JSON from OAuth token endpoint: {err}"))
    })?;

    if !status.is_success() {
        let detail = body
            .get("error_description")
            .or_else(|| body.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("token exchange rejected");
        return Err(BotError::InvalidInput(format!(
            "OAuth token exchange failed ({status}): {detail}"
        )));
    }
    if session.provider == BuiltinConnectorProvider::Slack
        && body.get("ok").and_then(Value::as_bool) == Some(false)
    {
        let err = body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("slack_oauth_error");
        return Err(BotError::InvalidInput(format!(
            "Slack OAuth exchange failed: {err}"
        )));
    }
    if let Some(err) = body.get("error").and_then(Value::as_str) {
        let desc = body
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or(err);
        return Err(BotError::InvalidInput(format!(
            "OAuth exchange failed: {desc}"
        )));
    }

    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            BotError::InvalidInput("OAuth provider did not return an access_token".to_string())
        })?;

    let user_access_token = body
        .get("authed_user")
        .and_then(|u| u.get("access_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let refresh_token = body
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let expires_in = body.get("expires_in").and_then(Value::as_i64);
    let scopes = body
        .get("scope")
        .and_then(Value::as_str)
        .map(|raw| {
            raw.split(|c: char| c.is_whitespace() || c == ',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let account_hint = body
        .get("team")
        .and_then(|t| t.get("name"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    Ok(ExchangedToken {
        access_token,
        user_access_token,
        refresh_token,
        expires_in,
        scopes,
        account_hint,
    })
}

pub(crate) async fn verify_provider_token(
    http_client: &reqwest::Client,
    provider: BuiltinConnectorProvider,
    access_token: &str,
    hint: Option<&str>,
) -> BotResult<String> {
    match provider {
        BuiltinConnectorProvider::Google => {
            let resp = http_client
                .get("https://www.googleapis.com/oauth2/v2/userinfo")
                .bearer_auth(access_token)
                .send()
                .await
                .map_err(|err| {
                    BotError::InvalidInput(format!("failed to verify Google token: {err}"))
                })?;
            if !resp.status().is_success() {
                return Err(BotError::InvalidInput(format!(
                    "Google token verification failed (HTTP {})",
                    resp.status()
                )));
            }
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            Ok(body
                .get("email")
                .or_else(|| body.get("name"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .or_else(|| hint.map(ToOwned::to_owned))
                .unwrap_or_else(|| "Google Account".to_string()))
        }
        BuiltinConnectorProvider::Slack => {
            let resp = http_client
                .post("https://slack.com/api/auth.test")
                .bearer_auth(access_token)
                .send()
                .await
                .map_err(|err| {
                    BotError::InvalidInput(format!("failed to verify Slack token: {err}"))
                })?;
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if body.get("ok").and_then(Value::as_bool) != Some(true) {
                let err = body
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("invalid_auth");
                return Err(BotError::InvalidInput(format!(
                    "Slack token verification failed: {err}"
                )));
            }
            let team = body.get("team").and_then(Value::as_str).unwrap_or("Slack");
            let user = body.get("user").and_then(Value::as_str).unwrap_or("");
            Ok(if user.is_empty() {
                team.to_string()
            } else {
                format!("{team} (@{user})")
            })
        }
        BuiltinConnectorProvider::Linear => {
            let auth_header = if access_token.starts_with("lin_api_") {
                access_token.to_string()
            } else {
                format!("Bearer {access_token}")
            };
            let resp = http_client
                .post("https://api.linear.app/graphql")
                .header("Authorization", auth_header)
                .json(&json!({ "query": "query { viewer { email name } }" }))
                .send()
                .await
                .map_err(|err| {
                    BotError::InvalidInput(format!("failed to verify Linear token: {err}"))
                })?;
            if !resp.status().is_success() {
                return Err(BotError::InvalidInput(format!(
                    "Linear token verification failed (HTTP {})",
                    resp.status()
                )));
            }
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if body.get("errors").is_some() {
                return Err(BotError::InvalidInput(
                    "Linear rejected the provided credential".to_string(),
                ));
            }
            let viewer = body.get("data").and_then(|d| d.get("viewer"));
            Ok(viewer
                .and_then(|v| v.get("email").or_else(|| v.get("name")))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| "Linear Workspace".to_string()))
        }
        BuiltinConnectorProvider::GitHub => {
            let resp = http_client
                .get("https://api.github.com/user")
                .bearer_auth(access_token)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send()
                .await
                .map_err(|err| {
                    BotError::InvalidInput(format!("failed to verify GitHub token: {err}"))
                })?;
            if !resp.status().is_success() {
                return Err(BotError::InvalidInput(format!(
                    "GitHub token verification failed (HTTP {})",
                    resp.status()
                )));
            }
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            Ok(body
                .get("login")
                .and_then(Value::as_str)
                .map(|login| format!("@{login}"))
                .unwrap_or_else(|| "GitHub Account".to_string()))
        }
    }
}

async fn verify_mcp_streamable_http_token(
    http_client: &reqwest::Client,
    mcp_url: &str,
    access_token: &str,
) -> BotResult<()> {
    let resp = http_client
        .post(mcp_url)
        .bearer_auth(access_token)
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "Dimo", "version": "1.0.0" }
            }
        }))
        .send()
        .await
        .map_err(|err| BotError::InvalidInput(format!("failed to verify MCP endpoint: {err}")))?;
    if !resp.status().is_success() {
        return Err(BotError::InvalidInput(format!(
            "MCP endpoint verification failed (HTTP {})",
            resp.status()
        )));
    }
    Ok(())
}

pub(crate) fn extract_short_account_label(
    full_label: &str,
    provider: BuiltinConnectorProvider,
) -> String {
    let prefix = format!("{} (", provider.display_name());
    if let Some(rest) = full_label.strip_prefix(&prefix)
        && let Some(inner) = rest.strip_suffix(')')
        && !inner.trim().is_empty()
    {
        return inner.trim().to_string();
    }
    full_label.trim().to_string()
}

fn generate_random_token(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(&bytes)
}

pub fn compute_pkce_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

/// Persists the Host-level Google OAuth client (`client_secret_*.json`) encrypted inside Host [`CredentialVault`].
pub async fn save_host_google_client(
    vault: &Arc<dyn CredentialVault>,
    key: &ParsedGoogleClientKey,
) -> BotResult<()> {
    let serialized = serde_json::to_string(key)
        .map_err(|err| BotError::Internal(anyhow::anyhow!("serialize google client key: {err}")))?;
    vault
        .set_secret(HOST_GOOGLE_CLIENT_VAULT_KEY, &serialized)
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!("store google client key in vault: {err}")))?;
    Ok(())
}

/// Loads the Host-level Google OAuth client (`client_secret_*.json`) from Host [`CredentialVault`].
pub async fn load_host_google_client(
    vault: &Arc<dyn CredentialVault>,
) -> BotResult<Option<ParsedGoogleClientKey>> {
    let Some(raw) = vault
        .get_secret(HOST_GOOGLE_CLIENT_VAULT_KEY)
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!("read google client key from vault: {err}")))?
    else {
        return Ok(None);
    };
    let parsed: ParsedGoogleClientKey = serde_json::from_str(&raw).map_err(|err| {
        BotError::Internal(anyhow::anyhow!("corrupt google client key in vault: {err}"))
    })?;
    Ok(Some(parsed))
}

/// Probes each selected Google API (plus Contacts) against live Google REST endpoints
/// and classifies any failures into Orca-aligned [`GoogleServiceReadinessState`] buckets.
pub async fn probe_google_services_readiness(
    http_client: &reqwest::Client,
    creds: &StoredProviderCredentials,
    selected_services: &[String],
    project_id: Option<&str>,
) -> Vec<GoogleServiceReadiness> {
    let mut services_to_probe: Vec<&'static str> = vec!["contacts"];
    for svc in selected_services {
        match svc.trim().to_ascii_lowercase().as_str() {
            "gmail" => {
                if !services_to_probe.contains(&"gmail") {
                    services_to_probe.push("gmail");
                }
            }
            "calendar" => {
                if !services_to_probe.contains(&"calendar") {
                    services_to_probe.push("calendar");
                }
            }
            "drive" => {
                if !services_to_probe.contains(&"drive") {
                    services_to_probe.push("drive");
                }
            }
            _ => {}
        }
    }

    let token = creds.access_token.as_str();
    let mut results = Vec::with_capacity(services_to_probe.len());
    for service in services_to_probe {
        let probe_url = match service {
            "contacts" => {
                "https://people.googleapis.com/v1/people/me/connections?personFields=names&pageSize=1"
            }
            "gmail" => "https://gmail.googleapis.com/gmail/v1/users/me/profile",
            "calendar" => {
                "https://www.googleapis.com/calendar/v3/users/me/calendarList?maxResults=1"
            }
            "drive" => "https://www.googleapis.com/drive/v3/about?fields=user",
            _ => continue,
        };

        let readiness = match http_client.get(probe_url).bearer_auth(token).send().await {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    crate::http_client::drain_response_body(resp).await;
                    GoogleServiceReadiness {
                        service: service.to_string(),
                        state: GoogleServiceReadinessState::Ready,
                        detail: None,
                        enable_url: None,
                    }
                } else {
                    let body_text = resp.text().await.unwrap_or_default();
                    classify_google_http_error(service, status.as_u16(), &body_text, project_id)
                }
            }
            Err(err) => GoogleServiceReadiness {
                service: service.to_string(),
                state: GoogleServiceReadinessState::CheckFailed,
                detail: Some(format!("Network error probing {service}: {err}")),
                enable_url: None,
            },
        };
        results.push(readiness);
    }

    results
}

/// Classifies a non-2xx Google REST API response into Orca's exact readiness state.
pub fn classify_google_http_error(
    service: &str,
    status_code: u16,
    body_text: &str,
    project_id: Option<&str>,
) -> GoogleServiceReadiness {
    let lower = body_text.to_ascii_lowercase();
    let extracted_message = serde_json::from_str::<Value>(body_text)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message").and_then(Value::as_str))
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| {
            let trimmed = body_text.trim();
            if trimmed.is_empty() {
                format!("HTTP {status_code}")
            } else {
                trimmed.chars().take(240).collect()
            }
        });

    let enable_url = google_api_id_for_service(service)
        .map(|api_id| build_enable_apis_url(&[api_id], project_id));

    if status_code == 401
        || lower.contains("unauthenticated")
        || lower.contains("invalid credentials")
        || lower.contains("invalid_grant")
    {
        return GoogleServiceReadiness {
            service: service.to_string(),
            state: GoogleServiceReadinessState::SignedOut,
            detail: Some(extracted_message),
            enable_url: None,
        };
    }

    if lower.contains("service_disabled")
        || lower.contains("accessnotconfigured")
        || lower.contains("has not been used in project")
        || lower.contains("api has not been used")
        || lower.contains("is disabled")
    {
        return GoogleServiceReadiness {
            service: service.to_string(),
            state: GoogleServiceReadinessState::NotEnabled,
            detail: Some(extracted_message),
            enable_url,
        };
    }

    if lower.contains("access_token_scope_insufficient")
        || lower.contains("insufficientpermissions")
        || lower.contains("insufficient permission")
        || lower.contains("insufficient authentication scopes")
    {
        return GoogleServiceReadiness {
            service: service.to_string(),
            state: GoogleServiceReadinessState::NeedsPermission,
            detail: Some(extracted_message),
            enable_url: None,
        };
    }

    if lower.contains("admin_policy_enforced")
        || lower.contains("org_internal")
        || lower.contains("blocked by admin")
        || lower.contains("blocked by your organization")
        || lower.contains("access_denied")
    {
        return GoogleServiceReadiness {
            service: service.to_string(),
            state: GoogleServiceReadinessState::AdminBlocked,
            detail: Some(extracted_message),
            enable_url: None,
        };
    }

    GoogleServiceReadiness {
        service: service.to_string(),
        state: GoogleServiceReadinessState::CheckFailed,
        detail: Some(extracted_message),
        enable_url: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_authorize_url_always_includes_contacts_offline_and_pkce() {
        let challenge = compute_pkce_s256("test-verifier");
        let (url_str, scopes) = build_authorize_url(
            BuiltinConnectorProvider::Google,
            "12345.apps.googleusercontent.com",
            "http://127.0.0.1:43821/oauth/callback",
            "state-xyz",
            &challenge,
            &["gmail".to_string()],
        )
        .expect("build google authorize url");

        assert!(scopes.iter().any(|s| s.ends_with("/contacts.readonly")));
        assert!(scopes.iter().any(|s| s.ends_with("/contacts.other.readonly")));
        assert!(scopes.iter().any(|s| s.ends_with("/gmail.readonly")));
        assert!(scopes.iter().any(|s| s.ends_with("/gmail.compose")));
        assert!(scopes.iter().any(|s| s.ends_with("/gmail.send")));
        assert!(!scopes.iter().any(|s| s.ends_with("/calendar")));
        assert!(!scopes.iter().any(|s| s.ends_with("/drive")));

        let parsed = Url::parse(&url_str).expect("parse url");
        let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        assert_eq!(params.get("access_type").map(String::as_str), Some("offline"));
        assert_eq!(params.get("prompt").map(String::as_str), Some("consent"));
        assert_eq!(
            params.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        assert_eq!(params.get("code_challenge").map(String::as_str), Some(challenge.as_str()));
        assert_eq!(params.get("state").map(String::as_str), Some("state-xyz"));
    }

    #[test]
    fn slack_linear_github_authorize_urls_map_selected_services_cleanly() {
        let challenge = compute_pkce_s256("v");

        let (slack_url, slack_scopes) = build_authorize_url(
            BuiltinConnectorProvider::Slack,
            "slack-client",
            "http://127.0.0.1:43821/oauth/callback",
            "st1",
            &challenge,
            &["channels_read".to_string(), "search".to_string()],
        )
        .expect("slack url");
        assert!(slack_scopes.iter().any(|s| s == "channels:history"));
        assert!(slack_url.contains("user_scope=search%3Aread"));

        let (linear_url, linear_scopes) = build_authorize_url(
            BuiltinConnectorProvider::Linear,
            "linear-client",
            "http://127.0.0.1:43821/oauth/callback",
            "st2",
            &challenge,
            &["read".to_string(), "write".to_string()],
        )
        .expect("linear url");
        assert_eq!(linear_scopes, vec!["read".to_string(), "write".to_string()]);
        assert!(linear_url.contains("code_challenge_method=S256"));

        let (gh_url, gh_scopes) = build_authorize_url(
            BuiltinConnectorProvider::GitHub,
            "gh-client",
            "http://127.0.0.1:43821/oauth/callback",
            "st3",
            &challenge,
            &["repo_read".to_string(), "actions".to_string()],
        )
        .expect("github url");
        assert!(gh_scopes.iter().any(|s| s == "repo"));
        assert!(gh_scopes.iter().any(|s| s == "workflow"));
        assert!(gh_url.starts_with("https://github.com/login/oauth/authorize"));
    }

    async fn build_test_oauth_manager(
        idle_ttl: Duration,
        post_callback_grace: Duration,
    ) -> ConnectorOAuthManager {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:")
            .await
            .expect("sqlite memory pool");
        db::models::bot_v2::ensure_bot_v2_schema(&pool)
            .await
            .expect("bot_v2 schema");
        let connectors = Arc::new(DefaultBotConnectorService::new(
            pool,
            Arc::new(services::vault::MemoryVault::new()),
        ));
        ConnectorOAuthManager::new(connectors)
            .with_timeouts_for_tests(idle_ttl, post_callback_grace)
    }

    #[tokio::test]
    async fn on_demand_oauth_server_shuts_down_after_callback_and_on_idle_expiry() {
        let manager =
            build_test_oauth_manager(Duration::from_millis(200), Duration::from_millis(60)).await;
        assert!(
            !manager.is_loopback_server_running().await,
            "OAuth loopback server must not bind before a flow starts"
        );

        let started = manager
            .start_oauth(ConnectorOAuthStartRequest {
                bot_id: "bot-1".to_string(),
                provider: "github".to_string(),
                client_id: "test-client".to_string(),
                client_secret: None,
                selected_services: vec!["repo_read".to_string()],
                inheritable_by_workers: Some(false),
                offer_id: None,
                custom_redirect_uri: None,
            })
            .await
            .expect("start oauth");
        assert!(manager.is_loopback_server_running().await);

        let parsed = Url::parse(&started.authorize_url).expect("authorize url");
        let state = parsed
            .query_pairs()
            .find_map(|(k, v)| (k == "state").then(|| v.into_owned()))
            .expect("state query param");

        // Trigger callback with error=access_denied so the session settles cleanly without external HTTP.
        let callback_url = format!("{}?state={state}&error=access_denied", started.redirect_uri);
        let resp = crate::http_client::shared_loopback_http_client()
            .get(&callback_url)
            .send()
            .await
            .expect("callback request");
        assert!(resp.status().is_success());
        crate::http_client::drain_response_body(resp).await;

        // Wait for post-callback graceful shutdown.
        for _ in 0..40 {
            if !manager.is_loopback_server_running().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            !manager.is_loopback_server_running().await,
            "OAuth loopback server should shut down cleanly after all flows finish"
        );

        // Starting again via ensure_redirect_uri without a flow should shut down after idle_ttl.
        let _uri = manager.ensure_redirect_uri().await.expect("rebind on demand");
        assert!(manager.is_loopback_server_running().await);
        for _ in 0..40 {
            if !manager.is_loopback_server_running().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            !manager.is_loopback_server_running().await,
            "idle OAuth loopback server should shut down after idle TTL"
        );
    }

    #[tokio::test]
    async fn oauth_session_maps_stay_bounded() {
        let manager =
            build_test_oauth_manager(Duration::from_secs(60), Duration::from_secs(60)).await;
        for idx in 0..(MAX_OAUTH_SESSIONS + 24) {
            let _ = manager
                .start_oauth(ConnectorOAuthStartRequest {
                    bot_id: format!("bot-{idx}"),
                    provider: "github".to_string(),
                    client_id: "test-client".to_string(),
                    client_secret: None,
                    selected_services: vec!["repo_read".to_string()],
                    inheritable_by_workers: Some(false),
                    offer_id: None,
                    custom_redirect_uri: Some("http://127.0.0.1:9/callback".to_string()),
                })
                .await
                .expect("start oauth");
        }
        assert!(
            manager.sessions.read().await.len() <= MAX_OAUTH_SESSIONS,
            "sessions map exceeded cap"
        );
        assert!(
            manager.state_to_session.read().await.len() <= MAX_OAUTH_SESSIONS,
            "state_to_session map exceeded cap"
        );
    }
}
