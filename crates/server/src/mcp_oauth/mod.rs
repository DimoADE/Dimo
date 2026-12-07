//! OAuth 2.1 authorization server and MCP discovery endpoints for external MCP clients.
//!
//! Implements RFC 9728 (`/.well-known/oauth-protected-resource`), RFC 8414
//! (`/.well-known/oauth-authorization-server`), RFC 7591 (`/oauth/register`),
//! OAuth 2.1 Authorization Code + PKCE `S256` (`/oauth/authorize`, `/oauth/token`),
//! rotating Refresh Tokens without an arbitrary expiry cliff, RFC 7009 (`/oauth/revoke`),
//! strict scope fidelity (`mcp:read`, `mcp:operate`, `mcp:full`), and the in-thread tool boundary.

mod http;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap},
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    str::FromStr,
    sync::{RwLock, RwLockWriteGuard},
};

use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use delegation::mode_limit::OrchestrationModeLimit;
pub use http::{
    mcp_oauth_admin_router, mcp_oauth_public_router, resolve_request_origin,
    unauthorized_mcp_response,
};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::{Host, Url};
use uuid::Uuid;

pub const MCP_SCOPE_READ: &str = "mcp:read";
pub const MCP_SCOPE_OPERATE: &str = "mcp:operate";
pub const MCP_SCOPE_FULL: &str = "mcp:full";
pub const MCP_SCOPES_SUPPORTED: &[&str] = &[MCP_SCOPE_READ, MCP_SCOPE_OPERATE, MCP_SCOPE_FULL];

/// In-thread-only tools disallowed for external OAuth MCP clients.
pub const EXTERNAL_DISALLOWED_TOOLS: &[&str] = &[
    "worktree_status",
    "worktree_switch",
    "delegate_task",
    "create_threads",
    "request_secret",
];

/// Read-only tools permitted under `mcp:read` (`pending_request` also requires `action == "read"`).
pub const READ_ONLY_TOOLS: &[&str] = &[
    "orchestrator_capabilities",
    "environment_links",
    "project_list",
    "project_read",
    "thread_list",
    "thread_read",
    "thread_wait",
    "task_status",
];

pub const DEFAULT_RESOURCE_PATH: &str = "/mcp";
pub const DEFAULT_ACCESS_TOKEN_TTL_SECS: i64 = 3600;
pub const DEFAULT_AUTH_CODE_TTL_SECS: i64 = 300;
pub const DEFAULT_PENDING_AUTH_TTL_SECS: i64 = 600;

const MAX_REDIRECT_URIS: usize = 16;
const MAX_CLIENT_NAME_LEN: usize = 128;
const MAX_CODE_FAILED_ATTEMPTS: u32 = 5;
const MAX_PREVIOUS_REFRESH_HASHES: usize = 16;
const PERSISTENCE_SCHEMA_VERSION: u32 = 1;

pub fn is_external_disallowed_tool(tool_name: &str) -> bool {
    EXTERNAL_DISALLOWED_TOOLS.contains(&tool_name.trim())
}

/// Strict monotonic OAuth scope model. Tokens always bind to the exact requested or narrowed scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum McpOAuthScope {
    #[serde(rename = "mcp:read")]
    Read = 0,
    #[serde(rename = "mcp:operate")]
    Operate = 1,
    #[serde(rename = "mcp:full")]
    Full = 2,
}

impl McpOAuthScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => MCP_SCOPE_READ,
            Self::Operate => MCP_SCOPE_OPERATE,
            Self::Full => MCP_SCOPE_FULL,
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Read => "Read-only inspection of projects, threads, and pending requests",
            Self::Operate => "Read + launch/message/interrupt threads under approval_required",
            Self::Full => "Operate + full-access autonomous execution ceiling",
        }
    }

    pub fn parse_single(raw: &str) -> Option<Self> {
        match raw.trim() {
            MCP_SCOPE_READ => Some(Self::Read),
            MCP_SCOPE_OPERATE => Some(Self::Operate),
            MCP_SCOPE_FULL => Some(Self::Full),
            _ => None,
        }
    }

    /// Parses space-delimited OAuth 2.1 scopes. Missing or empty fails closed to `Read`.
    pub fn parse_scope_list(raw: Option<&str>) -> Result<Self, McpOAuthError> {
        let Some(raw) = opt_trimmed(raw) else {
            return Ok(Self::Read);
        };
        let mut highest: Option<Self> = None;
        for tok in raw.split_ascii_whitespace() {
            let parsed = Self::parse_single(tok)
                .ok_or_else(|| bad_req("invalid_scope", format!("unsupported scope '{tok}'")))?;
            highest = Some(highest.map_or(parsed, |cur| cur.max(parsed)));
        }
        Ok(highest.unwrap_or(Self::Read))
    }

    pub const fn mode_limit(self) -> OrchestrationModeLimit {
        match self {
            Self::Read | Self::Operate => OrchestrationModeLimit::approval_required(),
            Self::Full => OrchestrationModeLimit::full(),
        }
    }

    pub fn narrowable_scopes(self) -> Vec<Self> {
        match self {
            Self::Read => vec![Self::Read],
            Self::Operate => vec![Self::Read, Self::Operate],
            Self::Full => vec![Self::Read, Self::Operate, Self::Full],
        }
    }

    pub fn allows_tool(self, tool_name: &str, arguments: &Value) -> bool {
        self.check_tool_access(tool_name, arguments).is_ok()
    }

    pub fn check_tool_access(
        self,
        tool_name: &str,
        arguments: &Value,
    ) -> Result<(), McpToolAccessError> {
        let tool = tool_name.trim();
        if is_external_disallowed_tool(tool) {
            return Err(McpToolAccessError::ExternalDisallowedTool { tool: tool.into() });
        }
        if self != Self::Read || READ_ONLY_TOOLS.contains(&tool) {
            return Ok(());
        }
        if tool == "pending_request" {
            let action = arguments.get("action").and_then(Value::as_str);
            if action.is_some_and(|a| a.trim().eq_ignore_ascii_case("read")) {
                return Ok(());
            }
            return Err(McpToolAccessError::InsufficientScope {
                tool: tool.into(),
                granted: self,
                required: Self::Operate,
                reason: "pending_request with non-read action requires 'mcp:operate' or 'mcp:full'"
                    .into(),
            });
        }
        Err(McpToolAccessError::InsufficientScope {
            tool: tool.into(),
            granted: self,
            required: Self::Operate,
            reason: format!(
                "tool '{tool}' is denied under 'mcp:read'; request 'mcp:operate' or 'mcp:full'"
            ),
        })
    }
}

impl fmt::Display for McpOAuthScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for McpOAuthScope {
    type Err = McpOAuthError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_single(s)
            .ok_or_else(|| bad_req("invalid_scope", format!("unsupported scope '{s}'")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpToolAccessError {
    #[error(
        "tool '{tool}' is an in-thread-only tool and cannot be invoked by external OAuth clients; use 'thread_launch' with 'thread_wait' or 'thread_read' instead"
    )]
    ExternalDisallowedTool { tool: String },
    #[error("{reason}")]
    InsufficientScope {
        tool: String,
        granted: McpOAuthScope,
        required: McpOAuthScope,
        reason: String,
    },
}

impl McpToolAccessError {
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::ExternalDisallowedTool { .. } => "external_tool_disallowed",
            Self::InsufficientScope { .. } => "insufficient_scope",
        }
    }

    pub fn to_json_error(&self) -> Value {
        match self {
            Self::ExternalDisallowedTool { tool } => json!({
                "error": self.error_code(),
                "tool": tool,
                "message": self.to_string(),
                "recommended_tools": ["thread_launch", "thread_wait", "thread_read"],
            }),
            Self::InsufficientScope {
                tool,
                granted,
                required,
                reason,
            } => json!({
                "error": self.error_code(),
                "tool": tool,
                "granted_scope": granted.as_str(),
                "required_scope": required.as_str(),
                "message": reason,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpOAuthError {
    pub status: StatusCode,
    pub error: &'static str,
    pub description: String,
}

pub(super) fn bad_req(error: &'static str, desc: impl Into<String>) -> McpOAuthError {
    McpOAuthError {
        status: StatusCode::BAD_REQUEST,
        error,
        description: desc.into(),
    }
}

fn internal_err(desc: impl Into<String>) -> McpOAuthError {
    McpOAuthError {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        error: "server_error",
        description: desc.into(),
    }
}

impl fmt::Display for McpOAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.error, self.description)
    }
}

impl std::error::Error for McpOAuthError {}

impl IntoResponse for McpOAuthError {
    fn into_response(self) -> Response {
        let body = json!({ "error": self.error, "error_description": self.description });
        no_store((self.status, Json(body)).into_response())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DynamicClientRegistrationRequest {
    pub client_name: Option<String>,
    pub redirect_uris: Vec<String>,
    pub grant_types: Option<Vec<String>>,
    pub response_types: Option<Vec<String>>,
    pub token_endpoint_auth_method: Option<String>,
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DynamicClientRegistrationResponse {
    pub client_id: String,
    pub client_id_issued_at: i64,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    pub grant_types: Vec<String>,
    pub response_types: Vec<String>,
    pub token_endpoint_auth_method: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthorizeRequestParams {
    pub response_type: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub scope: Option<String>,
    pub state: Option<String>,
    pub resource: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingAuthorizationSummary {
    pub request_id: String,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub requested_scope: McpOAuthScope,
    pub state: Option<String>,
    pub resource: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovedAuthorization {
    pub code: String,
    pub redirect_uri: String,
    pub redirect_url: String,
    pub state: Option<String>,
    pub granted_scope: McpOAuthScope,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TokenEndpointRequest {
    pub grant_type: String,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub client_id: Option<String>,
    pub code_verifier: Option<String>,
    pub refresh_token: Option<String>,
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenEndpointResponse {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: i64,
    pub refresh_token: String,
    pub scope: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RevokeTokenRequest {
    pub token: String,
    pub token_type_hint: Option<String>,
    pub client_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedMcpOAuthToken {
    pub grant_id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub scope: McpOAuthScope,
    pub mode_limit: OrchestrationModeLimit,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl VerifiedMcpOAuthToken {
    pub fn allows_tool(&self, tool_name: &str, arguments: &Value) -> bool {
        self.scope.allows_tool(tool_name, arguments)
    }

    pub fn check_tool_access(
        &self,
        tool_name: &str,
        arguments: &Value,
    ) -> Result<(), McpToolAccessError> {
        self.scope.check_tool_access(tool_name, arguments)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpOAuthGrantSummary {
    pub grant_id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub scope: McpOAuthScope,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub last_rotated_at: DateTime<Utc>,
    pub access_token_expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClientRecord {
    client_id: String,
    client_name: String,
    redirect_uris: Vec<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
struct AuthCodeRecord {
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    granted_scope: McpOAuthScope,
    expires_at: DateTime<Utc>,
    failed_attempts: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GrantRecord {
    grant_id: Uuid,
    client_id: String,
    client_name: String,
    scope: McpOAuthScope,
    access_token_hash: String,
    access_token_expires_at: DateTime<Utc>,
    refresh_token_hash: String,
    #[serde(default)]
    previous_refresh_token_hashes: Vec<String>,
    created_at: DateTime<Utc>,
    last_rotated_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
}

impl GrantRecord {
    fn verified(&self) -> VerifiedMcpOAuthToken {
        VerifiedMcpOAuthToken {
            grant_id: self.grant_id,
            client_id: self.client_id.clone(),
            client_name: self.client_name.clone(),
            scope: self.scope,
            mode_limit: self.scope.mode_limit(),
            issued_at: self.last_rotated_at,
            expires_at: self.access_token_expires_at,
        }
    }

    fn summary(&self) -> McpOAuthGrantSummary {
        McpOAuthGrantSummary {
            grant_id: self.grant_id,
            client_id: self.client_id.clone(),
            client_name: self.client_name.clone(),
            scope: self.scope,
            created_at: self.created_at,
            last_used_at: self.last_used_at,
            last_rotated_at: self.last_rotated_at,
            access_token_expires_at: self.access_token_expires_at,
            revoked_at: self.revoked_at,
            active: self.revoked_at.is_none(),
        }
    }
}

#[derive(Debug, Default)]
struct StoreState {
    clients: BTreeMap<String, ClientRecord>,
    grants: BTreeMap<Uuid, GrantRecord>,
    pending: HashMap<String, (PendingAuthorizationSummary, String)>,
    codes: HashMap<String, AuthCodeRecord>,
    redeemed: HashMap<String, (Uuid, DateTime<Utc>)>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedSnapshot {
    version: u32,
    clients: BTreeMap<String, ClientRecord>,
    grants: BTreeMap<Uuid, GrantRecord>,
}

/// Thread-safe OAuth 2.1 store with optional atomic JSON file persistence (`0o600` on Unix).
pub struct McpOAuthStore {
    state: RwLock<StoreState>,
    persistence_path: Option<PathBuf>,
    issuer_origin: Option<String>,
    resource_path: String,
    access_token_ttl: Duration,
}

impl Default for McpOAuthStore {
    fn default() -> Self {
        Self::new_in_memory()
    }
}

impl McpOAuthStore {
    pub fn new_in_memory() -> Self {
        Self {
            state: RwLock::new(StoreState::default()),
            persistence_path: None,
            issuer_origin: None,
            resource_path: DEFAULT_RESOURCE_PATH.into(),
            access_token_ttl: Duration::seconds(DEFAULT_ACCESS_TOKEN_TTL_SECS),
        }
    }

    pub fn with_persistence_path(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let mut initial = StoreState::default();
        if path.exists() {
            let raw = fs::read_to_string(&path)?;
            if !raw.trim().is_empty() {
                let snap: PersistedSnapshot = serde_json::from_str(&raw)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                initial.clients = snap.clients;
                initial.grants = snap.grants;
            }
        }
        Ok(Self {
            state: RwLock::new(initial),
            persistence_path: Some(path),
            ..Self::new_in_memory()
        })
    }

    pub fn with_issuer_origin(mut self, origin: impl Into<String>) -> Self {
        let trimmed = normalize_origin(&origin.into());
        if !trimmed.is_empty() {
            self.issuer_origin = Some(trimmed);
        }
        self
    }

    pub fn issuer_origin(&self) -> Option<&str> {
        self.issuer_origin.as_deref()
    }

    pub fn protected_resource_metadata(&self, origin: &str) -> Value {
        self.protected_resource_metadata_for_path(origin, None)
    }

    pub fn protected_resource_metadata_for_path(
        &self,
        origin: &str,
        resource_path: Option<&str>,
    ) -> Value {
        let o = normalize_origin(origin);
        let path = resource_path.unwrap_or(&self.resource_path);
        json!({
            "resource": format!("{o}{path}"),
            "authorization_servers": [o],
            "scopes_supported": MCP_SCOPES_SUPPORTED,
            "bearer_methods_supported": ["header"],
        })
    }

    pub fn authorization_server_metadata(&self, origin: &str) -> Value {
        let o = normalize_origin(origin);
        json!({
            "issuer": o,
            "authorization_endpoint": format!("{o}/oauth/authorize"),
            "token_endpoint": format!("{o}/oauth/token"),
            "registration_endpoint": format!("{o}/oauth/register"),
            "revocation_endpoint": format!("{o}/oauth/revoke"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
            "scopes_supported": MCP_SCOPES_SUPPORTED,
        })
    }

    pub fn register_client(
        &self,
        req: DynamicClientRegistrationRequest,
    ) -> Result<DynamicClientRegistrationResponse, McpOAuthError> {
        if req.redirect_uris.is_empty() || req.redirect_uris.len() > MAX_REDIRECT_URIS {
            return Err(bad_req(
                "invalid_redirect_uri",
                "1..=16 redirect_uris required",
            ));
        }
        let mut uris = Vec::with_capacity(req.redirect_uris.len());
        for uri in &req.redirect_uris {
            let trimmed = uri.trim();
            validate_redirect_uri(trimmed).map_err(|r| bad_req("invalid_redirect_uri", r))?;
            if !uris.iter().any(|u| u == trimmed) {
                uris.push(trimmed.to_string());
            }
        }
        let bad_auth = req
            .token_endpoint_auth_method
            .as_deref()
            .is_some_and(|m| m.trim() != "none");
        let bad_grants = req.grant_types.as_ref().is_some_and(|g| {
            g.iter()
                .any(|v| v != "authorization_code" && v != "refresh_token")
        });
        let bad_resp = req
            .response_types
            .as_ref()
            .is_some_and(|r| r.iter().any(|v| v != "code"));
        if bad_auth || bad_grants || bad_resp {
            return Err(bad_req(
                "invalid_client_metadata",
                "unsupported client metadata",
            ));
        }
        if let Some(scope) = req.scope.as_deref() {
            McpOAuthScope::parse_scope_list(Some(scope))?;
        }

        let client_name: String = opt_trimmed(req.client_name.as_deref())
            .map(|s| s.chars().take(MAX_CLIENT_NAME_LEN).collect())
            .unwrap_or_else(|| "External MCP Client".into());
        let now = Utc::now();
        let client_id = format!("dimo_client_{}", random_segment(18));

        let mut guard = self.write_state()?;
        guard.clients.insert(
            client_id.clone(),
            ClientRecord {
                client_id: client_id.clone(),
                client_name: client_name.clone(),
                redirect_uris: uris.clone(),
                created_at: now,
            },
        );
        self.persist_locked(&guard)?;

        Ok(DynamicClientRegistrationResponse {
            client_id,
            client_id_issued_at: now.timestamp(),
            client_name,
            redirect_uris: uris,
            grant_types: vec!["authorization_code".into(), "refresh_token".into()],
            response_types: vec!["code".into()],
            token_endpoint_auth_method: "none".into(),
        })
    }

    pub fn create_authorization_request(
        &self,
        params: AuthorizeRequestParams,
    ) -> Result<PendingAuthorizationSummary, McpOAuthError> {
        if params.response_type.trim() != "code" {
            return Err(bad_req(
                "unsupported_response_type",
                "response_type must be 'code'",
            ));
        }
        if params.code_challenge_method.trim() != "S256" {
            return Err(bad_req(
                "invalid_request",
                "code_challenge_method must be 'S256'",
            ));
        }
        validate_pkce(params.code_challenge.trim(), false)?;
        let requested_scope = McpOAuthScope::parse_scope_list(params.scope.as_deref())?;

        let now = Utc::now();
        let mut guard = self.write_state()?;
        prune_ephemeral(&mut guard, now);

        let client = guard
            .clients
            .get(params.client_id.trim())
            .ok_or_else(|| bad_req("invalid_client", "unknown client_id"))?
            .clone();
        let redirect_uri = params.redirect_uri.trim().to_string();
        if !client.redirect_uris.iter().any(|u| u == &redirect_uri) {
            return Err(bad_req(
                "invalid_redirect_uri",
                "redirect_uri is not registered",
            ));
        }

        let request_id = format!("req_{}", random_segment(24));
        let summary = PendingAuthorizationSummary {
            request_id: request_id.clone(),
            client_id: client.client_id,
            client_name: client.client_name,
            redirect_uri,
            requested_scope,
            state: params.state,
            resource: params.resource,
            created_at: now,
            expires_at: now + Duration::seconds(DEFAULT_PENDING_AUTH_TTL_SECS),
        };
        guard.pending.insert(
            request_id,
            (summary.clone(), params.code_challenge.trim().into()),
        );
        Ok(summary)
    }

    /// Approves a pending consent request and issues a single-use code (`granted <= requested`).
    pub fn approve_authorization(
        &self,
        request_id: &str,
        granted_scope: Option<McpOAuthScope>,
    ) -> Result<ApprovedAuthorization, McpOAuthError> {
        let now = Utc::now();
        let mut guard = self.write_state()?;
        prune_ephemeral(&mut guard, now);

        let (pending, code_challenge) = guard
            .pending
            .remove(request_id.trim())
            .ok_or_else(|| bad_req("invalid_request", "authorization request not found"))?;
        if now >= pending.expires_at {
            return Err(bad_req("invalid_request", "authorization request expired"));
        }
        let scope = match granted_scope {
            Some(s) if s > pending.requested_scope => {
                return Err(bad_req("invalid_scope", "cannot exceed requested scope"));
            }
            Some(s) => s,
            None => pending.requested_scope,
        };

        let code = format!("dimo_ac_{}", random_segment(32));
        let expires_at = now + Duration::seconds(DEFAULT_AUTH_CODE_TTL_SECS);
        guard.codes.insert(
            sha256_hex(&code),
            AuthCodeRecord {
                client_id: pending.client_id,
                redirect_uri: pending.redirect_uri.clone(),
                code_challenge,
                granted_scope: scope,
                expires_at,
                failed_attempts: 0,
            },
        );
        let redirect_url = build_redirect(
            &pending.redirect_uri,
            &[("code", &code)],
            pending.state.as_deref(),
        )?;
        Ok(ApprovedAuthorization {
            code,
            redirect_uri: pending.redirect_uri,
            redirect_url,
            state: pending.state,
            granted_scope: scope,
            expires_at,
        })
    }

    pub fn deny_authorization(&self, request_id: &str) -> Result<String, McpOAuthError> {
        let now = Utc::now();
        let mut guard = self.write_state()?;
        prune_ephemeral(&mut guard, now);
        let (pending, _) = guard
            .pending
            .remove(request_id.trim())
            .ok_or_else(|| bad_req("invalid_request", "authorization request not found"))?;
        let params = [
            ("error", "access_denied"),
            ("error_description", "user denied"),
        ];
        build_redirect(&pending.redirect_uri, &params, pending.state.as_deref())
    }

    pub fn exchange_token(
        &self,
        req: TokenEndpointRequest,
    ) -> Result<TokenEndpointResponse, McpOAuthError> {
        match req.grant_type.trim() {
            "authorization_code" => self.exchange_code(req),
            "refresh_token" => self.exchange_refresh(req),
            other => Err(bad_req(
                "unsupported_grant_type",
                format!("unsupported '{other}'"),
            )),
        }
    }

    fn exchange_code(
        &self,
        req: TokenEndpointRequest,
    ) -> Result<TokenEndpointResponse, McpOAuthError> {
        let code = req_field(req.code.as_deref(), "code")?;
        let redirect_uri = req_field(req.redirect_uri.as_deref(), "redirect_uri")?;
        let client_id = req_field(req.client_id.as_deref(), "client_id")?;
        let verifier = req_field(req.code_verifier.as_deref(), "code_verifier")?;
        validate_pkce(verifier, true)?;

        let now = Utc::now();
        let code_hash = sha256_hex(code);
        let mut guard = self.write_state()?;
        prune_ephemeral(&mut guard, now);

        if let Some((grant_id, _)) = guard.redeemed.remove(&code_hash) {
            self.revoke_locked(&mut guard, grant_id, now);
            return Err(bad_req(
                "invalid_grant",
                "authorization code replayed; grant revoked",
            ));
        }
        let Some(rec) = guard.codes.get_mut(&code_hash) else {
            return Err(bad_req(
                "invalid_grant",
                "invalid or expired authorization code",
            ));
        };
        if now >= rec.expires_at {
            guard.codes.remove(&code_hash);
            return Err(bad_req("invalid_grant", "authorization code expired"));
        }
        let mismatch = if rec.client_id != client_id || rec.redirect_uri != redirect_uri {
            Some("client_id or redirect_uri mismatch")
        } else if !ct_eq(&compute_pkce_s256_challenge(verifier), &rec.code_challenge) {
            Some("PKCE code_verifier mismatch")
        } else {
            None
        };
        if let Some(reason) = mismatch {
            rec.failed_attempts += 1;
            if rec.failed_attempts >= MAX_CODE_FAILED_ATTEMPTS {
                guard.codes.remove(&code_hash);
            }
            return Err(bad_req("invalid_grant", reason));
        }

        let consumed = guard.codes.remove(&code_hash).expect("validated code");
        let client_name = guard
            .clients
            .get(&consumed.client_id)
            .map(|c| c.client_name.clone())
            .unwrap_or_else(|| "External MCP Client".into());

        let grant_id = Uuid::new_v4();
        let (access_token, refresh_token) = mint_token_pair();
        guard.grants.insert(
            grant_id,
            GrantRecord {
                grant_id,
                client_id: consumed.client_id,
                client_name,
                scope: consumed.granted_scope,
                access_token_hash: sha256_hex(&access_token),
                access_token_expires_at: now + self.access_token_ttl,
                refresh_token_hash: sha256_hex(&refresh_token),
                previous_refresh_token_hashes: Vec::new(),
                created_at: now,
                last_rotated_at: now,
                last_used_at: None,
                revoked_at: None,
            },
        );
        guard
            .redeemed
            .insert(code_hash, (grant_id, now + Duration::minutes(15)));
        self.persist_locked(&guard)?;
        Ok(self.token_response(access_token, refresh_token, consumed.granted_scope))
    }

    fn exchange_refresh(
        &self,
        req: TokenEndpointRequest,
    ) -> Result<TokenEndpointResponse, McpOAuthError> {
        let refresh_token = req_field(req.refresh_token.as_deref(), "refresh_token")?;
        let req_scope = opt_trimmed(req.scope.as_deref())
            .map(|raw| McpOAuthScope::parse_scope_list(Some(raw)))
            .transpose()?;

        let hash = sha256_hex(refresh_token);
        let now = Utc::now();
        let mut guard = self.write_state()?;

        if let Some(reused) = guard
            .grants
            .values()
            .find(|g| {
                g.previous_refresh_token_hashes
                    .iter()
                    .any(|p| ct_eq(p, &hash))
            })
            .map(|g| g.grant_id)
        {
            self.revoke_locked(&mut guard, reused, now);
            return Err(bad_req(
                "invalid_grant",
                "rotated refresh token reused; grant revoked",
            ));
        }

        let grant_id = guard
            .grants
            .values()
            .find(|g| g.revoked_at.is_none() && ct_eq(&g.refresh_token_hash, &hash))
            .map(|g| g.grant_id)
            .ok_or_else(|| bad_req("invalid_grant", "refresh token invalid or revoked"))?;

        let grant = guard.grants.get_mut(&grant_id).expect("found grant");
        if opt_trimmed(req.client_id.as_deref()).is_some_and(|c| c != grant.client_id) {
            return Err(bad_req("invalid_grant", "client_id mismatch"));
        }
        let next_scope = match req_scope {
            Some(s) if s > grant.scope => {
                return Err(bad_req("invalid_scope", "cannot widen grant scope"));
            }
            Some(s) => s,
            None => grant.scope,
        };

        let (new_access, new_refresh) = mint_token_pair();
        let old_hash = std::mem::replace(&mut grant.refresh_token_hash, sha256_hex(&new_refresh));
        grant.previous_refresh_token_hashes.push(old_hash);
        if grant.previous_refresh_token_hashes.len() > MAX_PREVIOUS_REFRESH_HASHES {
            let excess = grant.previous_refresh_token_hashes.len() - MAX_PREVIOUS_REFRESH_HASHES;
            grant.previous_refresh_token_hashes.drain(0..excess);
        }
        grant.scope = next_scope;
        grant.access_token_hash = sha256_hex(&new_access);
        grant.access_token_expires_at = now + self.access_token_ttl;
        grant.last_rotated_at = now;
        grant.last_used_at = Some(now);
        self.persist_locked(&guard)?;
        Ok(self.token_response(new_access, new_refresh, next_scope))
    }

    pub fn revoke_token(&self, token: &str, client_id: Option<&str>) -> bool {
        let Some(trimmed) = opt_trimmed(Some(token)) else {
            return false;
        };
        let hash = sha256_hex(trimmed);
        let filter = opt_trimmed(client_id);
        let Ok(mut guard) = self.state.write() else {
            return false;
        };
        let target = guard
            .grants
            .values()
            .find(|g| {
                g.revoked_at.is_none()
                    && filter.is_none_or(|cid| g.client_id == cid)
                    && (ct_eq(&g.access_token_hash, &hash) || ct_eq(&g.refresh_token_hash, &hash))
            })
            .map(|g| g.grant_id);
        target.is_some_and(|id| self.revoke_locked(&mut guard, id, Utc::now()))
    }

    pub fn verify_access_token(&self, bearer: &str) -> Option<VerifiedMcpOAuthToken> {
        let hash = sha256_hex(opt_trimmed(Some(bearer))?);
        let now = Utc::now();
        let matched = {
            let guard = self.state.read().ok()?;
            guard
                .grants
                .values()
                .find(|g| {
                    g.revoked_at.is_none()
                        && now < g.access_token_expires_at
                        && ct_eq(&g.access_token_hash, &hash)
                })
                .map(GrantRecord::verified)
        }?;
        if let Ok(mut guard) = self.state.write()
            && let Some(g) = guard.grants.get_mut(&matched.grant_id)
        {
            g.last_used_at = Some(now);
        }
        Some(matched)
    }

    pub fn list_grants(&self) -> Vec<McpOAuthGrantSummary> {
        let Ok(guard) = self.state.read() else {
            return Vec::new();
        };
        let mut grants: Vec<_> = guard.grants.values().map(GrantRecord::summary).collect();
        grants.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        grants
    }

    pub fn revoke_grant(&self, grant_id: Uuid) -> bool {
        let Ok(mut guard) = self.state.write() else {
            return false;
        };
        self.revoke_locked(&mut guard, grant_id, Utc::now())
    }

    pub fn list_pending_authorizations(&self) -> Vec<PendingAuthorizationSummary> {
        let now = Utc::now();
        let Ok(guard) = self.state.read() else {
            return Vec::new();
        };
        let mut items: Vec<_> = guard
            .pending
            .values()
            .filter(|(p, _)| now < p.expires_at)
            .map(|(p, _)| p.clone())
            .collect();
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        items
    }

    fn write_state(&self) -> Result<RwLockWriteGuard<'_, StoreState>, McpOAuthError> {
        self.state
            .write()
            .map_err(|_| internal_err("OAuth store lock poisoned"))
    }

    fn revoke_locked(&self, guard: &mut StoreState, grant_id: Uuid, now: DateTime<Utc>) -> bool {
        let Some(g) = guard.grants.get_mut(&grant_id) else {
            return false;
        };
        if g.revoked_at.is_some() {
            return false;
        }
        g.revoked_at = Some(now);
        let _ = self.persist_locked(guard);
        true
    }

    fn token_response(
        &self,
        access_token: String,
        refresh_token: String,
        scope: McpOAuthScope,
    ) -> TokenEndpointResponse {
        TokenEndpointResponse {
            access_token,
            token_type: "Bearer".into(),
            expires_in: self.access_token_ttl.num_seconds().max(1),
            refresh_token,
            scope: scope.as_str().into(),
        }
    }

    fn persist_locked(&self, state: &StoreState) -> Result<(), McpOAuthError> {
        let Some(path) = self.persistence_path.as_ref() else {
            return Ok(());
        };
        let snap = PersistedSnapshot {
            version: PERSISTENCE_SCHEMA_VERSION,
            clients: state.clients.clone(),
            grants: state.grants.clone(),
        };
        let data = serde_json::to_vec_pretty(&snap).map_err(|e| internal_err(e.to_string()))?;
        atomic_write_restricted(path, &data).map_err(|e| internal_err(e.to_string()))
    }
}

/// Validates redirect URI per OAuth 2.1 / RFC 8252 (`https://` or loopback `http://`).
pub fn validate_redirect_uri(uri: &str) -> Result<(), String> {
    let parsed = Url::parse(uri).map_err(|e| format!("invalid redirect_uri '{uri}': {e}"))?;
    if parsed.fragment().is_some() {
        return Err(format!("redirect_uri '{uri}' must not contain a fragment"));
    }
    let Some(host) = parsed.host() else {
        return Err(format!("redirect_uri '{uri}' must include a host"));
    };
    match parsed.scheme() {
        "https" => Ok(()),
        "http" => {
            let loopback = match host {
                Host::Domain(d) => d.eq_ignore_ascii_case("localhost"),
                Host::Ipv4(ip) => ip.is_loopback(),
                Host::Ipv6(ip) => ip.is_loopback(),
            };
            if loopback {
                Ok(())
            } else {
                Err(format!(
                    "plain http redirect_uri '{uri}' requires localhost, 127.0.0.1, or [::1]"
                ))
            }
        }
        scheme => Err(format!("unsupported redirect_uri scheme '{scheme}'")),
    }
}

pub fn compute_pkce_s256_challenge(code_verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()))
}

// --- Shared Internal Helpers ---

pub(super) fn opt_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

pub(super) fn parse_optional_scope(
    raw: Option<&str>,
) -> Result<Option<McpOAuthScope>, McpOAuthError> {
    opt_trimmed(raw)
        .map(|v| {
            McpOAuthScope::parse_single(v)
                .ok_or_else(|| bad_req("invalid_scope", format!("unsupported scope '{v}'")))
        })
        .transpose()
}

pub(super) fn normalize_origin(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_string()
}

pub(super) fn no_store(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn req_field<'a>(value: Option<&'a str>, field: &str) -> Result<&'a str, McpOAuthError> {
    opt_trimmed(value).ok_or_else(|| bad_req("invalid_request", format!("{field} is required")))
}

fn validate_pkce(value: &str, verifier: bool) -> Result<(), McpOAuthError> {
    let valid_char = |b: u8| {
        b.is_ascii_alphanumeric()
            || b == b'-'
            || b == b'_'
            || (verifier && (b == b'.' || b == b'~'))
    };
    if !(43..=128).contains(&value.len()) || !value.bytes().all(valid_char) {
        return Err(bad_req("invalid_request", "invalid PKCE parameter"));
    }
    Ok(())
}

fn build_redirect(
    base: &str,
    params: &[(&str, &str)],
    state: Option<&str>,
) -> Result<String, McpOAuthError> {
    let mut url = Url::parse(base).map_err(|e| bad_req("invalid_redirect_uri", e.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in params {
            pairs.append_pair(k, v);
        }
        if let Some(s) = state.filter(|s| !s.is_empty()) {
            pairs.append_pair("state", s);
        }
    }
    Ok(url.into())
}

fn prune_ephemeral(state: &mut StoreState, now: DateTime<Utc>) {
    state.pending.retain(|_, (p, _)| now < p.expires_at);
    state.codes.retain(|_, c| now < c.expires_at);
    state.redeemed.retain(|_, (_, exp)| now < *exp);
}

fn mint_token_pair() -> (String, String) {
    (
        format!("dimo_at_{}", random_segment(32)),
        format!("dimo_rt_{}", random_segment(32)),
    )
}

fn random_segment(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn sha256_hex(secret: &str) -> String {
    let mut hex = String::with_capacity(64);
    for b in Sha256::digest(secret.as_bytes()) {
        use fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let diff = a
        .iter()
        .zip(b.iter())
        .fold(0u8, |acc, (&x, &y)| acc | (x ^ y));
    a.len() == b.len() && std::hint::black_box(diff) == 0
}

fn atomic_write_restricted(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_file_name(format!(".mcp_oauth.tmp.{}", Uuid::new_v4().simple()));
    let mut open = fs::OpenOptions::new();
    open.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let res = (|| -> io::Result<()> {
        let mut f = open.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}
