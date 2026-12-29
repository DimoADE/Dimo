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
    connectors::{
        DefaultBotConnectorService, SaveConnectorAccountInput, UpsertConnectorBindingInput,
    },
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
    google_setup_run::{ParsedGoogleClientKey, build_enable_apis_url, google_api_id_for_service},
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
pub type OfferCleanupHook = Arc<
    dyn Fn(String, String) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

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
    fn with_timeouts_for_tests(
        mut self,
        idle_ttl: Duration,
        post_callback_grace: Duration,
    ) -> Self {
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
            BotError::Internal(anyhow::anyhow!(
                "failed to inspect OAuth loopback port: {err}"
            ))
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
                    tracing::debug!(
                        generation,
                        "shut down idle connector OAuth loopback listener"
                    );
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
                if session.status == ConnectorOAuthSessionStatus::Pending
                    && now > session.expires_at
                {
                    session.status = ConnectorOAuthSessionStatus::Expired;
                    session.error = Some("Authorization timed out. Please try again.".to_string());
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
                tracing::debug!(
                    "shut down connector OAuth loopback listener after flow completion"
                );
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
                utils::ui_text!("Missing OAuth state parameter.", "缺少 OAuth state 参数。"),
                false,
            );
        };

        let session_id = self.state_to_session.write().await.remove(state_token);
        let Some(session_id) = session_id else {
            return (
                StatusCode::BAD_REQUEST,
                utils::ui_text!(
                    "Unknown or already completed OAuth session.",
                    "OAuth 会话不存在或已完成。"
                ),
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
                utils::ui_text!("OAuth session expired.", "OAuth 会话已过期。"),
                false,
            );
        };

        if Utc::now() > session.expires_at {
            self.mark_session_failed(
                &session_id,
                ConnectorOAuthSessionStatus::Expired,
                utils::ui_text!("Authorization session expired.", "授权会话已过期。"),
            )
            .await;
            return (
                StatusCode::GONE,
                utils::ui_text!(
                    "Authorization session expired. Please restart from Dimo.",
                    "授权会话已过期，请在 Dimo 中重新开始。"
                ),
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
            self.mark_session_failed(
                &session_id,
                ConnectorOAuthSessionStatus::Failed,
                detail.clone(),
            )
            .await;
            if session.provider == BuiltinConnectorProvider::Google {
                self.notify_google_oauth_complete(&session.bot_id, Err(detail.clone()))
                    .await;
            }
            return (
                StatusCode::OK,
                utils::ui_text!("Authorization declined: {detail}", "授权被拒绝：{detail}"),
                false,
            );
        }

        let Some(code) = code_param
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            let msg = utils::ui_text!(
                "Missing authorization code from provider.",
                "提供方未返回授权码。"
            );
            self.mark_session_failed(
                &session_id,
                ConnectorOAuthSessionStatus::Failed,
                msg.clone(),
            )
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
                    utils::ui_text!(
                        "Connected {} ({account_label}). You can close this tab and return to Dimo.",
                        "已连接 {}（{account_label}）。可以关闭此标签页并返回 Dimo。",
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
                (
                    StatusCode::OK,
                    utils::ui_text!("Connection failed: {message}", "连接失败：{message}"),
                    false,
                )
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

mod providers;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
use providers::*;
#[allow(unused_imports)]
pub use providers::{
    build_authorize_url, classify_google_http_error, compute_pkce_s256, load_host_google_client,
    normalize_selected_services, probe_google_services_readiness, provider_token_url,
    resolve_valid_provider_credentials, save_host_google_client, scopes_for_services,
};
#[allow(unused_imports)]
pub(crate) use providers::{extract_short_account_label, verify_provider_token};
