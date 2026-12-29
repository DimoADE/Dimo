//! Host transport client for `dimo` CLI:
//! - Discovers the active Host endpoint (`DIMO_HOST_URL` -> `<data_dir>/runtime-endpoint.json`).
//! - Attaches bearer auth (`DIMO_SESSION_TOKEN` / `DIMO_SERVER_TOKEN`) and caller context headers
//!   (`x-dimo-conversation-id`, `x-dimo-bot-id`, `x-dimo-mandate-origin`, `x-dimo-operation-id`,
//!   `x-dimo-product`).
//! - Calls `POST /api/v1/call/{command}` (`HostCommandRegistry`), `POST /mcp` (JSON-RPC 2.0
//!   `tools/call`), and `POST /internal/companion` (companion broker messages).
//! - Maps transport / OS sandbox blocks deterministically to exit code `10` with
//!   `DIMO_SANDBOX_TRANSPORT_BLOCKED`.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

use delegation_proto::{BrokerMessage, BrokerResponse, read_frame, write_frame};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    args::GlobalOptions,
    output::{CliError, ExitCode},
};

const DEFAULT_TIMEOUT_SECS: u64 = 30;
const CONNECT_TIMEOUT_SECS: u64 = 3;

/// Workspace `reqwest` is built with rustls `no-provider`. Install the default
/// crypto provider once before building any HTTP client.
pub fn install_rustls_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

/// Discovered Host connection and caller identity context.
#[derive(Debug, Clone)]
pub struct HostConfig {
    pub host_url: Option<String>,
    pub ipc_endpoint: Option<String>,
    pub broker_socket: Option<String>,
    pub runtime_endpoint_file: Option<PathBuf>,
    pub bearer_token: Option<String>,
    pub conversation_id: Option<String>,
    pub bot_id: Option<String>,
    pub mandate_origin: Option<String>,
    pub product: String,
    pub host_id: String,
    pub operation_id: String,
    pub timeout: Duration,
}

impl HostConfig {
    /// Discover Host configuration from environment variables, global flags,
    /// and `<data_dir>/runtime-endpoint.json`.
    pub fn discover(global: &GlobalOptions) -> Self {
        Self::discover_with(
            |key| std::env::var(key).ok(),
            default_runtime_endpoint_paths(),
            global,
        )
    }

    /// Testable discovery helper taking an env lookup function and candidate
    /// `runtime-endpoint.json` file paths.
    pub fn discover_with<F>(
        env_get: F,
        endpoint_candidates: Vec<PathBuf>,
        global: &GlobalOptions,
    ) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let non_empty = |key: &str| -> Option<String> {
            env_get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        let mut host_url = non_empty("DIMO_HOST_URL").or_else(|| non_empty("DIMO_SERVER_URL"));
        let mut ipc_endpoint = non_empty("DIMO_IPC_ENDPOINT");
        let broker_socket = non_empty("DIMO_BROKER_SOCKET");
        let mut bearer_token = non_empty("DIMO_SESSION_TOKEN")
            .or_else(|| non_empty("DIMO_SERVER_TOKEN"))
            .or_else(|| non_empty("DIMO_TOKEN"));
        let mut runtime_endpoint_file = None;

        if let Some((path, meta)) = load_runtime_endpoint_metadata(&endpoint_candidates) {
            runtime_endpoint_file = Some(path);
            if host_url.is_none() {
                host_url = meta.host_url;
            }
            if ipc_endpoint.is_none() {
                ipc_endpoint = meta.ipc_endpoint;
            }
            if bearer_token.is_none() {
                bearer_token = meta.token;
            }
        }

        let conversation_id = non_empty("DIMO_CONVERSATION_ID");
        let bot_id = non_empty("DIMO_BOT_ID");
        let mandate_origin = non_empty("DIMO_MANDATE_ORIGIN");
        let product = non_empty("DIMO_PRODUCT").unwrap_or_else(|| {
            if bot_id.is_some() {
                "bot-coordinator".to_string()
            } else {
                "superagent".to_string()
            }
        });
        let host_id = global
            .env
            .clone()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "local".to_string());
        let operation_id = global
            .idempotency_key
            .clone()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let timeout = Duration::from_secs(global.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS));

        Self {
            host_url,
            ipc_endpoint,
            broker_socket,
            runtime_endpoint_file,
            bearer_token,
            conversation_id,
            bot_id,
            mandate_origin,
            product,
            host_id,
            operation_id,
            timeout,
        }
    }
}

#[derive(Debug, Default)]
struct RuntimeEndpointMeta {
    host_url: Option<String>,
    ipc_endpoint: Option<String>,
    token: Option<String>,
}

fn default_runtime_endpoint_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(explicit) = std::env::var_os("DIMO_RUNTIME_ENDPOINT_FILE")
        && !explicit.is_empty()
    {
        paths.push(PathBuf::from(explicit));
    }
    if let Some(data_dir) = std::env::var_os("DIMO_DATA_DIR")
        && !data_dir.is_empty()
    {
        paths.push(PathBuf::from(data_dir).join("runtime-endpoint.json"));
    }
    paths.push(utils::assets::release_default_data_dir().join("runtime-endpoint.json"));
    if let Some(data) = dirs::data_dir() {
        paths.push(data.join("dimo").join("runtime-endpoint.json"));
    }
    if let Some(local) = dirs::data_local_dir() {
        paths.push(local.join("dimo").join("runtime-endpoint.json"));
    }
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".dimo").join("runtime-endpoint.json"));
    }
    paths
}

fn load_runtime_endpoint_metadata(
    candidates: &[PathBuf],
) -> Option<(PathBuf, RuntimeEndpointMeta)> {
    for path in candidates {
        if let Some(meta) = parse_runtime_endpoint_file(path) {
            return Some((path.clone(), meta));
        }
    }
    None
}

fn parse_runtime_endpoint_file(path: &Path) -> Option<RuntimeEndpointMeta> {
    let text = fs::read_to_string(path).ok()?;
    let json: Value = serde_json::from_str(&text).ok()?;
    let host_url = json
        .get("host_url")
        .or_else(|| json.get("hostUrl"))
        .or_else(|| json.get("server_url"))
        .or_else(|| json.get("serverUrl"))
        .or_else(|| json.get("http_url"))
        .or_else(|| json.get("httpUrl"))
        .or_else(|| json.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            json.get("port")
                .and_then(Value::as_u64)
                .map(|port| format!("http://127.0.0.1:{port}"))
        });
    let ipc_endpoint = json
        .get("ipc_endpoint")
        .or_else(|| json.get("ipcEndpoint"))
        .or_else(|| json.get("socket_path"))
        .or_else(|| json.get("socketPath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let token = json
        .get("token")
        .or_else(|| json.get("session_token"))
        .or_else(|| json.get("server_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if host_url.is_none() && ipc_endpoint.is_none() && token.is_none() {
        return None;
    }
    Some(RuntimeEndpointMeta {
        host_url,
        ipc_endpoint,
        token,
    })
}

/// Normalize any caller-supplied `operation_id` / `--idempotency-key` into a
/// canonical hyphenated UUID string required by `remote_protocol::CommandRequest`.
///
/// - Already-valid UUID strings are returned in canonical hyphenated form.
/// - Non-UUID strings (e.g. arbitrary `--idempotency-key` values or legacy
///   `op_*` IDs) are deterministically mapped via UUIDv5 so retries remain
///   idempotent while satisfying the Host `OperationId` UUID schema.
/// - Empty or whitespace-only inputs generate a fresh UUIDv4.
pub fn normalize_command_operation_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Uuid::new_v4().to_string();
    }
    if let Ok(uuid) = Uuid::parse_str(trimmed) {
        return uuid.to_string();
    }
    Uuid::new_v5(&Uuid::NAMESPACE_OID, trimmed.as_bytes()).to_string()
}

/// Derive a deterministic, distinct valid UUID for a secondary Host command
/// within a multi-call CLI operation (e.g. `worktree create --agent`,
/// `pulse catalog`, or `workflow inspect`).
pub fn derive_command_operation_id(base_operation_id: &str, scope: &str) -> String {
    let base = normalize_command_operation_id(base_operation_id);
    let base_uuid = Uuid::parse_str(&base).expect("normalized operation_id is a valid UUID");
    Uuid::new_v5(&base_uuid, scope.as_bytes()).to_string()
}

/// Stateless Host RPC client shared by all `dimo` subcommands.
///
/// Reuses a single lazily-initialized `reqwest::Client` (with HTTP keep-alive
/// connection pooling) across all requests within a CLI invocation and defers
/// rustls crypto provider installation until the first network call so local
/// offline commands (`--help`, `--version`, `skills`, `serve`) pay zero TLS
/// startup cost.
#[derive(Debug, Clone)]
pub struct HostClient {
    config: HostConfig,
    http: Arc<OnceLock<reqwest::Client>>,
}

impl HostClient {
    pub fn new(config: HostConfig) -> Self {
        Self {
            config,
            http: Arc::new(OnceLock::new()),
        }
    }

    pub fn config(&self) -> &HostConfig {
        &self.config
    }

    fn http_client(&self) -> Result<&reqwest::Client, CliError> {
        if let Some(existing) = self.http.get() {
            return Ok(existing);
        }
        install_rustls_crypto_provider();
        let built = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
            .no_proxy()
            .build()
            .map_err(|err| {
                CliError::transport_blocked(
                    format!("Failed to construct HTTP client: {err}"),
                    "Verify TLS/network environment for `dimo`.",
                )
            })?;
        let _ = self.http.set(built);
        Ok(self.http.get().expect("http client initialized"))
    }

    fn effective_timeout(&self, timeout_override: Option<Duration>) -> Duration {
        timeout_override.unwrap_or(self.config.timeout)
    }

    fn require_host_url(&self) -> Result<&str, CliError> {
        self.config
            .host_url
            .as_deref()
            .map(|u| u.trim_end_matches('/'))
            .filter(|u| !u.is_empty())
            .ok_or_else(|| {
                let ipc_note = self
                    .config
                    .ipc_endpoint
                    .as_deref()
                    .map(|ep| format!(" (IPC endpoint `{ep}` configured without HTTP URL)"))
                    .unwrap_or_default();
                CliError::transport_blocked(
                    format!(
                        "No Dimo Host HTTP endpoint configured (DIMO_HOST_URL unset and runtime-endpoint.json not found){ipc_note}."
                    ),
                    "Start Dimo (`dimo-server`) or set `DIMO_HOST_URL=http://127.0.0.1:<port>`.",
                )
            })
    }

    fn apply_common_headers(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(token) = self
            .config
            .bearer_token
            .as_deref()
            .filter(|t| !t.is_empty())
        {
            req = req.bearer_auth(token);
        }
        if let Some(conv) = self
            .config
            .conversation_id
            .as_deref()
            .filter(|c| !c.is_empty())
        {
            req = req.header("x-dimo-conversation-id", conv);
        }
        if let Some(bot_id) = self.config.bot_id.as_deref().filter(|b| !b.is_empty()) {
            req = req.header("x-dimo-bot-id", bot_id);
        }
        if let Some(origin) = self
            .config
            .mandate_origin
            .as_deref()
            .filter(|m| !m.is_empty())
        {
            req = req.header("x-dimo-mandate-origin", origin);
        }
        req = req.header("x-dimo-operation-id", &self.config.operation_id);
        req = req.header("x-dimo-product", &self.config.product);
        req = req.header("x-dimo-protocol-version", "1.0");
        if self.config.host_id != "local" {
            req = req.header("x-dimo-environment-id", &self.config.host_id);
        }
        req
    }

    /// Invoke a `HostCommandRegistry` command directly via `POST /api/v1/call/{command}`.
    pub async fn call_command(&self, command: &str, args: Value) -> Result<Value, CliError> {
        self.call_command_with_options(command, &self.config.operation_id, args, None)
            .await
    }

    /// Invoke a `HostCommandRegistry` command with an optional per-call timeout override.
    pub async fn call_command_with_timeout(
        &self,
        command: &str,
        args: Value,
        timeout_override: Option<Duration>,
    ) -> Result<Value, CliError> {
        self.call_command_with_options(command, &self.config.operation_id, args, timeout_override)
            .await
    }

    /// Invoke a `HostCommandRegistry` command via `POST /api/v1/call/{command}` with an
    /// explicit `operation_id` (useful for multi-call read/inspect fanouts).
    pub async fn call_command_with_operation_id(
        &self,
        command: &str,
        operation_id: &str,
        args: Value,
    ) -> Result<Value, CliError> {
        self.call_command_with_options(command, operation_id, args, None)
            .await
    }

    async fn call_command_with_options(
        &self,
        command: &str,
        operation_id: &str,
        args: Value,
        timeout_override: Option<Duration>,
    ) -> Result<Value, CliError> {
        let base = self.require_host_url()?;
        let url = format!("{base}/api/v1/call/{command}");
        let normalized_operation_id = normalize_command_operation_id(operation_id);
        let body = json!({
            "operation_id": normalized_operation_id,
            "args": args,
        });

        let client = self.http_client()?;
        let request = self.apply_common_headers(
            client
                .post(&url)
                .timeout(self.effective_timeout(timeout_override))
                .json(&body),
        );
        let response = request
            .send()
            .await
            .map_err(|err| map_reqwest_error(err, &url))?;

        let status = response.status();
        let raw_text = response
            .text()
            .await
            .map_err(|err| map_reqwest_error(err, &url))?;

        if !status.is_success() {
            if status.as_u16() == 404 && raw_text.trim().is_empty() {
                return Err(CliError::not_found(
                    "command_not_found",
                    format!("Host command route `{command}` is not mounted."),
                ));
            }
            return Err(parse_http_error(status.as_u16(), command, &raw_text));
        }

        if raw_text.trim().is_empty() {
            return Ok(Value::Null);
        }
        let parsed: Value = serde_json::from_str(&raw_text).map_err(|err| {
            CliError::runtime(
                "invalid_host_response",
                format!("Invalid JSON response from Host command `{command}`: {err}"),
            )
        })?;
        Ok(parsed.get("data").cloned().unwrap_or(parsed))
    }

    /// Lightweight unauthenticated `GET /health` check against `host_url`.
    pub async fn health_check(&self, timeout: Duration) -> Result<(), CliError> {
        let base = self.require_host_url()?;
        let health_url = format!("{base}/health");
        let http = self.http_client()?;
        let resp = http
            .get(&health_url)
            .timeout(timeout)
            .send()
            .await
            .map_err(|err| map_reqwest_error(err, &health_url))?;
        let status = resp.status();
        if status.is_success() {
            Ok(())
        } else {
            let body = resp.text().await.unwrap_or_default();
            Err(parse_http_error(status.as_u16(), "/health", &body))
        }
    }

    /// Lightweight Host reachability probe: checks `GET /health` when an HTTP
    /// `host_url` is configured, and falls back to `BrokerMessage::Ping` only
    /// when `host_url` is unset and a local `broker_socket` is configured.
    pub async fn probe_reachable(&self, timeout: Duration) -> bool {
        if self
            .config
            .host_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty())
        {
            return self.health_check(timeout).await.is_ok();
        }
        if self.config.broker_socket.is_some() {
            return match self
                .call_companion_with_timeout(&BrokerMessage::Ping, Some(timeout))
                .await
            {
                Ok(_) => true,
                Err(err) => err.code.starts_with("http_401") || err.code.starts_with("http_403"),
            };
        }
        false
    }

    /// Invoke a tool via the Host unified `POST /mcp` JSON-RPC 2.0 `tools/call` endpoint.
    pub async fn call_mcp_tool(
        &self,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value, CliError> {
        self.call_mcp_tool_with_timeout(tool_name, arguments, None)
            .await
    }

    /// Invoke a tool via `POST /mcp` with an optional per-call timeout override
    /// (e.g. for `session wait` or `task status --wait`).
    pub async fn call_mcp_tool_with_timeout(
        &self,
        tool_name: &str,
        arguments: Value,
        timeout_override: Option<Duration>,
    ) -> Result<Value, CliError> {
        let base = self.require_host_url()?;
        let url = format!("{base}/mcp");
        let client = self.http_client()?;

        let mut meta = serde_json::Map::new();
        meta.insert("operation_id".to_string(), json!(self.config.operation_id));
        if let Some(origin) = self.config.mandate_origin.as_deref() {
            meta.insert("mandate_origin".to_string(), json!(origin));
        }

        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments,
                "_meta": Value::Object(meta),
            }
        });

        let request = self.apply_common_headers(
            client
                .post(&url)
                .timeout(self.effective_timeout(timeout_override))
                .json(&body),
        );
        let response = request
            .send()
            .await
            .map_err(|err| map_reqwest_error(err, &url))?;
        let status = response.status();
        let raw_text = response
            .text()
            .await
            .map_err(|err| map_reqwest_error(err, &url))?;

        if !status.is_success() {
            return Err(parse_http_error(status.as_u16(), tool_name, &raw_text));
        }

        let parsed: Value = serde_json::from_str(&raw_text).map_err(|err| {
            CliError::runtime(
                "invalid_mcp_response",
                format!("Invalid JSON-RPC response from `/mcp` for `{tool_name}`: {err}"),
            )
        })?;

        if let Some(rpc_err) = parsed.get("error") {
            return Err(parse_json_error_body(
                None,
                "mcp_rpc_error",
                format!("Host /mcp RPC error on `{tool_name}`"),
                rpc_err,
            ));
        }

        let result = parsed.get("result").cloned().unwrap_or(Value::Null);
        unwrap_mcp_tool_result(tool_name, result)
    }

    /// Invoke a companion broker message via `POST /internal/companion` (or local
    /// broker socket when `DIMO_BROKER_SOCKET` is set and HTTP is unset).
    pub async fn call_companion(&self, message: &BrokerMessage) -> Result<Value, CliError> {
        self.call_companion_with_timeout(message, None).await
    }

    /// Invoke a companion broker message with an optional per-call HTTP timeout override
    /// (e.g. for `dimo ask`, `session wait --after-sequence`, or fast `dimo status` pings).
    pub async fn call_companion_with_timeout(
        &self,
        message: &BrokerMessage,
        timeout_override: Option<Duration>,
    ) -> Result<Value, CliError> {
        if let Ok(base) = self.require_host_url() {
            let url = format!("{base}/internal/companion");
            let client = self.http_client()?;
            let request = self.apply_common_headers(
                client
                    .post(&url)
                    .timeout(self.effective_timeout(timeout_override))
                    .json(message),
            );
            let response = request
                .send()
                .await
                .map_err(|err| map_reqwest_error(err, &url))?;
            let status = response.status();
            let raw_text = response
                .text()
                .await
                .map_err(|err| map_reqwest_error(err, &url))?;
            if !status.is_success() {
                return Err(parse_http_error(
                    status.as_u16(),
                    "internal/companion",
                    &raw_text,
                ));
            }
            let broker_resp: BrokerResponse = serde_json::from_str(&raw_text).map_err(|err| {
                CliError::runtime(
                    "invalid_companion_response",
                    format!("Invalid BrokerResponse JSON from `/internal/companion`: {err}"),
                )
            })?;
            return unwrap_broker_response(broker_resp);
        }

        if let Some(socket_path) = self.config.broker_socket.as_deref() {
            let broker_resp = call_broker_socket(socket_path, message)
                .await
                .map_err(|err| {
                    CliError::transport_blocked(
                        format!("Failed to reach broker socket `{socket_path}`: {err}"),
                        "Verify Dimo Host broker socket permissions or set `DIMO_HOST_URL`.",
                    )
                })?;
            return unwrap_broker_response(broker_resp);
        }

        Err(CliError::transport_blocked(
            "No Dimo Host HTTP or broker socket endpoint configured.",
            "Start Dimo (`dimo-server`) or set `DIMO_HOST_URL`.",
        ))
    }

    /// Return the bearer token string (or empty string) for broker messages that
    /// carry a `token` field.
    pub fn broker_token(&self) -> String {
        self.config.bearer_token.clone().unwrap_or_default()
    }
}

fn unwrap_mcp_tool_result(tool_name: &str, result: Value) -> Result<Value, CliError> {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if is_error {
        if let Some(structured) = result.get("structuredContent") {
            return Err(parse_json_error_body(
                structured
                    .get("status")
                    .and_then(Value::as_u64)
                    .map(|s| s as u16),
                "tool_error",
                format!("Tool `{tool_name}` returned an error."),
                structured,
            ));
        }
        let text = extract_first_content_text(&result)
            .unwrap_or_else(|| format!("Tool `{tool_name}` failed."));
        if let Ok(parsed_text) = serde_json::from_str::<Value>(&text) {
            return Err(parse_json_error_body(
                None,
                "tool_error",
                text,
                &parsed_text,
            ));
        }
        return Err(CliError::from_host_error(
            None,
            "tool_error",
            text,
            Vec::new(),
        ));
    }

    if let Some(structured) = result.get("structuredContent")
        && !structured.is_null()
    {
        return Ok(structured.clone());
    }

    if let Some(text) = extract_first_content_text(&result) {
        if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
            return Ok(parsed);
        }
        return Ok(json!({ "text": text }));
    }

    Ok(result)
}

fn extract_first_content_text(result: &Value) -> Option<String> {
    result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn unwrap_broker_response(response: BrokerResponse) -> Result<Value, CliError> {
    match response {
        BrokerResponse::Error { code, message } => {
            Err(CliError::from_host_error(None, code, message, Vec::new()))
        }
        BrokerResponse::Payload(payload) => {
            let explicit_error = payload
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || payload.get("error_code").is_some()
                || (payload.get("error").is_some() && payload.get("data").is_none());
            if explicit_error {
                let status = payload
                    .get("status")
                    .and_then(Value::as_u64)
                    .map(|n| n as u16);
                return Err(parse_json_error_body(
                    status,
                    "companion_error",
                    format!("Host companion error: {payload}"),
                    &payload,
                ));
            }
            Ok(payload.get("data").cloned().unwrap_or(payload))
        }
        BrokerResponse::Ack => Ok(json!({ "acknowledged": true })),
        other => Ok(other.into_outcome()),
    }
}

fn parse_http_error(status: u16, target: &str, raw_text: &str) -> CliError {
    if let Ok(parsed) = serde_json::from_str::<Value>(raw_text) {
        return parse_json_error_body(
            Some(status),
            &format!("http_{status}"),
            format!("Host HTTP {status} on `{target}`"),
            &parsed,
        );
    }
    let trimmed = raw_text.trim();
    let message = if trimmed.is_empty() {
        format!("Host HTTP {status} on `{target}`")
    } else {
        format!("Host HTTP {status} on `{target}`: {trimmed}")
    };
    CliError::from_host_error(Some(status), format!("http_{status}"), message, Vec::new())
}

fn parse_json_error_body(
    status: Option<u16>,
    default_code: &str,
    fallback_message: String,
    body: &Value,
) -> CliError {
    let code = body
        .get("error_code")
        .and_then(Value::as_str)
        .or_else(|| body.get("code").and_then(Value::as_str))
        .or_else(|| body.pointer("/error/code").and_then(Value::as_str))
        .or_else(|| {
            body.get("code").and_then(Value::as_i64).map(|n| match n {
                -32602 => "invalid_params",
                -32601 => "method_not_found",
                -32001 | -32003 => "forbidden",
                _ => "mcp_rpc_error",
            })
        })
        .unwrap_or(default_code)
        .to_string();

    let message = body
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| body.pointer("/error/message").and_then(Value::as_str))
        .or_else(|| body.get("error").and_then(Value::as_str))
        .or_else(|| body.get("text").and_then(Value::as_str))
        .map(str::to_string)
        .unwrap_or(fallback_message);

    let violations = extract_violations(body);
    let mut err = CliError::from_host_error(status, code, message, violations);
    if let Some(hint) = body
        .get("hint")
        .and_then(Value::as_str)
        .or_else(|| body.pointer("/error/hint").and_then(Value::as_str))
    {
        err.hint = Some(hint.to_string());
    }
    err
}

fn extract_violations(body: &Value) -> Vec<Value> {
    for candidate in [
        body.get("violations"),
        body.pointer("/detail/violations"),
        body.pointer("/details/violations"),
        body.pointer("/error/violations"),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(arr) = candidate.as_array() {
            return arr.clone();
        }
    }
    Vec::new()
}

fn map_reqwest_error(err: reqwest::Error, url: &str) -> CliError {
    let detail = err.to_string();
    let lower = detail.to_ascii_lowercase();
    let is_connect_or_sandbox = err.is_connect()
        || lower.contains("connection refused")
        || lower.contains("permission denied")
        || lower.contains("operation not permitted")
        || lower.contains("actively refused")
        || lower.contains("network is unreachable")
        || lower.contains("access is denied");

    if is_connect_or_sandbox {
        return CliError::transport_blocked(
            format!("Cannot reach Dimo Host at `{url}`: {detail}"),
            "Verify `dimo-server` is running and that OS sandbox rules permit loopback/IPC access.",
        );
    }

    if err.is_timeout() {
        return CliError {
            exit_code: ExitCode::RuntimeError,
            code: "request_timeout".to_string(),
            message: format!("Request to `{url}` timed out: {detail}"),
            retryable: true,
            hint: Some(
                "Retry with `--timeout <seconds>` or `--idempotency-key <uuid>`.".to_string(),
            ),
            violations: Vec::new(),
            sandbox_blocked: false,
        };
    }

    CliError::transport_blocked(
        format!("Host transport failure on `{url}`: {detail}"),
        "Check Dimo Host connectivity and retry.",
    )
}

async fn call_broker_socket(
    socket_path: &str,
    message: &BrokerMessage,
) -> std::io::Result<BrokerResponse> {
    #[cfg(unix)]
    {
        let mut stream = tokio::net::UnixStream::connect(socket_path).await?;
        write_frame(&mut stream, message).await?;
        read_frame(&mut stream).await
    }

    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ClientOptions;

        const ERROR_PIPE_BUSY: i32 = 231;
        let deadline = std::time::Instant::now() + Duration::from_millis(200);
        let mut stream = loop {
            match ClientOptions::new().open(socket_path) {
                Ok(client) => break client,
                Err(err)
                    if (err.raw_os_error() == Some(ERROR_PIPE_BUSY)
                        || err.kind() == std::io::ErrorKind::NotFound)
                        && std::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(err) => return Err(err),
            }
        };
        write_frame(&mut stream, message).await?;
        read_frame(&mut stream).await
    }
}
